//! What Windows itself says about the sign-in that a child session should get.
//! Asked only after Windows has refused it with 2055, a number that names no
//! cause. Reads and never changes a setting, sends nothing, and says only fixed
//! words and Windows' numbers: no account, name or password.

use super::rdp::setting;
use std::mem::size_of;
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{
            Authentication::Identity::*, Authorization::ConvertSidToStringSidW,
            Credentials::SecHandle,
        },
        System::Registry::HKEY_LOCAL_MACHINE,
    },
    core::{PWSTR, w},
};

/// The answer of Windows' CredSSP package to the first step of passing the
/// current sign-in on, as the RDP control has to begin too. Only the owner's
/// helper may ask, since it runs as the person signed in. The step stays on
/// this PC: its message is freed unsent. `SEC_I_CONTINUE_NEEDED` is a yes.
pub(super) fn first_step() -> i32 {
    let mut credential = SecHandle::default();
    // SAFETY: The strings are static and every out pointer is a live local. Each
    // handle is released once, and only after the call that filled it succeeded.
    unsafe {
        if let Err(error) = AcquireCredentialsHandleW(
            None,
            w!("CREDSSP"),
            SECPKG_CRED_OUTBOUND,
            None,
            None,
            None,
            None,
            &mut credential,
            None,
        ) {
            return error.code().0;
        }
        let mut token = SecBuffer {
            BufferType: SECBUFFER_TOKEN,
            ..Default::default()
        };
        let mut output = SecBufferDesc {
            ulVersion: SECBUFFER_VERSION,
            cBuffers: 1,
            pBuffers: &mut token,
        };
        let mut context = SecHandle::default();
        let mut attributes = 0;
        // The control always connects a child session to this name.
        let target = w!("TERMSRV/localhost");
        let status = InitializeSecurityContextW(
            Some(&credential),
            None,
            Some(target.as_ptr()),
            ISC_REQ_DELEGATE
                | ISC_REQ_REPLAY_DETECT
                | ISC_REQ_SEQUENCE_DETECT
                | ISC_REQ_CONFIDENTIALITY
                | ISC_REQ_ALLOCATE_MEMORY,
            0,
            SECURITY_NATIVE_DREP,
            None,
            0,
            Some(&mut context),
            Some(&mut output),
            &mut attributes,
            None,
        );
        if !token.pvBuffer.is_null() {
            let _ = FreeContextBuffer(token.pvBuffer);
        }
        if status.is_ok() {
            let _ = DeleteSecurityContext(&context);
        }
        let _ = FreeCredentialsHandle(&credential);
        status.0
    }
}

/// How somebody signed in or unlocked last, and what limits passing it on.
#[derive(Debug, PartialEq, Eq)]
pub struct Facts {
    pub last_used: &'static str,
    pub account: &'static str,
    pub hello_only: bool,
    pub ntlm_out_blocked: bool,
    pub ntlm_in_blocked: bool,
    pub remote_guard_required: bool,
}

/// How somebody signed in or unlocked last. An unlock counts too, so somebody who signed in with
/// a password can be at "pin" here.
pub fn last_used() -> &'static str {
    crate::steam::registry_string(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\LogonUI",
        "LastLoggedOnProvider",
    )
    .map_or("unknown", |provider| way(&provider))
}

/// Asked by the host, which may read every sign-in on this PC.
pub fn facts() -> Facts {
    const NTLM: windows::core::PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Lsa\MSV1_0");
    let number = |key, name| setting(key, name).unwrap_or(0);
    Facts {
        last_used: last_used(),
        account: account().unwrap_or("unknown"),
        hello_only: number(
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\PasswordLess\Device"),
            w!("DevicePasswordLessBuildVersion"),
        ) == 2,
        // 1 only writes the traffic down.
        ntlm_out_blocked: number(NTLM, w!("RestrictSendingNTLMTraffic")) == 2,
        ntlm_in_blocked: number(NTLM, w!("RestrictReceivingNTLMTraffic")) != 0,
        remote_guard_required: number(
            w!(r"SOFTWARE\Policies\Microsoft\Windows\CredentialsDelegation"),
            w!("RestrictedRemoteAdministration"),
        ) != 0,
    }
}

