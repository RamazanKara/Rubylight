//! Folder trust verification, ownership checks and ACL helpers for Rubylight setup.
use super::{line, links::Link, run, system32};
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, HANDLE},
        Security::PSID,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_MODE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, GetFileInformationByHandle,
            GetFileType, OPEN_EXISTING,
        },
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

/// Why a folder is not Rubylight's alone. Errors reading the folder are not one.
#[derive(Debug)]
pub enum Untrusted {
    /// A link: what setup writes or deletes there would be somewhere else.
    Link(Link),
    /// Someone other than Administrators, SYSTEM or TrustedInstaller may have made or changed
    /// it. Setup takes its own folders back, and that alone stops nobody (#331).
    Account(String),
}
impl std::fmt::Display for Untrusted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Link(link) => link.fmt(f),
            Self::Account(why) => f.write_str(why),
        }
    }
}
impl std::error::Error for Untrusted {}
fn is_link(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref(), Some(Untrusted::Link(_)))
}
/// Keeps the first error of several steps in `first`, so that the next ones still run. A link's
/// is returned at once: setup writes nothing more there.
pub fn go_on(first: &mut Option<anyhow::Error>, step: Result<()>) -> Result<()> {
    match step {
        Err(error) if is_link(&error) => return Err(error),
        Err(error) => _ = first.get_or_insert(error),
        Ok(()) => {}
    }
    Ok(())
}
/// What came of locking down `folder`, one of Rubylight's own. What Windows did not allow is only
/// logged: who may change a folder stops nobody (#331). A link does, setup would write through it.
pub fn unless_linked(folder: &Path, locked: Result<()>) -> Result<()> {
    match locked {
        Err(error) if !is_link(&error) => {
            line(format!(
                "note: {} keeps its permissions: {error:#}",
                folder.display()
            ));
            Ok(())
        }
        locked => locked,
    }
}
#[cfg(test)]
pub fn trusted_folder(folder: &Path) -> Result<()> {
    if let Err(error) = std::fs::symlink_metadata(folder) {
        return if error.kind() == std::io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(error.into())
        };
    }
    no_reparse_points(folder)?;
    trusted_owner(folder)?;
    if let Some(writer) = other_writer(folder)? {
        return Err(Untrusted::Account(format!(
            "{} may be changed by {writer}, not only Administrators, SYSTEM or TrustedInstaller",
            folder.display()
        ))
        .into());
    }
    Ok(())
}
/// [`trusted_folder`] for an existing `folder` and everything in it, which
/// also no one else may change or add to: the owner of any entry can change
/// its permissions back, and anyone they let write can plant settings. A
/// missing `folder` is an error. Of each folder in `opaque` (which the host
/// lets users write into and checks itself) only the folder is checked.
/// Entries setup may not read count as untrusted too. An entry removed
/// after its folder was listed (the running host replaces its files) is
/// skipped: nothing of it is left, and only the trusted can add to a folder
/// that passed.
pub fn trusted_tree(folder: &Path, opaque: &[PathBuf]) -> Result<()> {
    let mut pending = vec![folder.to_path_buf()];
    while let Some(path) = pending.pop() {
        match trusted_entry(&path, path != folder, opaque) {
            Ok(entries) => pending.extend(entries),
            Err(error) if path != folder && vanished(&path, &error) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
/// One entry of [`trusted_tree`] checked, returning the entries in it to
/// check next. A link of an administrator's `inside` it is fine: nobody else
/// can turn it.
fn trusted_entry(path: &Path, inside: bool, opaque: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let metadata = std::fs::symlink_metadata(path)?;
    if let Some(link) = Link::at(path)? {
        return if inside && link.trusted() {
            Ok(Vec::new())
        } else {
            Err(Untrusted::Link(link).into())
        };
    }
    let checked = trusted_owner(path)
        .and_then(|()| other_writer(path))
        .and_then(|writer| match writer {
            Some(writer) => Err(Untrusted::Account(format!(
                "{} may be changed by {writer}, not only Administrators, SYSTEM or TrustedInstaller",
                path.display()
            ))
            .into()),
            None => Ok(()),
        });
    match checked {
        Ok(()) if metadata.is_dir() && !listed(path, opaque) => {
            entries(path).map_err(|error| denied_is_untrusted(error, path))
        }
        Ok(()) => Ok(Vec::new()),
        Err(error) => Err(denied_is_untrusted(error, path)),
    }
}
/// What is directly in `folder`.
fn entries(folder: &Path) -> Result<Vec<PathBuf>> {
    let entries = std::fs::read_dir(folder)?.map(|entry| entry.map(|entry| entry.path()));
    Ok(entries.collect::<std::io::Result<_>>()?)
}
/// Whether `path` is one of `folders`, by name as Windows compares them.
fn listed(path: &Path, folders: &[PathBuf]) -> bool {
    folders
        .iter()
        .any(|folder| folder.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
}
/// Whether `error`, about `path`, came from `path` being gone, which it
/// still is: not-found alone may also come from a path too long for the
/// calls that read permissions.
pub(super) fn vanished(path: &Path, error: &anyhow::Error) -> bool {
    not_found(error)
        && std::fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}
pub(super) fn not_found(error: &anyhow::Error) -> bool {
    use windows::Win32::Foundation::ERROR_PATH_NOT_FOUND;
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            || cause
                .downcast_ref::<windows::core::Error>()
                .is_some_and(|e| {
                    e.code() == ERROR_FILE_NOT_FOUND.to_hresult()
                        || e.code() == ERROR_PATH_NOT_FOUND.to_hresult()
                })
    })
}
/// An entry setup may not read: whoever owns it denied Administrators.
fn denied_is_untrusted(error: anyhow::Error, path: &Path) -> anyhow::Error {
    let denied = error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
            || cause
                .downcast_ref::<windows::core::Error>()
                .is_some_and(|e| e.code() == windows::Win32::Foundation::E_ACCESSDENIED)
    });
    if denied {
        Untrusted::Account(format!("{} may not be read: {error:#}", path.display())).into()
    } else {
        error
    }
}
/// The first account other than SYSTEM, Administrators or TrustedInstaller
/// (or the creator or owner, both trusted here) that `path`'s permissions
/// let change it or add to it.
pub(crate) fn other_writer(path: &Path) -> Result<Option<String>> {
    use windows::Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{Authorization::*, *},
    };
    // Reading, executing and synchronizing, as specific or generic rights.
    const READING: u32 = 0x1200a9 | 0x8000_0000 | 0x2000_0000;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: dacl and its entries point into descriptor until it is freed once below.
    unsafe {
        GetNamedSecurityInfoW(
            &HSTRING::from(path.as_os_str()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            &mut descriptor,
        )
        .ok()?;
        let result = (|| -> Result<Option<String>> {
            if dacl.is_null() {
                return Ok(Some("everyone (it has no permission list)".into()));
            }
            let mut size = ACL_SIZE_INFORMATION::default();
            GetAclInformation(
                dacl,
                (&raw mut size).cast(),
                std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )?;
            for index in 0..size.AceCount {
                let mut ace = std::ptr::null_mut();
                GetAce(dacl, index, &mut ace)?;
                let header = &*ace.cast::<ACE_HEADER>();
                match header.AceType {
                    // Allowed.
                    0 => {}
                    // Denied, plainly or for an object or a callback.
                    1 | 6 | 10 | 12 => continue,
                    other => return Ok(Some(format!("an access entry of type {other}"))),
                }
                if usize::from(header.AceSize) < std::mem::size_of::<ACCESS_ALLOWED_ACE>() {
                    return Ok(Some("a truncated access entry".into()));
                }
                let mask = (&raw const (*ace.cast::<ACCESS_ALLOWED_ACE>()).Mask).read();
                if mask & !READING == 0 {
                    continue;
                }
                let sid = PSID(
                    ace.cast::<u8>()
                        .add(std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart))
                        .cast(),
                );
                if !trusted_dacl_sid(sid) {
                    return Ok(Some(account_name(sid)));
                }
            }
            Ok(None)
        })();
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        result.with_context(|| format!("reading the permissions of {}", path.display()))
    }
}
/// `sid` in string form (`S-1-...`), if Windows can format it.
///
/// # Safety
/// `sid` must point to a valid SID.
unsafe fn sid_string(sid: PSID) -> Option<String> {
    use windows::Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Authorization::ConvertSidToStringSidW,
    };
    let mut text = PWSTR::null();
    // SAFETY: the caller ensures `sid` is valid; `text` is freed once below after it is read.
    unsafe {
        let formatted = ConvertSidToStringSidW(sid, &mut text)
            .ok()
            .and_then(|()| text.to_string().ok());
        if !text.is_null() {
            let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        }
        formatted
    }
}
/// Whether `sid` is TrustedInstaller's service SID.
///
/// # Safety
/// `sid` must point to a valid SID.
unsafe fn trusted_installer(sid: PSID) -> bool {
    // SAFETY: the caller ensures `sid` is valid.
    unsafe { sid_string(sid) }.is_some_and(|sid| sid == crate::acl::TRUSTED_INSTALLER)
}
/// Whether an allow ACE for `sid` is acceptable in a restricted folder or
/// ancestor DACL: SYSTEM, Administrators, Creator Owner/Rights,
/// TrustedInstaller, or an AppContainer package/capability SID
/// (`S-1-15-2-…`, `S-1-15-3-…`), which never grants rights on its own.
///
/// # Safety
/// `sid` must point to a valid SID.
unsafe fn trusted_dacl_sid(sid: PSID) -> bool {
    use windows::Win32::Security::{
        IsWellKnownSid, WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid, WinCreatorOwnerSid,
        WinLocalSystemSid,
    };
    // SAFETY: the caller ensures `sid` is valid.
    unsafe {
        [
            WinLocalSystemSid,
            WinBuiltinAdministratorsSid,
            WinCreatorOwnerSid,
            WinCreatorOwnerRightsSid,
        ]
        .into_iter()
        .any(|known| IsWellKnownSid(sid, known).as_bool())
            || sid_string(sid).is_some_and(|text| {
                text == crate::acl::TRUSTED_INSTALLER || !crate::acl::grants_alone(&text)
            })
    }
}
/// Whether no link is on the way to `folder` ([`super::followed`] took an administrator's out of
/// it) or inside it. What administrators may
/// not read yet is looked at once setup has taken the folder back ([`restrict_except`]).
pub fn unlinked(folder: &Path) -> Result<()> {
    no_reparse_ancestors(folder)?;
    match no_reparse_points(folder) {
        Err(error) if not_found(&error) || is_permission_denied(&error) => Ok(()),
        checked => checked,
    }
}
/// Whose `path` is, unless Administrators', SYSTEM's or TrustedInstaller's. Of a link, whose the
/// link itself is, not what it leads to.
pub(super) fn stranger(path: &Path) -> Result<Option<String>> {
    use windows::Win32::{
        Foundation::{CloseHandle, HLOCAL, LocalFree},
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
    };
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the handle is closed and the descriptor, which the owner points into, freed once below.
    unsafe {
        let handle = CreateFileW(
            &HSTRING::from(path.as_os_str()),
            READ_CONTROL.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )?;
        let read = GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        );
        let _ = CloseHandle(handle);
        read.ok()?;
        let trusted = IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool()
            || IsWellKnownSid(owner, WinLocalSystemSid).as_bool()
            || trusted_installer(owner);
        let stranger = (!trusted).then(|| account_name(owner));
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        Ok(stranger)
    }
}
/// Whether `folder` belongs to Administrators, SYSTEM or TrustedInstaller.
pub(super) fn trusted_owner(folder: &Path) -> Result<()> {
    match stranger(folder)? {
        None => Ok(()),
        Some(owner) => Err(Untrusted::Account(format!(
            "{} must be owned by Administrators, SYSTEM or TrustedInstaller, not {owner}",
            folder.display()
        ))
        .into()),
    }
}
/// `DOMAIN\name` for an account, or its SID when it has none (an account
/// deleted since, or one from an earlier Windows installation).
///
/// # Safety
/// `account` must point to a valid SID.
pub(super) unsafe fn account_name(account: PSID) -> String {
    use windows::Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Authorization::ConvertSidToStringSidW,
    };
    // SAFETY: the caller's SID is only read; the SID text is freed once.
    unsafe {
        if let Ok((domain, name)) = lookup_account(account) {
            return if domain.is_empty() {
                name
            } else {
                format!("{domain}\\{name}")
            };
        }
        let mut text = PWSTR::null();
        if ConvertSidToStringSidW(account, &mut text).is_err() {
            return "an unknown account".into();
        }
        let sid = text.to_string().unwrap_or_default();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}
