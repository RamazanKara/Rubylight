// Copyright (c) 2027 RamazanKara (https://github.com/RamazanKara/Rubylight)
// SPDX-License-Identifier: MIT
//
// Sealed shared-memory channel client with C2 security repairs:
// 1. Mailbox name carries a random 128-bit suffix read from the devnode's `DEVPROPERTY`.
// 2. Every duplicated `PadShm` handle is checked with `GetSecurityInfo(OWNER_SECURITY_INFORMATION)`
//    and `IsWellKnownSid(..., WinLocalSystemSid)` BEFORE `MapViewOfFile`.
// 3. One-shot adoption: once a valid `LocalSystem`-owned `PadShm` is adopted, no subsequent
//    mailbox write can replace `OneShotViewCell`.

//! Sealed shared-memory channel between the `LocalSystem` host and `rubylight_vhid`.

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

use rubylight_vgamepad_proto::vhid_pad::{
    AdoptResult, MAILBOX_NAME_LEN, MailboxState, MailboxVerdict, OUT_RING_LEN, PAD_BOOTSTRAP_SIZE,
    PAD_SHM_SIZE, PadBootstrap, SectionHeader, SectionOwner, VHID_DRIVER_REV, VHID_PROTO_VERSION,
    clamp_report_len, offsets,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows::Win32::Security::{
    IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, WinLocalSystemSid,
};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
    UnmapViewOfFile,
};
use windows::core::PCWSTR;

const FILE_MAP_RW: u32 = FILE_MAP_READ.0 | FILE_MAP_WRITE.0;

/// Bounds- and alignment-checked view over a mapped shared-memory section.
pub struct MappedView {
    base: *mut u8,
    len: usize,
    access: Mutex<()>,
}

// SAFETY: `base` points to a process-wide Win32 mapping alive until `Drop`.
unsafe impl Send for MappedView {}
// SAFETY: `access` serializes potentially overlapping local widths; cross-process accesses use
// aligned atomics and sequence fences.
unsafe impl Sync for MappedView {}

impl MappedView {
    fn open_named(name: &str, len: usize) -> Option<Self> {
        let wide: Vec<u16> = name.encode_utf16().chain(core::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated for the duration of `OpenFileMappingW`.
        let handle = unsafe { OpenFileMappingW(FILE_MAP_RW, false, PCWSTR(wide.as_ptr())) }.ok()?;
        // SAFETY: `handle` is valid; map `len` bytes RW and immediately close the handle (the
        // view holds a kernel reference to the section).
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, len) };
        // SAFETY: `handle` was opened above and is owned exclusively here.
        let _ = unsafe { CloseHandle(handle) };
        if view.Value.is_null() {
            return None;
        }
        Some(Self {
            base: view.Value.cast(),
            len,
            access: Mutex::new(()),
        })
    }

    fn map_handle(handle: HANDLE, len: usize) -> Option<Self> {
        // SAFETY: `handle` has already been verified as `LocalSystem`-owned via `GetSecurityInfo`.
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, len) };
        if view.Value.is_null() {
            return None;
        }
        Some(Self {
            base: view.Value.cast(),
            len,
            access: Mutex::new(()),
        })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.access
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[inline]
    fn atomic_u8(&self, off: usize) -> &AtomicU8 {
        assert!(off < self.len);
        // SAFETY: `off < self.len` inside the live mapping; `AtomicU8` has alignment 1.
        unsafe { &*self.base.add(off).cast::<AtomicU8>() }
    }

    #[inline]
    fn atomic_u32(&self, off: usize) -> &AtomicU32 {
        assert!(off + 4 <= self.len && off.is_multiple_of(4));
        // SAFETY: `MapViewOfFile` base is page-aligned and `off` is 4-aligned inside `self.len`.
        unsafe { &*self.base.add(off).cast::<AtomicU32>() }
    }

    #[inline]
    fn atomic_u64(&self, off: usize) -> &AtomicU64 {
        assert!(off + 8 <= self.len && off.is_multiple_of(8));
        // SAFETY: `MapViewOfFile` base is page-aligned and `off` is 8-aligned inside `self.len`.
        unsafe { &*self.base.add(off).cast::<AtomicU64>() }
    }

    pub fn load_u32(&self, off: usize, order: Ordering) -> u32 {
        let _g = self.lock();
        self.atomic_u32(off).load(order)
    }

    pub fn store_u32(&self, off: usize, val: u32, order: Ordering) {
        let _g = self.lock();
        self.atomic_u32(off).store(val, order);
    }

    pub fn load_u64(&self, off: usize, order: Ordering) -> u64 {
        let _g = self.lock();
        self.atomic_u64(off).load(order)
    }

    pub fn read_bytes(&self, off: usize, dst: &mut [u8]) {
        assert!(off.checked_add(dst.len()).is_some_and(|e| e <= self.len));
        let _g = self.lock();
        for (i, b) in dst.iter_mut().enumerate() {
            *b = self.atomic_u8(off + i).load(Ordering::Relaxed);
        }
    }

    pub fn write_bytes(&self, off: usize, src: &[u8]) {
        assert!(off.checked_add(src.len()).is_some_and(|e| e <= self.len));
        let _g = self.lock();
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
/// Once adopted, the pointer is immutable for the ephemeral `WUDFHost` lifetime.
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
            // Drop `view` immediately rather than leaking or overwriting.
            return false;
        }
        let leaked: &'static mut MappedView = Box::leak(Box::new(view));
        self.ptr.store(leaked, Ordering::Release);
        true
    }
}

