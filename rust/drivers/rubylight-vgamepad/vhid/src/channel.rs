// Copyright (c) 2027 RamazanKara (https://github.com/RamazanKara/Rubylight)
// SPDX-License-Identifier: MIT
//
// Sealed shared-memory channel client:
// 1. Mailbox name carries a random 128-bit suffix read from the devnode's `DEVPROPERTY`, opened
//    strictly read-only (`FILE_MAP_READ`) so `LocalService` cannot tamper with the mailbox.
// 2. Every duplicated `PadShm` handle is checked with `GetSecurityInfo(OWNER | DACL)` BEFORE
//    `MapViewOfFile`: owner MUST be `S-1-5-18` and DACL MUST be non-NULL with ONLY `S-1-5-18` ACEs.
// 3. One-shot adoption: once a valid `LocalSystem`-only `PadShm` is adopted, no subsequent
//    mailbox write can replace `OneShotViewCell`. Handles are closed ONLY after adoption.

//! Sealed shared-memory channel between the `LocalSystem` host and `rubylight_vhid`.

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU32, AtomicU64, Ordering, fence};
use std::sync::Mutex;

use rubylight_vgamepad_proto::vhid_pad::{
    BOOT_MAGIC, MAILBOX_NAME_LEN, MailboxState, MailboxVerdict, OUT_RING_LEN, PAD_BOOTSTRAP_SIZE,
    PAD_SHM_SIZE, PadBootstrap, SectionHeader, SectionSecurity, VHID_DRIVER_REV,
    VHID_PROTO_VERSION, clamp_report_len, offsets,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, IsWellKnownSid,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, WinLocalSystemSid,
};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
    UnmapViewOfFile,
};
use windows::core::PCWSTR;

/// NT `winnt.h` `ACCESS_ALLOWED_ACE_TYPE` constant.
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

/// Bounds- and alignment-checked view over a mapped shared-memory section.
pub struct MappedView {
    base: *mut u8,
    len: usize,
}

// SAFETY: `base` points to a process-wide Win32 mapping alive until `Drop`; all reads/writes use
// aligned atomic operations.
unsafe impl Send for MappedView {}
// SAFETY: all reads/writes use aligned atomic operations and callers serialize multi-field updates
// via seqlock or `ChannelClient::publish_lock`.
unsafe impl Sync for MappedView {}

impl MappedView {
    fn open_named_readonly(name: &str, len: usize) -> Option<Self> {
        let wide: Vec<u16> = name.encode_utf16().chain(core::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated; `FILE_MAP_READ` matches `LS:GR` mailbox DACL.
        let handle =
            unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(wide.as_ptr())) }.ok()?;
        // SAFETY: `handle` is valid; map read-only and immediately close the handle (the view
        // keeps the section object alive).
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ, 0, 0, len) };
        // SAFETY: `handle` was opened above and is uniquely owned here.
        let _ = unsafe { CloseHandle(handle) };
        if view.Value.is_null() {
            return None;
        }
        Some(Self {
            base: view.Value.cast(),
            len,
        })
    }

    fn map_handle_rw(handle: HANDLE, len: usize) -> Option<Self> {
        // SAFETY: `handle` has already passed `verify_section_security` (`LocalSystemOnly`).
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, len) };
        if view.Value.is_null() {
            return None;
        }
        Some(Self {
            base: view.Value.cast(),
            len,
        })
    }

    fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn atomic_u8(&self, off: usize) -> &AtomicU8 {
        assert!(off < self.len);
        // SAFETY: `off < self.len` inside the live mapping; `AtomicU8` has alignment 1.
        unsafe { &*self.base.add(off).cast::<AtomicU8>() }
    }

    #[inline]
    #[allow(clippy::cast_ptr_alignment)]
    fn atomic_u32(&self, off: usize) -> &AtomicU32 {
        assert!(off + 4 <= self.len && off.is_multiple_of(4));
        // SAFETY: `MapViewOfFile` base is page-aligned and `off` is 4-aligned inside `self.len`.
        unsafe { &*self.base.add(off).cast::<AtomicU32>() }
    }

    #[inline]
    #[allow(clippy::cast_ptr_alignment)]
    fn atomic_u64(&self, off: usize) -> &AtomicU64 {
        assert!(off + 8 <= self.len && off.is_multiple_of(8));
        // SAFETY: `MapViewOfFile` base is page-aligned and `off` is 8-aligned inside `self.len`.
        unsafe { &*self.base.add(off).cast::<AtomicU64>() }
    }

    pub fn load_u32(&self, off: usize, order: Ordering) -> u32 {
        self.atomic_u32(off).load(order)
    }

    pub fn store_u32(&self, off: usize, val: u32, order: Ordering) {
        self.atomic_u32(off).store(val, order);
    }

    pub fn load_u64(&self, off: usize, order: Ordering) -> u64 {
        self.atomic_u64(off).load(order)
    }

    pub fn read_bytes(&self, off: usize, dst: &mut [u8]) {
        assert!(off.checked_add(dst.len()).is_some_and(|e| e <= self.len));
        for (i, b) in dst.iter_mut().enumerate() {
            *b = self.atomic_u8(off + i).load(Ordering::Relaxed);
        }
    }

    pub fn write_bytes(&self, off: usize, src: &[u8]) {
        assert!(off.checked_add(src.len()).is_some_and(|e| e <= self.len));
        for (i, &b) in src.iter().enumerate() {
            self.atomic_u8(off + i).store(b, Ordering::Relaxed);
        }
    }
}

