//! Keeps Windows' own drivers for Xbox-style pads delivering to a live desktop window manager.
//!
//! xinputhid sits on every Xbox-style HID pad, the host's VHF pads included, and hands each report
//! only to the process id it read last from its "system info" WNF state; 0 means everyone. Windows'
//! input manager (ism.dll) writes it when a session's dwm starts. Its code also clears it at an
//! orderly end, which no closing session was seen to do. A dwm that ends with its session ("I
//! forgot my PIN" opens one, so does a second user, and so does every Workstation child session)
//! leaves its id behind, and every pad xinputhid loads for afterwards delivers nothing: no gamepad
//! at the lock screen, nor in anything that reads the pad through Raw Input. For XInput a dead id
//! changes nothing. The host deletes its pads on sleep (the VHF power contract), so xinputhid loads
//! again on each wake and reads the stale id each time. While it is loaded it follows each write at
//! once, and goes back to everyone when the process it names ends: a pad that stays plugged in is
//! silent only while the other session is open, and a repair needs no new pad (two PCs, 15 presses
//! each: none through Raw Input before, all 15 after).
//!
//! xusb22 (Xbox 360, ViGEmBus's pad too) and xboxgip (cabled Xbox One and Series) read the same
//! state, but serve the process it names besides the program in front. A stale id takes the pad
//! only from Windows' own input manager there: the lock screen and menus. (Read in the drivers of
//! Windows 10 19041 and Windows 11 26100, not measured.)
//!
//! So the host puts the console session's dwm back in that state, as that dwm did itself: at its
//! start, before it creates such a pad, and once a child session of its own is open or gone. The
//! console's is the right one meanwhile too: the pads belong to the console, and a background
//! game's own pad (`private_pad`) passes none of these drivers. A closing session's dwm wrote
//! nothing at its end (measured), so a repair made meanwhile stays. Only Window Manager accounts
//! may write the state, so the write runs on that dwm's token. Nothing happens when the state
//! already names it, was never written or holds more than one id, the host isn't SYSTEM, or no
//! console dwm is found; a failure is logged once and never stops the caller.

use std::sync::atomic::{AtomicBool, Ordering};

/// xinputhid's "system info" state, WNF_SHEL_GAMECONTROLLER_LISTENER_INFO in Windows' symbols: the
/// dwm process id it delivers reports to.
const SYSTEM_INFO: u64 = 0x0d83_063e_a3bc_8075;

/// The id to publish, if any: the console session's dwm when the state names anything else, 0
/// included, which an input manager leaves that is shut down in order.
/// `current`: the id the state holds, None when it was never written. That stays: xinputhid then
/// delivers to everyone, and an id would shut the others out. `dwms`: each running dwm.exe as
/// (pid, session).
pub(super) fn repair_target(
    current: Option<u32>,
    dwms: &[(u32, u32)],
    console: u32,
) -> Option<u32> {
    let current = current?;
    let (pid, _) = dwms.iter().find(|(_, session)| *session == console)?;
    (current != *pid).then_some(*pid)
}

/// The id in the bytes a state holds. None for anything but the one number that Windows 10 and 11
/// keep there: nobody wrote it, or it has a meaning that isn't known and must not be written over.
pub(super) fn target_in(state: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(state.try_into().ok()?))
}

/// Point Windows' Xbox pad drivers at the console session's dwm when they name another process.
/// Takes a few milliseconds and never fails the caller.
pub fn ensure_live_dwm() {
    #[cfg(test)]
    tests::ASKED.with(|asked| asked.set(asked.get() + 1));
    static WARNED: AtomicBool = AtomicBool::new(false);
    warn_once(windows_impl::ensure_live_dwm(), &WARNED);
}

/// Whether this failure was the first and so was logged.
fn warn_once(result: anyhow::Result<()>, warned: &AtomicBool) -> bool {
    let Err(error) = result else { return false };
    let first = !warned.swap(true, Ordering::Relaxed);
    if first {
        tracing::warn!(error = %format!("{error:#}"), "could not check which process Windows' Xbox controller drivers deliver to; a pad may stay silent at the lock screen and in some programs");
    }
    first
}

#[cfg(windows)]
mod windows_impl {
    use super::{SYSTEM_INFO, repair_target, target_in};
    use anyhow::{Context, Result, bail};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::{
        Win32::{
            Foundation::HANDLE,
            Security::{
                DuplicateTokenEx, SecurityImpersonation, TOKEN_DUPLICATE, TOKEN_IMPERSONATE,
                TOKEN_QUERY, TokenImpersonation,
            },
            System::{
                LibraryLoader::{GetModuleHandleW, GetProcAddress},
                Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
            },
        },
        core::{s, w},
    };