/// The domain and name of an account.
///
/// # Safety
/// `account` must point to a valid SID.
unsafe fn lookup_account(account: PSID) -> Result<(String, String)> {
    use windows::Win32::Security::{LookupAccountSidW, SID_NAME_USE};
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    // SAFETY: both buffers are as long as the lengths passed with them.
    unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            account,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )?;
    }
    Ok((
        String::from_utf16_lossy(&domain[..domain_len as usize]),
        String::from_utf16_lossy(&name[..name_len as usize]),
    ))
}
/// Ensure no existing ancestor directory of `path` is a link; a drive that an administrator mounted
/// there is none, as its folders may have no other path. See [`super::followed`].
pub fn no_reparse_ancestors(path: &Path) -> Result<()> {
    for ancestor in path
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
    {
        if let Some(link) = Link::at(ancestor)?
            && !(link.trusted() && link.mounted_drive())
        {
            return Err(Untrusted::Link(link).into());
        }
    }
    Ok(())
}
/// Ensure no link is at `folder` or inside it.
pub fn no_reparse_points(folder: &Path) -> Result<()> {
    links_in(folder, &[], Links::None, false).map(|_| ())
}
/// The links inside `folder`, all an administrator's: nobody else can turn them, and setup leaves
/// them and what they lead to alone. An error for anyone else's, and for one at `folder`. Each
/// folder in `opaque` is looked at, but not into. With `take_back`, what is inside and [`is_closed`]
/// becomes administrators' alone until [`inherit_contents`] resets it: icacls can't open it.
fn administrators_links(
    folder: &Path,
    opaque: &[PathBuf],
    take_back: bool,
) -> Result<Vec<PathBuf>> {
    links_in(folder, opaque, Links::Administrators, take_back)
}
/// Whether administrators may not read `path` or change its permissions, as when only an account
/// deleted since may.
fn is_closed(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_DATA, READ_CONTROL,
        WRITE_DAC, WRITE_OWNER,
    };
    std::fs::OpenOptions::new()
        .access_mode(FILE_READ_DATA.0 | READ_CONTROL.0 | WRITE_DAC.0 | WRITE_OWNER.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
}
/// Which links [`links_in`] lets pass.
#[derive(Clone, Copy, PartialEq)]
enum Links {
    None,
    Administrators,
}
fn links_in(
    folder: &Path,
    opaque: &[PathBuf],
    pass: Links,
    take_back: bool,
) -> Result<Vec<PathBuf>> {
    let mut links = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(path) = pending.pop() {
        let mut look = || -> Result<Vec<PathBuf>> {
            let metadata = std::fs::symlink_metadata(&path)?;
            if let Some(link) = Link::at(&path)? {
                if pass == Links::None {
                    return Err(Untrusted::Link(link.unwanted()).into());
                }
                if path == folder || !link.trusted() {
                    return Err(Untrusted::Link(link).into());
                }
                links.push(path.clone());
                return Ok(Vec::new());
            }
            if listed(&path, opaque) {
                return Ok(Vec::new());
            }
            if take_back
                && path != folder
                && is_closed(&path)
                && let Err(error) = replace_permissions(&path, false, Some(folder))
            {
                if is_link(&error) || vanished(&path, &error) {
                    return Err(error);
                }
                line(format!("note: {} stays closed: {error:#}", path.display()));
                // Left out like a link: nobody has looked for links in it, and a file may have a
                // second name.
                links.push(path.clone());
                return Ok(Vec::new());
            }
            if metadata.is_dir() {
                entries(&path)
            } else {
                Ok(Vec::new())
            }
        };
        match look() {
            Ok(entries) => pending.extend(entries),
            // The running host replaces its files.
            Err(error) if path != folder && vanished(&path, &error) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(links)
}
/// Limit a folder to SYSTEM and Administrators (and, if `users_read`, read
/// access for users), replacing the owner and the entire permission list.
pub fn restrict(folder: &Path, users_read: bool) -> Result<()> {
    restrict_except(folder, users_read, &[])
}
/// Enable `SeTakeOwnershipPrivilege`, `SeBackupPrivilege`, and `SeRestorePrivilege`
/// on the current process token for the duration of this guard, restoring any
/// privilege that transitioned from disabled to enabled on drop so child processes
/// never inherit extra privileges.
pub(crate) struct ScopedPrivileges {
    token: Option<windows::Win32::Foundation::HANDLE>,
    restore_disabled: Vec<windows::Win32::Foundation::LUID>,
}

impl ScopedPrivileges {
    pub(crate) fn acquire() -> Self {
        use windows::Win32::{
            Foundation::{CloseHandle, HANDLE, LUID},
            Security::{
                AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_BACKUP_NAME,
                SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, SE_TAKE_OWNERSHIP_NAME,
                TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
            },
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        };
        let mut token = HANDLE::default();
        // SAFETY: `GetCurrentProcess()` is a pseudo-handle; `token` is closed in `Drop`.
        unsafe {
            if OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
            .is_err()
            {
                return Self {
                    token: None,
                    restore_disabled: Vec::new(),
                };
            }
            let mut restore_disabled = Vec::new();
            for name in [SE_TAKE_OWNERSHIP_NAME, SE_BACKUP_NAME, SE_RESTORE_NAME] {
                let mut luid = LUID::default();
                if LookupPrivilegeValueW(PCWSTR::null(), name, &mut luid).is_err() {
                    continue;
                }
                let privileges = TOKEN_PRIVILEGES {
                    PrivilegeCount: 1,
                    Privileges: [LUID_AND_ATTRIBUTES {
                        Luid: luid,
                        Attributes: SE_PRIVILEGE_ENABLED,
                    }],
                };
                let mut previous = TOKEN_PRIVILEGES::default();
                let mut return_len = 0u32;
                if AdjustTokenPrivileges(
                    token,
                    false,
                    Some(&privileges),
                    std::mem::size_of::<TOKEN_PRIVILEGES>() as u32,
                    Some(&mut previous),
                    Some(&mut return_len),
                )
                .is_ok()
                    && previous.PrivilegeCount == 1
                    && (previous.Privileges[0].Attributes.0 & SE_PRIVILEGE_ENABLED.0) == 0
                {
                    restore_disabled.push(luid);
                }
            }
            if restore_disabled.is_empty() {
                let _ = CloseHandle(token);
                return Self {
                    token: None,
                    restore_disabled,
                };
            }
            Self {
                token: Some(token),
                restore_disabled,
            }
        }
    }
}

impl Drop for ScopedPrivileges {
    fn drop(&mut self) {
        use windows::Win32::{
            Foundation::CloseHandle,
            Security::{
                AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, TOKEN_PRIVILEGES,
                TOKEN_PRIVILEGES_ATTRIBUTES,
            },
        };
        if let Some(token) = self.token.take() {
            // SAFETY: `token` came from `OpenProcessToken` and each LUID was enabled above;
            // disable them before closing `token` once.
            unsafe {
                for luid in self.restore_disabled.drain(..) {
                    let privileges = TOKEN_PRIVILEGES {
                        PrivilegeCount: 1,
                        Privileges: [LUID_AND_ATTRIBUTES {
                            Luid: luid,
                            Attributes: TOKEN_PRIVILEGES_ATTRIBUTES(0),
                        }],
                    };
                    let _ = AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None);
                }
                let _ = CloseHandle(token);
            }
        }
    }
}

fn is_permission_denied(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
            || cause
                .downcast_ref::<windows::core::Error>()
                .is_some_and(|e| e.code() == windows::Win32::Foundation::E_ACCESSDENIED)
    })
}