impl Drop for MappedView {
    fn drop(&mut self) {
        // SAFETY: `self.base` came from `MapViewOfFile` and is unmapped exactly once.
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.base.cast::<c_void>(),
            });
        }
    }
}

/// Strictly one-shot publication cell for the adopted `PadShm` mapping.
struct OneShotViewCell {
    adopted: AtomicBool,
    ptr: AtomicPtr<MappedView>,
}

impl OneShotViewCell {
    const fn new() -> Self {
        Self {
            adopted: AtomicBool::new(false),
            ptr: AtomicPtr::new(core::ptr::null_mut()),
        }
    }

    fn is_adopted(&self) -> bool {
        self.adopted.load(Ordering::Acquire)
    }

    fn get(&self) -> Option<&'static MappedView> {
        let p = self.ptr.load(Ordering::Acquire);
        // SAFETY: once published via `adopt_once`, the leaked `MappedView` lives for this
        // ephemeral per-pad `WUDFHost` lifetime (`ProcessSharingDisabled`).
        (!p.is_null()).then(|| unsafe { &*p })
    }

    fn adopt_once(&self, view: MappedView) -> bool {
        if self
            .adopted
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let leaked: &'static mut MappedView = Box::leak(Box::new(view));
        self.ptr.store(leaked, Ordering::Release);
        true
    }
}

/// Verify BOTH owner SID (`S-1-5-18`) AND DACL (non-NULL, strictly `S-1-5-18` allowed ACEs only)
/// on a duplicated kernel section handle BEFORE calling `MapViewOfFile`.
fn verify_section_security(handle: HANDLE) -> SectionSecurity {
    let mut owner_sid = PSID::default();
    let mut dacl: *mut ACL = core::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `handle` is validated by the kernel; `sd` is freed with `LocalFree` below.
    let err = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner_sid),
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
    };
    if err.0 != 0 {
        return SectionSecurity::QueryFailed;
    }

    let result = inspect_owner_and_dacl(owner_sid, dacl);

    if !sd.0.is_null() {
        // SAFETY: `sd` was allocated by `GetSecurityInfo` and must be freed with `LocalFree`.
        let _ = unsafe { LocalFree(HLOCAL(sd.0)) };
    }
    result
}

fn inspect_owner_and_dacl(owner_sid: PSID, dacl: *const ACL) -> SectionSecurity {
    if owner_sid.0.is_null() || dacl.is_null() {
        return SectionSecurity::Untrusted;
    }
    // SAFETY: `owner_sid` points inside the live `sd` returned by `GetSecurityInfo`.
    if !unsafe { IsWellKnownSid(owner_sid, WinLocalSystemSid) }.as_bool() {
        return SectionSecurity::Untrusted;
    }
    // SAFETY: `dacl` is a non-null `ACL` inside `sd` returned by `GetSecurityInfo`.
    let ace_count = unsafe { (*dacl).AceCount };
    if ace_count == 0 {
        return SectionSecurity::Untrusted;
    }
    for i in 0..u32::from(ace_count) {
        let mut ace_ptr: *mut c_void = core::ptr::null_mut();
        // SAFETY: `dacl` is valid and `i < AceCount`.
        if unsafe { GetAce(dacl, i, &mut ace_ptr) }.is_err() || ace_ptr.is_null() {
            return SectionSecurity::QueryFailed;
        }
        // SAFETY: `GetAce` returned a pointer to an `ACE_HEADER` within `dacl`.
        let header = unsafe { &*ace_ptr.cast::<ACE_HEADER>() };
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE
            || usize::from(header.AceSize) < core::mem::size_of::<ACCESS_ALLOWED_ACE>()
        {
            return SectionSecurity::Untrusted;
        }
        // SAFETY: `AceType == ACCESS_ALLOWED_ACE_TYPE` and `AceSize >= size_of::<ACCESS_ALLOWED_ACE>()`.
        let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
        let sid_ptr = (&raw const ace.SidStart).cast::<c_void>().cast_mut();
        // SAFETY: `SidStart` begins a valid SID inside the kernel-returned `ACL`.
        if !unsafe { IsWellKnownSid(PSID(sid_ptr), WinLocalSystemSid) }.as_bool() {
            return SectionSecurity::Untrusted;
        }
    }
    SectionSecurity::LocalSystemOnly
}

