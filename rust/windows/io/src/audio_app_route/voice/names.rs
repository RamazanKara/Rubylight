//! Display names for the voice chat picker. File metadata is read only when
//! the console asks for the list, never on a capture or routing thread.
use super::{key, known, program};
use crate::{
    audio_app_route::{active_sessions, policy::file_name},
    process,
};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use windows::{
    Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
    core::HSTRING,
};

#[derive(serde::Serialize)]
pub struct PlaybackApp {
    id: String,
    name: String,
    file: String,
}

/// List only programs currently playing sound, plus running programs the
/// owner already chose or could choose without playing sound.
pub fn playing_apps(selected: &[String]) -> Result<Vec<PlaybackApp>> {
    let owner = process::user_sid().context("no signed-in account")?;
    let playing = active_sessions()?;
    let selected_files = selected
        .iter()
        .map(|id| id.split('|').next().unwrap_or(id))
        .collect::<Vec<_>>();
    let mut apps = BTreeMap::new();
    for proc in process::processes()? {
        let active = playing.iter().any(|(pid, _)| *pid == proc.pid);
        if !active
            && known(&proc.name).is_none()
            && !selected_files
                .iter()
                .any(|f| f.eq_ignore_ascii_case(&proc.name))
        {
            continue;
        }
        let Some((_guard, path)) = program(proc.pid, &owner) else {
            continue;
        };
        let id = key(&path, &owner);
        if !active && known(file_name(&path)).is_none() && !selected.contains(&id) {
            continue;
        }
        apps.entry(id.clone()).or_insert_with(|| PlaybackApp {
            id,
            name: description(&path).unwrap_or_else(|| stem(&proc.name).to_owned()),
            file: proc.name,
        });
    }
    Ok(apps.into_values().collect())
}

fn stem(file: &str) -> &str {
    file.rsplit_once('.')
        .filter(|(_, suffix)| suffix.eq_ignore_ascii_case("exe"))
        .map_or(file, |(stem, _)| stem)
}

/// Read the localized FileDescription from the executable's version resource.
/// A missing or unreadable version block is normal for many programs.
fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: the path is terminated. The buffer has the size Windows asks
    // for and remains alive for all subsequent version queries.
    let data = unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 || size > 1_048_576 {
            return None;
        }
        let mut bytes = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, bytes.as_mut_ptr().cast()).ok()?;
        bytes
    };
    let query = |field: &str, unit: usize| {
        let mut ptr = std::ptr::null_mut();
        let mut len = 0;
        // SAFETY: both output slots are writable. Only use the returned offset
        // into our own buffer and bound each slice by that buffer's length.
        let found = unsafe {
            VerQueryValueW(
                data.as_ptr().cast(),
                &HSTRING::from(field),
                &mut ptr,
                &mut len,
            )
        };
        if !found.as_bool() {
            return None;
        }
        let offset = (ptr as usize).checked_sub(data.as_ptr() as usize)?;
        data.get(offset..)?.get(..(len as usize).checked_mul(unit)?)
    };
    for pair in query(r"\VarFileInfo\Translation", 1)?.as_chunks::<4>().0 {
        let language = u16::from_le_bytes([pair[0], pair[1]]);
        let codepage = u16::from_le_bytes([pair[2], pair[3]]);
        let field = format!(r"\StringFileInfo\{language:04x}{codepage:04x}\FileDescription");
        if let Some(bytes) = query(&field, 2) {
            let units: Vec<_> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .take_while(|c| *c != 0)
                .take(128)
                .collect();
            let text = String::from_utf16_lossy(&units);
            if !text.trim().is_empty() {
                return Some(text.trim().to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn voice_chat_name_falls_back_to_the_program_stem() {
        assert_eq!(stem("Calls.EXE"), "Calls");
        assert_eq!(stem("Call.host.exe"), "Call.host");
        assert_eq!(stem("calls"), "calls");
        assert_eq!(description("nonexistent-voice-app.exe"), None);
    }
}