/// Whether `folder` is itself, not a link.
pub fn real_folder(folder: &Path) -> Result<()> {
    match Link::at(folder)? {
        Some(link) => Err(Untrusted::Link(link).into()),
        None => Ok(()),
    }
}
/// The error for a `folder` whose open handle turned out to be a link.
fn turned_into_link(folder: &Path) -> anyhow::Error {
    real_folder(folder)
        .err()
        .unwrap_or_else(|| anyhow::anyhow!("{} changed while setup opened it", folder.display()))
}
/// [`restrict`] for a folder holding the folders in `opaque`, which the host
/// lets users write into: links in them are no error, only a link in their
/// place. The new permissions reach no further than a folder with its own,
/// as the host gives these, and Windows carries them through no link either
/// (measured on Windows 11 with junctions and folder symbolic links).
pub fn restrict_except(folder: &Path, users_read: bool, opaque: &[PathBuf]) -> Result<()> {
    let mut deferred_reparse_check = false;
    if let Err(error) = administrators_links(folder, opaque, false) {
        if is_permission_denied(&error) {
            // Administrators were removed from `folder`'s DACL: ensure `folder`
            // itself is not a reparse point before taking ownership and fixing
            // its DACL, then verify its children immediately afterwards.
            real_folder(folder)?;
            deferred_reparse_check = true;
        } else {
            return Err(error);
        }
    }
    replace_permissions(folder, users_read, None)?;
    if deferred_reparse_check {
        administrators_links(folder, opaque, true)?;
    }
    Ok(())
}

