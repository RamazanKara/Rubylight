//! The version a program names in its version information (rust/assets/version_info.rs).
use std::path::Path;
use windows::{
    Win32::{
        Foundation::FreeLibrary,
        System::LibraryLoader::{
            FindResourceW, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
            LoadLibraryExW, LoadResource, LockResource, SizeofResource,
        },
    },
    core::{HSTRING, PCWSTR},
};

/// The whole version of `program`, a pre-release's too, or None when it names none. Read as a
/// resource: importing version.dll would let one planted beside setup in Downloads run elevated.
pub fn file_version(program: &Path) -> Option<String> {
    const VERSION_INFORMATION: PCWSTR = PCWSTR(std::ptr::without_provenance(16));
    const FIRST: PCWSTR = PCWSTR(std::ptr::without_provenance(1));
    let name = HSTRING::from(program.as_os_str());
    // SAFETY: `name` is NUL-terminated and loaded as data, so no code of it runs; the resource's
    // bytes are read within the size Windows names, before the module is freed.
    unsafe {
        let flags = LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE;
        let module = LoadLibraryExW(&name, None, flags).ok()?;
        let version = (|| {
            let found = FindResourceW(Some(module), FIRST, VERSION_INFORMATION);
            let size = SizeofResource(Some(module), found) as usize;
            let data = LockResource(LoadResource(Some(module), found).ok()?);
            (!data.is_null())
                .then(|| std::slice::from_raw_parts(data.cast::<u16>(), size / 2))
                .and_then(version_in)
        })();
        let _ = FreeLibrary(module);
        version
    }
}
/// The value after `FileVersion`, which follows its name on the next 32-bit boundary.
fn version_in(information: &[u16]) -> Option<String> {
    let name: Vec<u16> = "FileVersion\0".encode_utf16().collect();
    let at = information
        .windows(name.len())
        .position(|words| words == name)?;
    let value: Vec<u16> = information[at + name.len()..]
        .iter()
        .copied()
        .skip_while(|word| *word == 0)
        .take_while(|word| *word != 0)
        .collect();
    let version = String::from_utf16_lossy(&value).trim().to_owned();
    version
        .starts_with(|first: char| first.is_ascii_digit())
        .then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_names_its_own_version_whoever_asks() {
        // Setup's own resource, made as the host's is.
        let this = std::env::current_exe().unwrap();
        assert_eq!(
            file_version(&this).as_deref(),
            Some(env!("CARGO_PKG_VERSION"))
        );
        let folder = tempfile::tempdir().unwrap();
        let text = folder.path().join("butterpollo.exe");
        assert_eq!(file_version(&text), None);
        std::fs::write(&text, "not a program").unwrap();
        assert_eq!(file_version(&text), None);
    }
    #[test]
    fn the_version_is_read_whole_and_nothing_else_for_it() {
        let words = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        for (information, version) in [
            (
                "FileVersion\0\x008.1.3\0\0ProductName\0Rubylight\0",
                Some("8.1.3"),
            ),
            ("x\0FileVersion\x002.4.0-rc.1\0", Some("2.4.0-rc.1")),
            ("FileVersion\0\0", None),
            ("FileVersion\0\0ProductName\0Rubylight\0", None),
            ("ProductVersion\x008.1.3\0", None),
        ] {
            assert_eq!(
                version_in(&words(information)).as_deref(),
                version,
                "{information:?}"
            );
        }
    }
}
