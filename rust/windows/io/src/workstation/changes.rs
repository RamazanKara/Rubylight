//! The switches of Windows that Work needs, for [`butterpollo_session::workstation::windows_changes`].
//! Only these four values are ever written. Policies, the firewall, Network Level Authentication and
//! the port of Remote Desktop are read at most.

use super::{ConnectionStatus, SessionProtocol, rdp, supervisor::setup};
use crate::user_folder::{ExpectedUser, UserContext, UserFolderError};
use butterpollo_session::workstation::windows_changes::{Stands, Switch, Windows};
use std::{fs::File, io, path::Path};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SERVICE_ALREADY_RUNNING, WIN32_ERROR},
        System::{
            Registry::*,
            RemoteDesktop::{WTSEnableChildSessions, WTSIsChildSessionsEnabled},
            Services::*,
        },
    },
    core::{BOOL, Owned, PCWSTR, w},
};

const CLIPBOARD: PCWSTR = w!(r"Software\Microsoft\Clipboard");

/// Keep the profile and all its ancestors pinned until the last write or removal.
pub struct ThisPc {
    _profile: Vec<File>,
}

/// Only the installed host may offer or carry out a repair.
pub fn installed() -> bool {
    crate::process::is_system()
        && std::env::current_exe()
            .is_ok_and(|exe| exe.parent().is_some_and(crate::service::registered_in))
}

impl ThisPc {
    pub fn open(directory: &Path) -> io::Result<Self> {
        // Undo is independent of the current edition, encoder and service registration.
        if !crate::process::is_system() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            _profile: setup::pin_private(directory, true).map_err(other)?,
        })
    }
}

fn done(result: WIN32_ERROR) -> io::Result<()> {
    result.ok().map_err(io::Error::from)
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{error:#}"))
}

/// `name` of an open key. Anything that is no number of four bytes is an error, and stays.
fn read(key: HKEY, name: PCWSTR) -> io::Result<Option<u32>> {
    let (mut value, mut len) = (0u32, size_of::<u32>() as u32);
    // SAFETY: the key is open, the name is terminated, and `len` is the size of `value`.
    let result = unsafe {
        RegGetValueW(
            key,
            None,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut len),
        )
    };
    if result == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    done(result)?;
    Ok(Some(value))
}

/// Writes or removes `name`, on the disk at once: after a power cut the note would else not know
/// its own value again.
fn write(key: HKEY, name: PCWSTR, value: Option<u32>) -> io::Result<()> {
    // SAFETY: the key is open and the name is terminated. The four bytes live through the call.
    unsafe {
        match value {
            Some(value) => done(RegSetValueExW(
                key,
                name,
                None,
                REG_DWORD,
                Some(&value.to_ne_bytes()),
            ))?,
            None => match RegDeleteValueW(key, name) {
                ERROR_FILE_NOT_FOUND => {}
                result => done(result)?,
            },
        }
        done(RegFlushKey(key))
    }
}

fn open(root: HKEY, path: PCWSTR, access: REG_SAM_FLAGS) -> io::Result<Owned<HKEY>> {
    let mut key = HKEY::default();
    // SAFETY: the path is terminated, and a key that opened is closed once by its owner.
    unsafe {
        done(RegOpenKeyExW(root, path, None, access, &mut key))?;
        Ok(Owned::new(key))
    }
}

fn clipboard_name(switch: Switch) -> PCWSTR {
    if switch == Switch::ClipboardSync {
        w!("EnableCloudClipboard")
    } else {
        w!("EnableClipboardHistory")
    }
}

/// Runs `work` with the registry of `account`, with that person's rights: a link they put there
/// leads nowhere they could not write anyway. `None`: somebody else or nobody is at the PC.
fn with_account<T>(
    account: Option<&str>,
    work: impl FnOnce(HKEY) -> io::Result<T>,
) -> io::Result<Option<T>> {
    let expected = ExpectedUser {
        session_id: None,
        account_sid: Some(
            account
                .filter(|id| !id.is_empty())
                .ok_or(io::ErrorKind::InvalidInput)?
                .to_owned(),
        ),
    };
    let inside = || {
        let mut hive = HKEY::default();
        // SAFETY: opens the hive of the person this thread acts as, never a cached one, and its
        // owner closes it once.
        let hive = unsafe {
            done(RegOpenCurrentUser((KEY_READ | KEY_WRITE).0, &mut hive))?;
            Owned::new(hive)
        };
        work(*hive)
    };
    match UserContext::open(&expected).and_then(|person| person.run(inside)) {
        Ok(result) => result.map(Some),
        Err(UserFolderError::NoConsoleUser | UserFolderError::IdentityChanged) => Ok(None),
        Err(error) => Err(other(error)),
    }
}

fn start_service() -> windows::core::Result<()> {
    // SAFETY: each handle is fresh and closed once by its owner, and the names are terminated.
    unsafe {
        let manager = Owned::new(OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?);
        let service = Owned::new(OpenServiceW(*manager, w!("TermService"), SERVICE_START)?);
        match StartServiceW(*service, None) {
            Err(error) if error.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Ok(()),
            result => result,
        }
    }
}

