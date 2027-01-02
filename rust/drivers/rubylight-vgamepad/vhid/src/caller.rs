// Copyright (c) 2027 RamazanKara (https://github.com/RamazanKara/Rubylight)
// SPDX-License-Identifier: MIT

//! Caller token verification for [`rubylight_vgamepad_proto::vhid_pad::ChannelProof`].
//!
//! Strictly requires `NT AUTHORITY\SYSTEM` (`S-1-5-18`, `WinLocalSystemSid`) via
//! `WdfRequestImpersonate(SecurityIdentification)`. Standard users, elevated administrators,
//! and `LocalService` callers are refused so no untrusted process can read `WUDFHost` PID
//! or arm Steam Deck proof exchanges.

use core::ffi::c_void;
use core::mem::size_of;

use wdk_sys::{PVOID, WDFREQUEST, call_unsafe_wdf_function_binding};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{
    GetTokenInformation, IsWellKnownSid, TOKEN_USER, TokenUser, WinLocalSystemSid,
};

use crate::nt_success;

/// `GetCurrentThreadToken()` pseudo-handle: resolves only the impersonated client token,
/// never `WUDFHost`'s own `LocalService` token.
const BORROWED_THREAD_TOKEN: HANDLE = HANDLE(-5isize as *mut c_void);
const MAX_TOKEN_USER_BYTES: u32 = 4096;

/// Returns `true` strictly when the caller behind `request` runs as `LocalSystem` (`S-1-5-18`).
pub fn is_local_system(request: WDFREQUEST) -> bool {
    let mut allowed = false;
    // SAFETY: `request` is a live WDF callback request; WDF invokes `evt_impersonate`
    // synchronously before returning, so `allowed` outlives the pointer passed in `context`.
    let status = unsafe {
        call_unsafe_wdf_function_binding!(
            WdfRequestImpersonate,
            request,
            wdk_sys::_SECURITY_IMPERSONATION_LEVEL::SecurityIdentification,
            Some(evt_impersonate),
            (&raw mut allowed).cast()
        )
    };
    nt_success(status) && allowed
}

unsafe extern "C" fn evt_impersonate(_request: WDFREQUEST, context: PVOID) {
    // SAFETY: `is_local_system` passes a live `&mut bool` exclusively owned for this call.
    unsafe { *context.cast::<bool>() = current_thread_is_local_system() };
}

fn current_thread_is_local_system() -> bool {
    let mut len = 0u32;
    // SAFETY: probing required buffer length for `TokenUser` on the borrowed thread token.
    let _ = unsafe { GetTokenInformation(BORROWED_THREAD_TOKEN, TokenUser, None, 0, &mut len) };
    if len == 0 || len > MAX_TOKEN_USER_BYTES {
        return false;
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(size_of::<u64>())];
    // SAFETY: `buf` is 8-aligned and has at least `len` writable bytes.
    let ok = unsafe {
        GetTokenInformation(
            BORROWED_THREAD_TOKEN,
            TokenUser,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            len,
            &mut len,
        )
    }
    .is_ok();
    if !ok {
        return false;
    }
    // SAFETY: Windows wrote a valid `TOKEN_USER` and its pointed SID inside `buf`.
    let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    // SAFETY: `user.User.Sid` points into `buf` which stays live through this call.
    unsafe { IsWellKnownSid(user.User.Sid, WinLocalSystemSid) }.as_bool()
}