fn raw_to_handle(raw: u64) -> Option<HANDLE> {
    let val = usize::try_from(raw).ok().filter(|&v| v != 0)?;
    Some(HANDLE(val as *mut c_void))
}

struct BootInner {
    mailbox_name: String,
    boot: Option<MappedView>,
    state: MailboxState,
}

impl BootInner {
    fn ensure_boot(&mut self) -> Option<&MappedView> {
        if self.boot.is_none() {
            self.boot = MappedView::open_named_readonly(&self.mailbox_name, PAD_BOOTSTRAP_SIZE);
        }
        self.boot.as_ref()
    }
}

/// Per-device sealed channel client (`ProcessSharingDisabled` gives one device per `WUDFHost`).
pub struct ChannelClient {
    data: OneShotViewCell,
    inner: Mutex<Option<BootInner>>,
    /// Single lock serializing all `out_ring` publications across WDF IOCTL threads and `tick_loop`.
    publish_lock: Mutex<()>,
}

impl Default for ChannelClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ChannelClient {
    pub const fn new() -> Self {
        Self {
            data: OneShotViewCell::new(),
            inner: Mutex::new(None),
            publish_lock: Mutex::new(()),
        }
    }

    pub fn init(&self, pad_index: u8, mailbox_name: [u8; MAILBOX_NAME_LEN]) {
        let name = core::str::from_utf8(&mailbox_name)
            .unwrap_or_default()
            .to_owned();
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *g = Some(BootInner {
            mailbox_name: name,
            boot: None,
            state: MailboxState::new(u32::from(pad_index), std::process::id()),
        });
    }

    pub fn is_adopted(&self) -> bool {
        self.data.is_adopted()
    }

    /// Read the 128-bit `proof_challenge` stamped by `LocalSystem` in the read-only `boot`
    /// mailbox. Returns `None` once `PadShm` is adopted or if the mailbox is not ready.
    pub fn read_challenge(&self) -> Option<[u8; 16]> {
        if self.data.is_adopted() {
            return None;
        }
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let inner = g.as_mut()?;
        if inner.state.is_adopted() {
            return None;
        }
        let boot_view = inner.ensure_boot()?;
        // Host writes `host_proto` and initial `proof_challenge` before releasing `magic`,
        // and rotates `proof_challenge` under the `challenge_seq` seqlock on retries.
        if boot_view.load_u32(offsets::BOOT_MAGIC, Ordering::Acquire) != BOOT_MAGIC {
            return None;
        }
        if boot_view.load_u32(offsets::BOOT_HOST_PROTO, Ordering::Relaxed) != VHID_PROTO_VERSION {
            return None;
        }
        for _ in 0..2 {
            let g1 = boot_view.load_u32(offsets::BOOT_CHALLENGE_SEQ, Ordering::Acquire);
            if g1 & 1 != 0 {
                continue;
            }
            let mut challenge = [0u8; 16];
            boot_view.read_bytes(offsets::BOOT_PROOF_CHALLENGE, &mut challenge);
            fence(Ordering::Acquire);
            let g2 = boot_view.load_u32(offsets::BOOT_CHALLENGE_SEQ, Ordering::Acquire);
            if g1 == g2 {
                return Some(challenge);
            }
        }
        None
    }