/// Hold a non-reparse entry open without sharing delete access. Read its
/// identity from that handle so it can be compared after a second open.
struct PinnedEntry {
    handle: HANDLE,
    info: BY_HANDLE_FILE_INFORMATION,
}

impl Drop for PinnedEntry {
    fn drop(&mut self) {
        // SAFETY: CreateFileW returned this handle and we own it exclusively.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
    }
}

impl PinnedEntry {
    fn open(path: &Path, access: FILE_ACCESS_RIGHTS, share: FILE_SHARE_MODE) -> Result<Self> {
        // SAFETY: the name is live and terminated. The entry owns the handle
        // before any further check can fail, and its info is writable.
        let entry = unsafe {
            let handle = CreateFileW(
                &HSTRING::from(path.as_os_str()),
                (access | FILE_READ_ATTRIBUTES).0,
                share,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )?;
            let mut entry = Self {
                handle,
                info: BY_HANDLE_FILE_INFORMATION::default(),
            };
            GetFileInformationByHandle(handle, &mut entry.info)?;
            entry
        };
        if entry.info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(turned_into_link(path));
        }
        Ok(entry)
    }

    fn id(&self) -> (u32, u32, u32) {
        (
            self.info.dwVolumeSerialNumber,
            self.info.nFileIndexHigh,
            self.info.nFileIndexLow,
        )
    }
}