/// Verify that the duplicated kernel section handle is owned by `NT AUTHORITY\SYSTEM` (`S-1-5-18`)
/// BEFORE calling `MapViewOfFile` (Review C2).
fn verify_section_owner(handle: HANDLE) -> SectionOwner {
    let mut owner_sid = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `handle` is validated by the kernel; `sd` is freed with `LocalFree` on success.
    let err = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner_sid),
            None,
            None,
            None,
            Some(&mut sd),
        )
    };
    if err.0 != 0 {
        return SectionOwner::QueryFailed;
    }
    let is_system = if owner_sid.0.is_null() {
        false
    } else {
        // SAFETY: `owner_sid` points inside `sd`, which stays live until `LocalFree` below.
        unsafe { IsWellKnownSid(owner_sid, WinLocalSystemSid) }.as_bool()
    };
    if !sd.0.is_null() {
        // SAFETY: `sd` was allocated by `GetSecurityInfo` and must be freed with `LocalFree`.
        let _ = unsafe { LocalFree(HLOCAL(sd.0)) };
    }
    if is_system {
        SectionOwner::LocalSystem
    } else {
        SectionOwner::Untrusted
    }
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

/// Per-device sealed channel client (`ProcessSharingDisabled` gives one device per `WUDFHost`).
pub struct ChannelClient {
    data: OneShotViewCell,
    inner: Mutex<Option<BootInner>>,
}