impl Windows for ThisPc {
    fn open_note(&self, path: &Path) -> io::Result<Option<File>> {
        if !setup::policy_exists(path).map_err(other)? {
            return Ok(None);
        }
        let mut pins = setup::pin_private(path, false).map_err(other)?;
        Ok(Some(pins.pop().ok_or(io::ErrorKind::InvalidData)?))
    }

    fn stands(&self, switch: Switch, account: Option<&str>) -> io::Result<Stands> {
        Ok(Stands::At(match switch {
            Switch::ChildSessions => {
                let mut enabled = BOOL(0);
                // SAFETY: `enabled` is a live BOOL that Windows writes only on success.
                unsafe { WTSIsChildSessionsEnabled(&mut enabled) }.ok()?;
                Some(u32::from(enabled.as_bool()))
            }
            Switch::RemoteDesktop => read(
                *open(HKEY_LOCAL_MACHINE, rdp::SWITCH_KEY, KEY_QUERY_VALUE)?,
                rdp::SWITCH,
            )?,
            Switch::ClipboardHistory | Switch::ClipboardSync => {
                let found = with_account(account, |hive| {
                    match open(hive, CLIPBOARD, KEY_QUERY_VALUE) {
                        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                        key => read(*key?, clipboard_name(switch)),
                    }
                })?;
                let Some(found) = found else {
                    return Ok(Stands::Away);
                };
                found
            }
        }))
    }

    fn set(&self, switch: Switch, account: Option<&str>, value: Option<u32>) -> io::Result<()> {
        if value.is_some_and(|v| v > 1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        match switch {
            Switch::ChildSessions => {
                // SAFETY: takes one BOOL and touches no memory of ours.
                unsafe { WTSEnableChildSessions(value == Some(1)) }.ok()?;
            }
            Switch::RemoteDesktop => {
                let on = value == Some(switch.wanted());
                if on && (rdp::policy().is_some() || rdp::replacement_configured()) {
                    return Err(other("a policy or another program decides here"));
                }
                write(
                    *open(
                        HKEY_LOCAL_MACHINE,
                        rdp::SWITCH_KEY,
                        KEY_QUERY_VALUE | KEY_SET_VALUE,
                    )?,
                    rdp::SWITCH,
                    value,
                )?;
                // Windows follows the switch at once, if its service runs.
                if on && let Err(error) = start_service() {
                    tracing::warn!(%error, "Windows' Remote Desktop service could not be started");
                }
            }
            Switch::ClipboardHistory | Switch::ClipboardSync => {
                with_account(account, |hive| {
                    let mut key = HKEY::default();
                    // SAFETY: the path is terminated, and the key is closed once by its owner.
                    let key = unsafe {
                        done(RegCreateKeyExW(
                            hive,
                            CLIPBOARD,
                            None,
                            None,
                            REG_OPTION_NON_VOLATILE,
                            KEY_SET_VALUE | KEY_QUERY_VALUE,
                            None,
                            &mut key,
                            None,
                        ))?;
                        Owned::new(key)
                    };
                    write(*key, clipboard_name(switch), value)
                })?
                .ok_or_else(|| other("somebody else is at the PC now"))?;
            }
        }
        Ok(())
    }

    fn valid_account(&self, account: &str) -> bool {
        super::identity::valid_user_sid(account)
    }

    fn account(&self) -> io::Result<String> {
        UserContext::current()
            .map(|person| person.account().to_owned())
            .map_err(other)
    }

    fn reachable(&self) -> Option<bool> {
        crate::firewall::remote_desktop_reachable()
            .inspect_err(|error| tracing::debug!("the firewall rules can't be read: {error:#}"))
            .ok()
    }

    /// Another program's session beside the person's own counts as one over Remote Desktop too: it
    /// comes in the same way.
    fn in_use(&self, switch: Switch) -> io::Result<bool> {
        if !matches!(switch, Switch::ChildSessions | Switch::RemoteDesktop) {
            return Ok(false);
        }
        let now = super::inventory().map_err(other)?;
        Ok(sessions_in_use(&now.sessions))
    }
}

// A recovery journal, even a readable one, cannot identify a live session as ours.
fn sessions_in_use(sessions: &[super::SessionInfo]) -> bool {
    sessions.iter().any(|session| {
        matches!(
            session.protocol,
            SessionProtocol::RemoteDesktop | SessionProtocol::Unknown
        ) && !matches!(
            session.connection_status,
            ConnectionStatus::Listen
                | ConnectionStatus::Reset
                | ConnectionStatus::Down
                | ConnectionStatus::Init
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workstation::SessionInfo;

    #[test]
    fn remote_sessions_are_never_discounted_for_a_leftover_journal() {
        for connection_status in [ConnectionStatus::Active, ConnectionStatus::Disconnected] {
            for protocol in [SessionProtocol::RemoteDesktop, SessionProtocol::Unknown] {
                let session = SessionInfo {
                    session_id: 3,
                    connection_status,
                    connection_status_code: 0,
                    protocol,
                    protocol_type: None,
                    is_console_session: false,
                    belongs_to_console_account: Some(true),
                };
                assert!(sessions_in_use(&[session]));
            }
        }
        assert!(!sessions_in_use(&[]));
    }
}