/// Keep both names fixed while checking the installation and starting its
/// program, even when the parent of the installation is user-writable.
pub(super) fn with_checked_program<T>(
    program: &Path,
    check: impl FnOnce(&Path) -> Result<()>,
    start: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let open = || PinnedEntry::open(program, FILE_READ_DATA, FILE_SHARE_READ);
    let image = open()?;
    // SAFETY: image owns this live handle through the call.
    let kind = unsafe { GetFileType(image.handle) };
    ensure!(
        kind == FILE_TYPE_DISK && image.info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0,
        "expected a regular host executable"
    );
    let folder = program.parent().context("missing installation directory")?;
    let _directory = PinnedEntry::open(
        folder,
        FILE_LIST_DIRECTORY,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?;
    check(program)?;
    ensure!(
        open()?.id() == image.id(),
        "host executable changed during verification"
    );
    start(program)
}

/// Gives `folder` itself the owner and permissions [`restrict`] does. A folder or file found inside
/// another folder, `within`, must still be there once it is open: only that one is known to be
/// Rubylight's, and until now others may have been able to put a link on the way. Nor may a file
/// have a second name, which could be anywhere.
fn replace_permissions(folder: &Path, users_read: bool, within: Option<&Path>) -> Result<()> {
    use windows::Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{Authorization::*, *},
        Storage::FileSystem::{READ_CONTROL, WRITE_DAC, WRITE_OWNER},
    };
    let _priv_guard = ScopedPrivileges::acquire();
    let sddl = restricted_sddl(users_read);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: descriptor owns the SID and ACL until LocalFree after the last call.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(sddl),
            1,
            &mut descriptor,
            None,
        )?;
        let result = (|| -> Result<()> {
            let mut owner = PSID::default();
            let mut defaulted = windows::core::BOOL(0);
            let mut present = windows::core::BOOL(0);
            let mut dacl = std::ptr::null_mut();
            GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted)?;
            GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted)?;
            let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
            let owner_handle = PinnedEntry::open(folder, WRITE_OWNER, share)?;
            if let Some(within) = within {
                ensure!(
                    owner_handle.info.nNumberOfLinks <= 1
                        && place_of(owner_handle.handle)?.starts_with(within.canonicalize()?),
                    "{} is not only in {}",
                    folder.display(),
                    within.display()
                );
            }
            // Take ownership first (using SeTakeOwnershipPrivilege) so Administrators
            // gain implicit WRITE_DAC even when stripped from the existing DACL.
            SetSecurityInfo(
                owner_handle.handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(owner),
                None,
                None,
                None,
            )
            .ok()?;
            // Keep `owner_handle` open (no `FILE_SHARE_DELETE`) while opening the `WRITE_DAC`
            // handle and confirm both handles refer to the exact same non-reparse object.
            // `READ_CONTROL` is required by `SetSecurityInfo` on `SE_FILE_OBJECT` when setting
            // a protected DACL so Windows can read the existing control bits/ACEs for
            // inheritance propagation; as the new owner, Administrators implicitly hold both
            // `READ_CONTROL` and `WRITE_DAC`.
            let dacl_handle = PinnedEntry::open(folder, WRITE_DAC | READ_CONTROL, share)?;
            ensure!(
                dacl_handle.id() == owner_handle.id(),
                "{} changed while applying permissions",
                folder.display()
            );
            SetSecurityInfo(
                dacl_handle.handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(dacl.cast_const()),
                None,
            )
            .ok()?;
            Ok(())
        })();
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        result.with_context(|| format!("setting permissions on {}", folder.display()))
    }
}
/// Where the open file or folder is, by the name Windows finds for it.
///
/// # Safety
/// `handle` must be an open file or folder.
unsafe fn place_of(handle: windows::Win32::Foundation::HANDLE) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Storage::FileSystem::{FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW};
    let mut name = vec![0; 32_768];
    // SAFETY: the caller's handle is open, and the buffer lives through the call.
    let length = unsafe { GetFinalPathNameByHandleW(handle, &mut name, FILE_NAME_NORMALIZED) };
    let name = name
        .get(..length as usize)
        .filter(|name| !name.is_empty())
        .ok_or_else(windows::core::Error::from_thread)?;
    Ok(std::ffi::OsString::from_wide(name).into())
}
fn restricted_sddl(users_read: bool) -> &'static str {
    if users_read {
        "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)"
    } else {
        "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
    }
}
/// Create `folder` (not its parents) with the permissions [`restrict`]
/// gives, from the start: a folder created in ProgramData first inherits
/// users' right to add to it. Fails if `folder` exists.
pub fn create_restricted(folder: &Path, users_read: bool) -> Result<()> {
    use windows::Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{Authorization::*, *},
        Storage::FileSystem::CreateDirectoryW,
    };
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: descriptor stays alive until LocalFree after CreateDirectoryW.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(restricted_sddl(users_read)),
            1,
            &mut descriptor,
            None,
        )?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let result = CreateDirectoryW(&HSTRING::from(folder.as_os_str()), Some(&attributes));
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        result.with_context(|| format!("creating {}", folder.display()))
    }
}
/// Switches off what [`ScopedPrivileges`] turns on while it lives, for tests: in some elevated shells
/// it is on from the start, and a closed folder opens all the same.
#[cfg(test)]
pub(crate) struct WithoutPrivileges(Vec<PCWSTR>);
#[cfg(test)]
impl WithoutPrivileges {
    pub(crate) fn new() -> Result<Self> {
        use windows::Win32::Security::{SE_BACKUP_NAME, SE_RESTORE_NAME, SE_TAKE_OWNERSHIP_NAME};
        let mut were_on = Self(Vec::new());
        for name in [SE_TAKE_OWNERSHIP_NAME, SE_BACKUP_NAME, SE_RESTORE_NAME] {
            if switch_privilege(name, false)? {
                were_on.0.push(name);
            }
        }
        Ok(were_on)
    }
}
#[cfg(test)]
impl Drop for WithoutPrivileges {
    fn drop(&mut self) {
        for name in &self.0 {
            let _ = switch_privilege(*name, true);
        }
    }
}
/// Turns this process's privilege `name` on or off. Whether it was on and is off now.
#[cfg(test)]
fn switch_privilege(name: PCWSTR, on: bool) -> Result<bool> {
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{
            AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
            TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let mut wanted = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        ..Default::default()
    };
    if on {
        wanted.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
    }
    let mut before = TOKEN_PRIVILEGES::default();
    let (size, mut length) = (std::mem::size_of::<TOKEN_PRIVILEGES>() as u32, 0);
    let mut token = HANDLE::default();
    // SAFETY: the token is closed once after its last use, and the buffers live through the calls.
    unsafe {
        LookupPrivilegeValueW(PCWSTR::null(), name, &mut wanted.Privileges[0].Luid)?;
        let access = TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY;
        OpenProcessToken(GetCurrentProcess(), access, &mut token)?;
        let (before, length) = (Some(&raw mut before), Some(&raw mut length));
        let done = AdjustTokenPrivileges(token, false, Some(&wanted), size, before, length);
        let _ = CloseHandle(token);
        done?;
    }
    // It lists only what it changed.
    let was_on = before.Privileges[0].Attributes.0 & SE_PRIVILEGE_ENABLED.0 != 0;
    Ok(!on && before.PrivilegeCount == 1 && was_on)
}
/// Gives `path` alone the owner and permissions in `sddl`, for tests in an elevated run: icacls
/// refuses an account that no longer exists.
#[cfg(test)]
pub(crate) fn set_permissions(path: &Path, sddl: &str) -> Result<()> {
    use windows::Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{Authorization::*, *},
    };
    let _privileges = ScopedPrivileges::acquire();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: descriptor stays alive until LocalFree after SetFileSecurityW.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(sddl),
            1,
            &mut descriptor,
            None,
        )?;
        let result = SetFileSecurityW(
            &HSTRING::from(path.as_os_str()),
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            descriptor,
        )
        .ok();
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        result.with_context(|| format!("setting the permissions of {}", path.display()))
    }
}
/// Operations `inherit_contents` runs on each target, in order: taking
/// ownership first grants Administrators `WRITE_DAC` so `/reset` succeeds
/// even when a non-admin owner stripped Administrators from the ACL.
pub(crate) const INHERIT_OPERATIONS: [(&[&str], &str); 2] = [
    (&["/setowner", "*S-1-5-32-544"], "setting ownership on"),
    (&["/reset"], "resetting permissions on"),
];
/// Reset a folder's contents to inherit the folder's permissions and belong
/// to Administrators, except the folders in `opaque` directly in it, which
/// keep their own and so does everything in them.
pub fn inherit_contents(folder: &Path, opaque: &[PathBuf]) -> Result<()> {
    inherit_contents_except(folder, opaque, |_| false)
}
/// What in `folder` inherits its permissions, and whether that goes for all in
/// it: not what is in `opaque`, nor what `keeps` its own by its name, also one
/// the running host made a moment ago. A folder with one of `opaque` somewhere
/// in it comes alone, followed by what else is in it.
pub(crate) fn inheriting(
    folder: &Path,
    opaque: &[PathBuf],
    keeps: impl Fn(&Path) -> bool,
) -> Result<Vec<(PathBuf, bool)>> {
    let mut entries = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(below) = folders.pop() {
        let listing = match std::fs::read_dir(&below) {
            // What is in it keeps its rights; the rest is done.
            Err(error) if below != folder => {
                crate::log::line(format!("warning: listing {}: {error}", below.display()));
                continue;
            }
            listing => listing?,
        };
        for entry in listing {
            let entry = entry?;
            let path = entry.path();
            if listed(&path, opaque) || keeps(&path) {
                continue;
            }
            let is_dir = entry.file_type()?.is_dir();
            let holds = is_dir
                && (opaque.iter()).any(|it| {
                    (it.ancestors().skip(1)).any(|it| listed(it, std::slice::from_ref(&path)))
                });
            if holds {
                folders.push(path.clone());
            }
            entries.push((path, is_dir && !holds));
        }
    }
    Ok(entries)
}
/// [`inherit_contents`], also leaving what `keeps` its own permissions. `opaque`
/// must name something then.
pub fn inherit_contents_except(
    folder: &Path,
    opaque: &[PathBuf],
    keeps: impl Fn(&Path) -> bool,
) -> Result<()> {
    // An administrator's links keep theirs too. A folder that only somebody
    // else may open is Rubylight's from here on, so icacls gets into it.
    let mut opaque = opaque.to_vec();
    opaque.extend(administrators_links(folder, &opaque, true)?);
    let entries = inheriting(folder, &opaque, keeps)?;
    if entries.is_empty() {
        return Ok(());
    }
    // Everything in one pass, unless something may be kept, even one made
    // only after the listing: then each entry on its own, recursing only
    // into folders, as icacls looks for a file's name in every folder below
    // it too.
    let targets = if opaque.is_empty() {
        vec![(folder.join("*"), true)]
    } else {
        entries
    };
    // Each change on every entry, as icacls goes on past a file it can't
    // change (/C).
    let mut failures = Vec::new();
    for (target, recurse) in targets {
        let target = target.display().to_string();
        for (change, failed) in INHERIT_OPERATIONS {
            let mut args = vec![target.as_str()];
            args.extend(change);
            if recurse {
                args.push("/T");
            }
            args.extend(["/C", "/L", "/Q"]);
            let (code, _) = run(&system32("icacls.exe"), &args, Duration::from_secs(300))?;
            if code != 0 {
                failures.push(format!("{failed} {target} failed ({code})"));
            }
        }
    }
    ensure!(failures.is_empty(), "{}", failures.join("; "));
    Ok(())
}