impl ChannelClient {
    pub const fn new() -> Self {
        Self {
            data: OneShotViewCell::new(),
            inner: Mutex::new(None),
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

    pub fn data(&self) -> Option<&'static MappedView> {
        self.data.get()
    }

    /// Pump the bootstrap mailbox until the single `LocalSystem`-owned `PadShm` is adopted.
    /// Once adopted, this returns immediately (one-shot invariant) and updates health stamps.
    pub fn pump(&self) {
        if let Some(view) = self.data.get() {
            view.store_u32(offsets::SHM_DRIVER_PROTO, VHID_PROTO_VERSION, Ordering::Relaxed);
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
        if inner.boot.is_none() {
            inner.boot = MappedView::open_named(&inner.mailbox_name, PAD_BOOTSTRAP_SIZE);
        }
        let Some(boot_view) = inner.boot.as_ref() else {
            return;
        };

        let snapshot = PadBootstrap {
            magic: boot_view.load_u32(offsets::BOOT_MAGIC, Ordering::Acquire),
            host_proto: boot_view.load_u32(offsets::BOOT_HOST_PROTO, Ordering::Acquire),
            driver_pid: boot_view.load_u32(offsets::BOOT_DRIVER_PID, Ordering::Relaxed),
            driver_proto: boot_view.load_u32(offsets::BOOT_DRIVER_PROTO, Ordering::Relaxed),
            data_handle: boot_view.load_u64(offsets::BOOT_DATA_HANDLE, Ordering::Acquire),
            handle_pid: boot_view.load_u32(offsets::BOOT_HANDLE_PID, Ordering::Acquire),
            handle_seq: boot_view.load_u32(offsets::BOOT_HANDLE_SEQ, Ordering::Acquire),
        };

        match inner.state.evaluate(&snapshot) {
            MailboxVerdict::WaitingForHost | MailboxVerdict::AlreadyAdopted => {}
            MailboxVerdict::ProtoMismatch { .. } => {
                // Fail closed: report driver protocol for diagnostics, never publish PID.
                boot_view.store_u32(offsets::BOOT_DRIVER_PROTO, VHID_PROTO_VERSION, Ordering::Release);
            }
            MailboxVerdict::NoNewDelivery => {
                boot_view.store_u32(offsets::BOOT_DRIVER_PROTO, VHID_PROTO_VERSION, Ordering::Relaxed);
                boot_view.store_u32(offsets::BOOT_DRIVER_PID, std::process::id(), Ordering::Release);
            }
            MailboxVerdict::InspectHandle { handle, seq } => {
                boot_view.store_u32(offsets::BOOT_DRIVER_PROTO, VHID_PROTO_VERSION, Ordering::Relaxed);
                let Some(h) = raw_to_handle(handle) else {
                    let _ = inner.state.verify_and_adopt(seq, SectionOwner::QueryFailed, || None);
                    return;
                };
                // C2: Verify kernel-object owner SID is strictly S-1-5-18 BEFORE MapViewOfFile.
                let owner = verify_section_owner(h);
                let mut candidate_view: Option<MappedView> = None;
                let verdict = inner.state.verify_and_adopt(seq, owner, || {
                    let mapped = MappedView::map_handle(h, PAD_SHM_SIZE)?;
                    let header = SectionHeader {
                        magic: mapped.load_u32(offsets::SHM_MAGIC, Ordering::Acquire),
                        pad_index: mapped.load_u32(offsets::SHM_PAD_INDEX, Ordering::Acquire),
                        mapped_len: mapped.len(),
                    };
                    candidate_view = Some(mapped);
                    Some(header)
                });
                // Always close the duplicated section handle (whether adopted or rejected):
                // if adopted, the mapped view keeps the section alive.
                // SAFETY: `h` was duplicated into our handle table and is closed once here.
                let _ = unsafe { CloseHandle(h) };

                if verdict == AdoptResult::Adopted
                    && let Some(view) = candidate_view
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
                    // Release bootstrap mailbox view after one-shot adoption.
                    inner.boot = None;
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
            let g2 = view.load_u32(offsets::SHM_INPUT_GEN, Ordering::Acquire);
            if g1 == g2 {
                return true;
            }
        }
        false
    }

    /// Publish one clamped game output report into both the legacy slot and the 56-slot ring.
    pub fn publish_output(&self, report: &[u8]) {
        let Some(view) = self.data.get() else {
            return;
        };
        let len = clamp_report_len(report.len());
        if len == 0 {
            return;
        }
        let mut padded = [0u8; 64];
        padded[..len].copy_from_slice(&report[..len]);
        view.write_bytes(offsets::SHM_OUTPUT, &padded);
        let seq = view
            .load_u32(offsets::SHM_OUT_SEQ, Ordering::Relaxed)
            .wrapping_add(1);
        view.store_u32(offsets::SHM_OUT_SEQ, seq, Ordering::Release);

        if view.load_u32(offsets::SHM_OUT_RING_VER, Ordering::Acquire) >= 2
            && view.len() >= PAD_SHM_SIZE
        {
            let head = view.load_u32(offsets::SHM_RING_HEAD, Ordering::Relaxed);
            let slot_idx = (head % OUT_RING_LEN) as usize;
            let off = offsets::SHM_OUT_RING + slot_idx * offsets::OUT_SLOT_SIZE;
            view.write_bytes(off + 4, &padded);
            view.store_u32(off, len as u32, Ordering::Relaxed);
            view.store_u32(offsets::SHM_OUT_RING_LEN, OUT_RING_LEN, Ordering::Relaxed);
            view.store_u32(offsets::SHM_RING_HEAD, head.wrapping_add(1), Ordering::Release);
        }
    }
}
