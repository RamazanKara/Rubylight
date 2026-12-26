//! Windows registry read, enumeration and write helpers for Rubylight setup.
use super::wide;
use anyhow::{Result, bail};
use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS},
        System::Registry::*,
    },
    core::{PCWSTR, PWSTR},
};

/// A string value (REG_SZ or REG_EXPAND_SZ, unexpanded) in the 64-bit view.
pub fn registry_string(root: HKEY, path: &str, value: &str) -> Option<String> {
    registry_string_view(root, path, value, KEY_WOW64_64KEY)
}
pub fn registry_string_view(
    root: HKEY,
    path: &str,
    value: &str,
    view: REG_SAM_FLAGS,
) -> Option<String> {
    let key = open_key(root, path, KEY_READ | view)?;
    let name = wide(value);
    let mut size = 0u32;
    let mut kind = REG_VALUE_TYPE::default();
    // SAFETY: `key` is an open key, `name` is NUL-terminated and the second read gets a buffer of `bytes` bytes.
    unsafe {
        if RegQueryValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        ) != ERROR_SUCCESS
            || !matches!(kind, REG_SZ | REG_EXPAND_SZ)
            || size > 1 << 20
        {
            return None;
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut bytes = (buffer.len() * 2) as u32;
        if RegQueryValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        buffer.truncate((bytes as usize) / 2);
        let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..end]))
    }
}
pub fn registry_dword(root: HKEY, path: &str, value: &str, view: REG_SAM_FLAGS) -> Option<u32> {
    let key = open_key(root, path, KEY_READ | view)?;
    let name = wide(value);
    let mut data = 0u32;
    let mut size = 4u32;
    let mut kind = REG_VALUE_TYPE::default();
    // SAFETY: `key` is an open key, `name` is NUL-terminated and `data` holds the four bytes `size` names.
    unsafe {
        (RegQueryValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut kind),
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        ) == ERROR_SUCCESS
            && kind == REG_DWORD)
            .then_some(data)
    }
}
pub struct Key(pub HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key came from RegOpenKeyExW or RegCreateKeyExW and is closed only here.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}
pub fn open_key(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> Option<Key> {
    let path = wide(path);
    let mut key = HKEY::default();
    // SAFETY: `path` is NUL-terminated UTF-16 and `key` is a valid out-pointer.
    unsafe {
        (RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, access, &mut key) == ERROR_SUCCESS)
            .then_some(Key(key))
    }
}
pub fn subkeys(root: HKEY, path: &str, view: REG_SAM_FLAGS) -> Vec<String> {
    let Some(key) = open_key(root, path, KEY_READ | view) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        // SAFETY: `key` is an open key and `length` is the capacity of `name` in characters.
        let status = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
    }
    names
}
/// Value names and string data of a key's values.
pub fn values(root: HKEY, path: &str, view: REG_SAM_FLAGS) -> Vec<String> {
    let Some(key) = open_key(root, path, KEY_READ | view) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    let mut name = vec![0u16; 2048];
    let mut index = 0u32;
    loop {
        let mut length = name.len() as u32;
        // SAFETY: `key` is an open key and `length` is the capacity of `name` in characters.
        let status = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            )
        };
        if status == ERROR_MORE_DATA && name.len() < 65_536 {
            name.resize((name.len() * 2).min(65_536), 0);
            continue;
        }
        if status != ERROR_SUCCESS {
            break;
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
        index += 1;
    }
    names
}
pub fn delete_value(root: HKEY, path: &str, value: &str, view: REG_SAM_FLAGS) {
    if let Some(key) = open_key(root, path, KEY_SET_VALUE | view) {
        let value = wide(value);
        // SAFETY: `key` is an open key and `value` is NUL-terminated UTF-16.
        unsafe {
            let _ = RegDeleteValueW(key.0, PCWSTR(value.as_ptr()));
        }
    }
}
/// Write what was changed at `path` to the disk now. Windows does that by itself only some time
/// later, and a power cut in between undoes the change.
pub fn save_key(root: HKEY, path: &str, view: REG_SAM_FLAGS) {
    if let Some(key) = open_key(root, path, KEY_QUERY_VALUE | view) {
        // SAFETY: `key` is an open key.
        unsafe {
            let _ = RegFlushKey(key.0);
        }
    }
}
pub fn delete_key(root: HKEY, path: &str) {
    let path = wide(path);
    // SAFETY: `root` is a predefined key and `path` is NUL-terminated UTF-16.
    unsafe {
        let _ = RegDeleteTreeW(root, PCWSTR(path.as_ptr()));
        let _ = RegDeleteKeyExW(root, PCWSTR(path.as_ptr()), KEY_WOW64_64KEY.0, None);
    }
}
/// Delete `path` if nothing is in it, then the keys above it up to `top`, as
/// long as each is empty. A key with any value or subkey stays, with those
/// above it, and so does one that cannot be read.
pub fn delete_empty_keys(root: HKEY, path: &str, top: &str) {
    let mut path = path;
    while is_empty_key(root, path) {
        let name = wide(path);
        // SAFETY: `root` is a predefined key and `name` is NUL-terminated UTF-16.
        let status =
            unsafe { RegDeleteKeyExW(root, PCWSTR(name.as_ptr()), KEY_WOW64_64KEY.0, None) };
        if status != ERROR_SUCCESS || path == top {
            return;
        }
        let Some((parent, _)) = path.rsplit_once('\\') else {
            return;
        };
        path = parent;
    }
}
/// Whether the key is there and holds neither values nor subkeys. Counted by
/// Windows: RegDeleteKeyExW deletes a key with its values, so a failed read
/// must not pass for an empty key.
fn is_empty_key(root: HKEY, path: &str) -> bool {
    let Some(key) = open_key(root, path, KEY_READ | KEY_WOW64_64KEY) else {
        return false;
    };
    let (mut subkeys, mut values) = (0u32, 0u32);
    // SAFETY: `key` is an open key and both counts are valid out-pointers.
    let status = unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            Some(&mut subkeys),
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        )
    };
    status == ERROR_SUCCESS && subkeys == 0 && values == 0
}
pub enum Value<'a> {
    Text(&'a str),
    Number(u32),
}
pub fn write_key(root: HKEY, path: &str, values: &[(&str, Value)]) -> Result<()> {
    write_key_as(root, path, values, REG_OPTION_NON_VOLATILE)
}
/// [`write_key`] for a key that Windows keeps only until it restarts. Hibernating, as shutting down
/// with fast startup does, is no restart.
pub fn write_key_until_restart(root: HKEY, path: &str, values: &[(&str, Value)]) -> Result<()> {
    write_key_as(root, path, values, REG_OPTION_VOLATILE)
}
fn write_key_as(
    root: HKEY,
    path: &str,
    values: &[(&str, Value)],
    kept: REG_OPEN_CREATE_OPTIONS,
) -> Result<()> {
    let path = wide(path);
    let mut key = HKEY::default();
    // SAFETY: `path` is NUL-terminated UTF-16, `key` is a valid out-pointer and each value buffer outlives its write.
    unsafe {
        let status = RegCreateKeyExW(
            root,
            PCWSTR(path.as_ptr()),
            None,
            PCWSTR::null(),
            kept,
            KEY_WRITE | KEY_WOW64_64KEY,
            None,
            &mut key,
            None,
        );
        if status != ERROR_SUCCESS {
            bail!("cannot create registry key ({})", status.0);
        }
        let key = Key(key);
        for (name, value) in values {
            let name = wide(name);
            let status = match value {
                Value::Text(text) => {
                    let data = wide(text);
                    RegSetValueExW(
                        key.0,
                        PCWSTR(name.as_ptr()),
                        None,
                        REG_SZ,
                        Some(std::slice::from_raw_parts(
                            data.as_ptr().cast(),
                            data.len() * 2,
                        )),
                    )
                }
                Value::Number(number) => RegSetValueExW(
                    key.0,
                    PCWSTR(name.as_ptr()),
                    None,
                    REG_DWORD,
                    Some(&number.to_le_bytes()),
                ),
            };
            if status != ERROR_SUCCESS {
                bail!("cannot write registry value ({})", status.0);
            }
        }
    }
    Ok(())
}