    type QueryState = unsafe extern "system" fn(
        name: *const u64,
        type_id: *const core::ffi::c_void,
        scope: *const core::ffi::c_void,
        stamp: *mut u32,
        buffer: *mut core::ffi::c_void,
        size: *mut u32,
    ) -> i32;
    type UpdateState = unsafe extern "system" fn(
        name: *const u64,
        buffer: *const core::ffi::c_void,
        length: u32,
        type_id: *const core::ffi::c_void,
        scope: *const core::ffi::c_void,
        matching_stamp: u32,
        check_stamp: u32,
    ) -> i32;

    /// STATUS_OBJECT_NAME_NOT_FOUND.
    const NO_SUCH_STATE: i32 = 0xC000_0034_u32 as i32;

    /// Every running dwm.exe as (pid, session).
    pub(super) fn dwms() -> Result<Vec<(u32, u32)>> {
        Ok(crate::process::processes()?
            .into_iter()
            .filter(|p| p.name.eq_ignore_ascii_case("dwm.exe"))
            .filter_map(|p| Some((p.pid, crate::process::process_session(p.pid).ok()?)))
            .collect())
    }

    pub(super) fn ensure_live_dwm() -> Result<()> {
        if !crate::process::is_system() {
            return Ok(());
        }
        let current = read_target()?;
        let console = crate::process::console_session();
        let Some(pid) = repair_target(current, &dwms()?, console) else {
            return Ok(());
        };
        publish_as(pid)?;
        tracing::info!(
            previous = ?current,
            dwm = pid,
            session = console,
            "Windows' Xbox controller drivers delivered to a process that is not the console's window manager; pointed them back"
        );
        Ok(())
    }

    /// The ntdll export `name`, as `F`.
    ///
    /// # Safety
    /// `F` must be the function pointer type of that export.
    unsafe fn ntdll<F: Copy>(name: windows::core::PCSTR) -> Result<F> {
        // SAFETY: ntdll is loaded in every process; the caller vouches for `F`, a function pointer
        // of the same size as the address.
        unsafe {
            let module = GetModuleHandleW(w!("ntdll.dll"))?;
            let Some(address) = GetProcAddress(module, name) else {
                bail!("ntdll lacks {}", name.display());
            };
            Ok(std::mem::transmute_copy(&address))
        }
    }

    /// The process id the state names; None when it holds something else (`target_in`) or this
    /// Windows has no such state.
    pub(super) fn read_target() -> Result<Option<u32>> {
        // SAFETY: `QueryState` is this export's signature.
        let query: QueryState = unsafe { ntdll(s!("NtQueryWnfStateData")) }?;
        let mut stamp = 0u32;
        let mut buffer = [0u8; 16];
        let mut size = buffer.len() as u32;
        // SAFETY: every pointer is a live local and `size` is the capacity of `buffer`.
        let status = unsafe {
            query(
                &SYSTEM_INFO,
                std::ptr::null(),
                std::ptr::null(),
                &mut stamp,
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status == NO_SUCH_STATE {
            return Ok(None);
        }
        if status < 0 {
            bail!(
                "reading the gamepad filter's state failed (0x{:08x})",
                status as u32
            );
        }
        Ok(buffer.get(..size as usize).and_then(target_in))
    }

    /// Write `pid` to the state on `pid`'s own token (a dwm: the Window Manager group may write
    /// it, SYSTEM only read it).
    fn publish_as(pid: u32) -> Result<()> {
        // SAFETY: `UpdateState` is this export's signature.
        let update: UpdateState = unsafe { ntdll(s!("NtUpdateWnfStateData")) }?;
        let token = impersonation_token(pid).context("taking the window manager's token")?;
        let _acting = crate::user_folder::Impersonation::begin(Some(&token))?;
        let bytes = pid.to_le_bytes();
        // SAFETY: `SYSTEM_INFO` and `bytes` outlive the call; the length is that of `bytes`.
        let status = unsafe {
            update(
                &SYSTEM_INFO,
                bytes.as_ptr().cast(),
                bytes.len() as u32,
                std::ptr::null(),
                std::ptr::null(),
                0,
                0,
            )
        };
        if status < 0 {
            bail!(
                "writing the gamepad filter's state failed (0x{:08x})",
                status as u32
            );
        }
        Ok(())
    }

    /// An impersonation token duplicated from process `pid`'s.
    fn impersonation_token(pid: u32) -> Result<OwnedHandle> {
        // SAFETY: each handle the calls return is owned by an OwnedHandle that closes it once;
        // out-pointers are live locals.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
            let process = OwnedHandle::from_raw_handle(process.0);
            let mut token = HANDLE::default();
            OpenProcessToken(
                HANDLE(process.as_raw_handle()),
                TOKEN_DUPLICATE | TOKEN_QUERY,
                &mut token,
            )?;
            let token = OwnedHandle::from_raw_handle(token.0);
            let mut duplicate = HANDLE::default();
            DuplicateTokenEx(
                HANDLE(token.as_raw_handle()),
                TOKEN_IMPERSONATE | TOKEN_QUERY,
                None,
                SecurityImpersonation,
                TokenImpersonation,
                &mut duplicate,
            )?;
            Ok(OwnedHandle::from_raw_handle(duplicate.0))
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