/// Windows' own credential providers by their fixed class IDs.
fn way(provider: &str) -> &'static str {
    match provider.to_ascii_uppercase().as_str() {
        "{60B78E88-EAD8-445C-9CFD-0B87F74EA6CD}" => "password",
        "{D6886603-9D2F-4EB2-B667-1971041FA96B}" => "pin",
        "{8AF662BF-65A0-4D0A-A540-A338A999D36F}" => "face",
        "{BEC09223-B018-416D-A0AC-523971B639F5}" => "fingerprint",
        _ => "other",
    }
}

fn kind(sid: &str, package: &str) -> Option<&'static str> {
    if sid.starts_with("S-1-12-1-") {
        return Some("entra");
    }
    // Windows' own accounts for the desktop and fonts sign in to the session too.
    if !sid.starts_with("S-1-5-21-") {
        return None;
    }
    Some(match package {
        "CloudAP" => "microsoft",
        "NTLM" | "Negotiate" | "MICROSOFT_AUTHENTICATION_PACKAGE_V1_0" => "local",
        "Kerberos" => "domain",
        _ => "other",
    })
}

/// The kind of account that is signed in to this process's session.
fn account() -> Option<&'static str> {
    let session = crate::process::current_session().ok()?;
    let (mut count, mut list) = (0u32, std::ptr::null_mut());
    // SAFETY: Windows fills `list` with `count` identifiers and each record it
    // returns stays valid until it is freed, once, after its last use.
    unsafe {
        LsaEnumerateLogonSessions(&mut count, &mut list).ok().ok()?;
        if list.is_null() {
            return None;
        }
        let found = std::slice::from_raw_parts(list, count as usize)
            .iter()
            .find_map(|id| {
                let mut data = std::ptr::null_mut();
                LsaGetLogonSessionData(id, &mut data).ok().ok()?;
                let record = data.as_ref()?;
                let mut text = PWSTR::null();
                let kind = (record.Size as usize >= size_of::<SECURITY_LOGON_SESSION_DATA>()
                    && record.Session == session
                    && !record.Sid.is_invalid()
                    && !record.AuthenticationPackage.Buffer.is_null()
                    && ConvertSidToStringSidW(record.Sid, &mut text).is_ok())
                .then(|| {
                    let package = std::slice::from_raw_parts(
                        record.AuthenticationPackage.Buffer.0,
                        usize::from(record.AuthenticationPackage.Length) / 2,
                    );
                    kind(
                        &text.to_string().unwrap_or_default(),
                        &String::from_utf16_lossy(package),
                    )
                })
                .flatten();
                if !text.is_null() {
                    LocalFree(Some(HLOCAL(text.0.cast())));
                }
                let _ = LsaFreeReturnBuffer(data.cast());
                kind
            });
        let _ = LsaFreeReturnBuffer(list.cast());
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fixed_words_describe_a_sign_in() {
        assert_eq!(way("{60b78e88-ead8-445c-9cfd-0b87f74ea6cd}"), "password");
        assert_eq!(way("{D6886603-9D2F-4EB2-B667-1971041FA96B}"), "pin");
        assert_eq!(way("somebody"), "other");
        assert_eq!(kind("S-1-5-21-1-2-3-1001", "CloudAP"), Some("microsoft"));
        assert_eq!(kind("S-1-5-21-1-2-3-1001", "NTLM"), Some("local"));
        assert_eq!(kind("S-1-12-1-1-2-3-4", "CloudAP"), Some("entra"));
        assert_eq!(kind("S-1-5-21-1-2-3-1001", "somebody"), Some("other"));
        // The desktop's own account in every session.
        assert_eq!(kind("S-1-5-90-0-1", "Negotiate"), None);
    }

    /// Reads only. How this PC is signed in to is not the test's business.
    #[test]
    fn windows_answers_without_a_connection() {
        assert_ne!(first_step(), 0, "one step alone never completes a sign-in");
        facts();
    }
}