    /// Pump the read-only bootstrap mailbox until the single `LocalSystem`-only `PadShm` is
    /// adopted. Once adopted, returns immediately (one-shot invariant) and bumps heartbeat.
    pub fn pump(&self) {
        if let Some(view) = self.data.get() {
            view.store_u32(
                offsets::SHM_DRIVER_PROTO,
                VHID_PROTO_VERSION,
                Ordering::Relaxed,
            );
            view.store_u32(offsets::SHM_DRIVER_REV, VHID_DRIVER_REV, Ordering::Relaxed);
            let hb = view
                .load_u32(offsets::SHM_DRIVER_HEARTBEAT, Ordering::Relaxed)
                .wrapping_add(1);
            view.store_u32(offsets::SHM_DRIVER_HEARTBEAT, hb, Ordering::Release);
            return;
        }

        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(inner) = g.as_mut() else {
            return;
        };
        if inner.state.is_adopted() {
            return;
        }
        let Some(boot_view) = inner.ensure_boot() else {
            return;
        };

        // Acquire ordering: load `BOOT_MAGIC` first, then `BOOT_HANDLE_SEQ` (Acquire) BEFORE
        // `BOOT_HANDLE_PID` and `BOOT_DATA_HANDLE` so we never pair a new seq with stale handle.
        let magic = boot_view.load_u32(offsets::BOOT_MAGIC, Ordering::Acquire);
        let host_proto = boot_view.load_u32(offsets::BOOT_HOST_PROTO, Ordering::Relaxed);
        let handle_seq = boot_view.load_u32(offsets::BOOT_HANDLE_SEQ, Ordering::Acquire);
        let handle_pid = boot_view.load_u32(offsets::BOOT_HANDLE_PID, Ordering::Relaxed);
        let data_handle = boot_view.load_u64(offsets::BOOT_DATA_HANDLE, Ordering::Relaxed);

        let snapshot = PadBootstrap {
            magic,
            host_proto,
            data_handle,
            handle_pid,
            handle_seq,
            proof_challenge: [0u8; 16],
            challenge_seq: 0,
            _reserved: 0,
        };

        match inner.state.evaluate(&snapshot) {
            MailboxVerdict::WaitingForHost
            | MailboxVerdict::AlreadyAdopted
            | MailboxVerdict::ProtoMismatch { .. }
            | MailboxVerdict::NoNewDelivery => {}
            MailboxVerdict::InspectHandle { handle, seq } => {
                let Some(h) = raw_to_handle(handle) else {
                    let _ = inner
                        .state
                        .verify_and_adopt(seq, SectionSecurity::QueryFailed, || None);
                    return;
                };
                // Verify owner SID (S-1-5-18) AND SY-only non-NULL DACL BEFORE MapViewOfFile.
                let security = verify_section_security(h);
                let mut candidate_view: Option<MappedView> = None;
                let verdict = inner.state.verify_and_adopt(seq, security, || {
                    let mapped = MappedView::map_handle_rw(h, PAD_SHM_SIZE)?;
                    let header = SectionHeader {
                        magic: mapped.load_u32(offsets::SHM_MAGIC, Ordering::Acquire),
                        pad_index: mapped.load_u32(offsets::SHM_PAD_INDEX, Ordering::Acquire),
                        mapped_len: mapped.len(),
                    };
                    candidate_view = Some(mapped);
                    Some(header)
                });

                // Close `h` ONLY after it was adopted (never close untrusted/rejected handles).
                if verdict.should_close_handle() {
                    // SAFETY: `h` was verified as the host's `PadShm` and mapped above; the mapped
                    // view keeps the section live after closing the duplicated handle.
                    let _ = unsafe { CloseHandle(h) };
                    if let Some(view) = candidate_view
                        && self.data.adopt_once(view)
                    {
                        if let Some(adopted) = self.data.get() {
                            adopted.store_u32(
                                offsets::SHM_DRIVER_PROTO,
                                VHID_PROTO_VERSION,
                                Ordering::Relaxed,
                            );
                            adopted.store_u32(
                                offsets::SHM_DRIVER_REV,
                                VHID_DRIVER_REV,
                                Ordering::Relaxed,
                            );
                            adopted.store_u32(offsets::SHM_DRIVER_HEARTBEAT, 1, Ordering::Release);
                        }
                        // Unmap read-only bootstrap mailbox after one-shot adoption.
                        inner.boot = None;
                    }
                }
            }
        }
    }

    /// Read the host's 64-byte input report under the `input_gen` seqlock.
    pub fn read_input(&self, dst: &mut [u8; 64]) -> bool {
        let Some(view) = self.data.get() else {
            return false;
        };
        for _ in 0..2 {
            let g1 = view.load_u32(offsets::SHM_INPUT_GEN, Ordering::Acquire);
            if g1 & 1 != 0 {
                continue;
            }
            view.read_bytes(offsets::SHM_INPUT, dst);
            fence(Ordering::Acquire);
            let g2 = view.load_u32(offsets::SHM_INPUT_GEN, Ordering::Acquire);
            if g1 == g2 {
                return true;
            }
        }
        false
    }

    /// Publish one clamped game output report into the 56-slot ring under `publish_lock`.
    /// Returns `false` if `PadShm` is not adopted yet so the caller can latch the report.
    pub fn publish_output(&self, report: &[u8]) -> bool {
        let Some(view) = self.data.get() else {
            return false;
        };
        let len = clamp_report_len(report.len());
        if len == 0 {
            return true;
        }
        let mut padded = [0u8; 64];
        padded[..len].copy_from_slice(&report[..len]);

        let _guard = self
            .publish_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let head = view.load_u32(offsets::SHM_RING_HEAD, Ordering::Relaxed);
        let slot_idx = (head % OUT_RING_LEN) as usize;
        let off = offsets::SHM_OUT_RING + slot_idx * offsets::OUT_SLOT_SIZE;
        view.write_bytes(off + 4, &padded);
        view.store_u32(off, len as u32, Ordering::Relaxed);
        fence(Ordering::Release);
        view.store_u32(
            offsets::SHM_RING_HEAD,
            head.wrapping_add(1),
            Ordering::Release,
        );
        true
    }
}
