//! The support bundle (`/api/logs/export_crash`): the host's logs and diagnostics with what
//! identifies the person redacted ([`butterpollo_session::log_redact`]), and the newest crash dump
//! only when the console asks for it (`include_dump`): a memory dump holds whatever the host had in
//! memory, which no redaction can reach.

use super::{Dump, iso, log_path, newest_dump};
use crate::state::{Host, Shared};
use anyhow::{Context, Result};
use butterpollo_session::log_redact::Redactor;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

/// The most of each log the bundle keeps: its end.
const LOG_TAIL: u64 = 8 * 1024 * 1024;
/// A larger dump is left out.
const MAX_DUMP: u64 = 512 * 1024 * 1024;
/// Excluded games can be absent from both the library and stream history. Folder
/// lists and emulator arguments can also name games, people and network shares.
const SECRET_SETTINGS: &[&str] = &[
    "adapter_pnp_id",
    "password",
    "token",
    "key",
    "secret",
    "command",
    "cmd",
    "webhook",
    "_exclude_games",
    "library_local_folders",
    "library_local_exclude",
    "library_rom_profiles",
    "shared_folders",
    "voice_chat_apps",
    "internet_play_stun_servers",
];

/// The bundle's parts and their estimated size; the dump counts only when it is included.
pub fn manifest(h: &Shared, include_dump: bool) -> Value {
    let dump = if include_dump {
        newest_dump(h).map_or(0, |d| d.size)
    } else {
        0
    };
    json!({"status":true,"include_dump":include_dump,"parts":[{"index":1,"filename":"butterpollo-support.zip","estimated_size_bytes":dump+LOG_TAIL}]})
}

/// Writes the bundle to the host's `support` folder and returns its path.
pub fn bundle(h: &Shared, include_dump: bool) -> Result<PathBuf> {
    bundle_with_dump(h, || include_dump.then(|| newest_dump(h)).flatten())
}

/// Every name of a user, the PC, a web address of the user's, a device or an app the logs may hold.
fn redactor(h: &Host) -> Redactor {
    let mut redactor = people_redactor(h);
    for client in &h.paired.read().unwrap().clients {
        redactor.device(&client.name);
    }
    for app in h.apps.read().unwrap().iter() {
        redactor.app(&app.name);
    }
    // The logs reach further back than the lists: a device or a game removed since.
    for stream in h.session_history.entries() {
        redactor.device(&stream.device_name);
        redactor.app(&stream.app);
    }
    redactor
}

/// A redactor that knows this PC's users, its names and the user's web addresses, and no
/// device or app yet.
pub fn people_redactor(h: &Host) -> Redactor {
    let mut redactor = Redactor::new();
    // A Mac home can live outside /Users, including on a named volume.
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::home_dir().filter(|path| path.parent().is_some()) {
        redactor.named(&home.to_string_lossy(), "[home]");
    }
    if let Some(name) = std::env::var_os("USERNAME") {
        redactor.user(&name.to_string_lossy());
    }
    if let Some(profile) = std::env::var_os("USERPROFILE")
        && let Some(name) = Path::new(&profile).file_name()
    {
        redactor.user(&name.to_string_lossy());
    }
    // The profile folders name every user of this PC, the signed-in one among them.
    let mut users = std::env::var_os("SystemDrive").unwrap_or_else(|| "C:".into());
    users.push("\\Users");
    let users = PathBuf::from(users);
    for entry in std::fs::read_dir(users).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            redactor.user(&entry.file_name().to_string_lossy());
        }
    }
    // Setup's log names accounts as `DOMAIN\name`, which a profile folder doesn't always match.
    for (domain, name) in butterpollo_win_io::process::profile_accounts() {
        redactor.user(&name);
        if !domain.eq_ignore_ascii_case("AzureAD") {
            redactor.pc(&domain);
        }
    }
    if let Some(name) = butterpollo_win_io::net::host_name() {
        redactor.pc(&name);
    }
    let config = h.config.read().unwrap().clone();
    redactor.pc(&crate::network::host_name(&config));
    // The console's own address behind a proxy, and the receivers the webhook lines name, also
    // those of a list the host refuses: that line names one too.
    let hooks: Vec<Value> = serde_json::from_str(config.get("webhooks", "[]")).unwrap_or_default();
    let receivers = hooks.iter().filter_map(|hook| hook["url"].as_str());
    let addresses = config.list("csrf_allowed_origins");
    for address in addresses.iter().map(String::as_str).chain(receivers) {
        if let Ok(address) = url::Url::parse(address)
            && let Some(url::Host::Domain(name)) = address.host()
            && name != "localhost"
        {
            redactor.host(name);
        }
    }
    redactor
}

/// Positions the reader at the requested byte and reports whether it cuts a line.
pub fn seek_log_start(file: &mut (impl Read + Seek), start: u64) -> std::io::Result<bool> {
    file.seek(SeekFrom::Start(start.saturating_sub(1)))?;
    if start == 0 {
        return Ok(false);
    }
    let mut previous = [0];
    file.read_exact(&mut previous)?;
    Ok(previous[0] != b'\n')
}

/// The last `max` bytes of the log at `path`, from a whole line on; empty when it
/// cannot be read.
pub fn log_end(path: &Path, max: u64) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        let start = file.metadata()?.len().saturating_sub(max);
        let cut = seek_log_start(&mut file, start)?;
        let mut reader = BufReader::new(file.take(max));
        let mut bytes = Vec::new();
        if cut {
            reader.read_until(b'\n', &mut bytes)?;
            bytes.clear();
        }
        reader.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    String::from_utf8_lossy(&read().unwrap_or_default()).into_owned()
}

/// Copies the end of the log at `source`, line by line through `redactor`, into `writer`. A line
/// the cut fell into is left out.
fn copy_redacted(source: &Path, writer: &mut impl Write, redactor: &Redactor) -> Result<bool> {
    let Ok(mut file) = std::fs::File::open(source) else {
        return Ok(false);
    };
    let length = file.metadata()?.len();
    let start = length.saturating_sub(LOG_TAIL);
    let cut = seek_log_start(&mut file, start)?;
    let mut reader = BufReader::new(file.take(LOG_TAIL));
    let mut line = Vec::new();
    if cut {
        reader.read_until(b'\n', &mut line)?;
    }
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(true);
        }
        let text = String::from_utf8_lossy(&line);
        // A log can outlive an upgrade. Older route messages named programs
        // that are neither library entries nor part of the stream history.
        if text.contains("voice_chat_apps")
            || (text.contains("audio_app_route") && text.contains("exe="))
        {
            writer.write_all(b"[redacted app audio settings]\n")?;
        } else {
            writer.write_all(redactor.line(&text).as_bytes())?;
        }
    }
}

/// Removes a partial support bundle if creation fails before the caller takes ownership.
struct RemoveOnDrop(Option<PathBuf>);

impl RemoveOnDrop {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Removes leftover `.zip` archives under `<profile>/support/` left behind by a crash or failed
/// download. Any bundle currently open for streaming is skipped cleanly on Windows.
pub fn sweep(directory: &Path) {
    let support = directory.join("support");
    let Ok(entries) = std::fs::read_dir(&support) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Creates `<profile>/support` and restricts it to Administrators and SYSTEM when running
/// as the Windows service so unredacted crash dumps are never readable by unprivileged users.
fn ensure_support_dir(directory: &Path) -> Result<PathBuf> {
    let folder = directory.join("support");
    if butterpollo_win_io::process::is_system() {
        match std::fs::symlink_metadata(&folder) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                butterpollo_win_io::process::create_folder_administrators_only(&folder)?;
            }
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        butterpollo_win_io::process::restrict_to_administrators(&folder)
            .with_context(|| format!("securing {}", folder.display()))?;
    } else {
        std::fs::create_dir_all(&folder)?;
    }
    Ok(folder)
}

/// Where the newest crash of the last week happened, from its dump: when, the exception's code, the
/// module, both versions and the offset, and whether it was a helper of the host, which itself
/// went on (null: not known). Null without one.
fn last_crash(h: &Shared, redactor: &Redactor) -> Value {
    let Some(dump) = newest_dump(h) else {
        return Value::Null;
    };
    let mut place = butterpollo_win_io::crash::crash_place(&dump.path);
    let helper = butterpollo_win_io::crash::crash_of_helper(&dump.path, place.as_ref());
    if let Some(module) = place.as_mut().and_then(|place| place.module.as_mut()) {
        *module = redactor.line(module);
    }
    json!({"at": iso(dump.modified), "helper": helper, "place": place})
}

/// The inventory the console saw, without another driver query. Row numbers
/// show whether Windows returned the same device or adapter more than once,
/// without publishing device instance paths or system identifiers.
fn graphics_cards(h: &Host, redactor: &Redactor) -> Option<Vec<Value>> {
    let cards = h.metadata.lock().ok()?.as_ref()?.1["gpus"]
        .as_array()?
        .clone();
    let mut devices = std::collections::BTreeMap::new();
    let mut adapters = std::collections::BTreeMap::new();
    let mut rows = Vec::new();
    for (index, card) in cards.iter().enumerate() {
        let id = card["pnp_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_ascii_uppercase);
        let bus = id.as_deref().map(|id| match id.split_once('\\') {
            Some((bus @ ("PCI" | "ROOT" | "SWD" | "USB"), _)) => bus,
            _ => "other",
        });
        let device = id
            .as_ref()
            .map(|id| *devices.entry(id.clone()).or_insert(index + 1));
        let adapter = card["luid"].as_array().and_then(|luid| {
            let [low, high] = luid.as_slice() else {
                return None;
            };
            let key = (low.as_u64()?, high.as_i64()?);
            Some(*adapters.entry(key).or_insert(index + 1))
        });
        rows.push(json!({
            "name": redactor.line(card["name"].as_str().unwrap_or_default()),
            "vendor": card["vendor"].as_u64(),
            "dedicated_memory": card["dedicated_memory"].as_u64(),
            "bus": bus,
            "device": device,
            "adapter": adapter,
        }));
    }
    Some(rows)
}

pub(super) fn bundle_with_dump(h: &Shared, dump: impl FnOnce() -> Option<Dump>) -> Result<PathBuf> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    let directory = ensure_support_dir(&h.directory)?;
    let path = directory.join(format!("{}.zip", uuid::Uuid::new_v4()));
    // Declared before `writer` so Rust drops `writer` (closing the handle) before removing `path`.
    let mut cleanup = RemoveOnDrop::new(path.clone());
    let mut writer = ZipWriter::new(std::fs::File::create(&path)?);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let redactor = redactor(h);
    let host_log = log_path(h);
    for (name, source) in [
        ("logs/butterpollo.log", host_log.clone()),
        (
            "logs/butterpollo.log.1",
            butterpollo_session::logfile::RotatingFile::rotated(&host_log, 1),
        ),
        ("logs/service.log", h.directory.join("logs/service.log")),
        // Setup leaves these here itself (`rust/setup/src/log.rs`): the host, which may run as
        // SYSTEM, never looks for logs in a %TEMP% that others can write to.
        ("logs/setup.log", h.directory.join("logs/setup.log")),
        ("logs/setup.log.1", h.directory.join("logs/setup.log.1")),
        (
            "logs/driver-repair.log",
            h.directory.join("logs/driver-repair.log"),
        ),
        ("crashes/panic.txt", h.directory.join("crashes/panic.txt")),
    ] {
        if source.is_file() {
            writer.start_file(name, options)?;
            copy_redacted(&source, &mut writer, &redactor)?;
        }
    }
    let dump = dump();
    writer.start_file("diagnostics.json", options)?;
    let graphics_cards = graphics_cards(h, &redactor);
    let config = h.config.read().unwrap();
    let values: serde_json::Map<_, _> = config
        .values
        .iter()
        .map(|(k, v)| {
            let lower = k.to_ascii_lowercase();
            let value = if SECRET_SETTINGS.iter().any(|s| lower.contains(s)) {
                "[redacted]".to_owned()
            } else {
                redactor.line(v)
            };
            (k.clone(), json!(value))
        })
        .collect();
    let diagnostics = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "platform": std::env::consts::OS,
        "redacted": "IP and MAC addresses, user names and folders, the PC's and devices' names, game titles, the host names of your own web addresses and secrets are replaced by marks such as [lan-ip], [ip], [mac], [user], [pc], [host], [device-1], [app-1] and [redacted].",
        "crash_dump_included": dump.is_some(),
        // The log's line about it can have been rotated away.
        "last_crash": last_crash(h, &redactor),
        "graphics_cards": graphics_cards,
        "config": values,
        "codecs": h.codecs.load(std::sync::atomic::Ordering::Acquire),
    });
    writer.write_all(&serde_json::to_vec_pretty(&diagnostics)?)?;
    drop(config);
    if let Some(dump) = dump {
        let name = dump
            .path
            .file_name()
            .context("dump filename missing")?
            .to_string_lossy()
            .into_owned();
        writer.start_file(format!("crashes/{name}"), options)?;
        std::io::copy(
            &mut std::fs::File::open(dump.path)?.take(MAX_DUMP),
            &mut writer,
        )?;
    }
    writer.finish()?.sync_all()?;
    cleanup.disarm();
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;

    fn entries(path: &Path) -> Vec<(String, String)> {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        (0..archive.len())
            .map(|index| {
                let mut file = archive.by_index(index).unwrap();
                let mut text = String::new();
                let _ = file.read_to_string(&mut text);
                (file.name().unwrap().into_owned(), text)
            })
            .collect()
    }

    fn fixture() -> (Fixture, PathBuf) {
        let f = Fixture::new();
        f.client(u32::MAX);
        let mut app = butterpollo_session::state::App::desktop();
        app.name = "Secret Game Title".into();
        f.host.apps.write().unwrap().push(app);
        let logs = f.host.directory.join("logs");
        std::fs::create_dir(&logs).unwrap();
        std::fs::write(
            logs.join("butterpollo.log"),
            "2026-11-26T10:00:00.000000Z  INFO butterpollo::nvhttp: launch client=\"Parity device\" peer=192.168.1.20:50123 app=\"Secret Game Title\" mac=AA:BB:CC:DD:EE:FF wan=203.0.113.9 path=C:\\Users\\someone\\Games pin=4821 codec=hevc driver=32.0.12033.1030 elapsed_ms=12 code=\"video_encoder\"\n",
        )
        .unwrap();
        std::fs::write(logs.join("service.log"), "service log fixture\n").unwrap();
        *f.host.config.write().unwrap() = butterpollo_config::config::Config::parse("sunshine_name=Living Room PC\nexternal_ip=203.0.113.7\npassword=secret-password\nserver_cmd=[{\"cmd\":\"secret-command\"}]\napi_token=secret-token").unwrap();
        let dump = f.host.directory.join("crashes");
        std::fs::create_dir_all(&dump).unwrap();
        let dump = dump.join("butterpollo.exe.1234.dmp");
        std::fs::write(&dump, b"MDMP heap with secrets").unwrap();
        (f, dump)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn support_logs_replace_the_entire_mac_home_prefix() {
        let (f, _) = fixture();
        let home = std::env::home_dir().unwrap();
        let path = home.join("Applications/USBIP Client.app");
        std::fs::write(log_path(&f.host), format!("found {}", path.display())).unwrap();
        let archive = bundle(&f.host, false).unwrap();
        let contents = entries(&archive);
        let text = &contents
            .iter()
            .find(|(name, _)| name == "logs/butterpollo.log")
            .unwrap()
            .1;
        assert!(
            text.contains("[home]/Applications/USBIP Client.app"),
            "{text}"
        );
        assert!(!text.contains(home.to_str().unwrap()));
    }

    fn the_dump(path: &Path) -> Dump {
        Dump {
            path: path.to_owned(),
            size: 22,
            modified: std::time::SystemTime::now(),
        }
    }

    #[test]
    fn the_default_bundle_has_redacted_logs_and_no_memory_dump() {
        let (f, dump) = fixture();
        // A dump exists, but only an explicit request includes it.
        let path = bundle(&f.host, false).unwrap();
        let entries = entries(&path);
        let names: Vec<_> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "logs/butterpollo.log",
                "logs/service.log",
                "diagnostics.json"
            ]
        );
        assert!(!names.iter().any(|n| n.ends_with(".dmp")));
        let everything: String = entries.iter().map(|(_, text)| text.as_str()).collect();
        for leaked in [
            "Parity device",
            "192.168.1.20",
            "Secret Game Title",
            "AA:BB:CC:DD:EE:FF",
            "203.0.113.9",
            "203.0.113.7",
            "someone",
            "4821",
            "Living Room PC",
            "secret-password",
            "secret-command",
            "secret-token",
            "MDMP",
        ] {
            assert!(!everything.contains(leaked), "{leaked} leaked");
        }
        let log = &entries[0].1;
        for kept in [
            "INFO butterpollo::nvhttp: launch",
            "client=\"[device-1]\"",
            "peer=[lan-ip]:50123",
            "app=\"[app-1]\"",
            "codec=hevc driver=32.0.12033.1030 elapsed_ms=12 code=\"video_encoder\"",
        ] {
            assert!(log.contains(kept), "{kept} not in {log}");
        }
        let diagnostics: Value = serde_json::from_str(&entries[2].1).unwrap();
        assert_eq!(diagnostics["crash_dump_included"], false);
        assert_eq!(diagnostics["config"]["sunshine_name"], "[pc]");
        assert_eq!(diagnostics["config"]["server_cmd"], "[redacted]");
        assert_eq!(manifest(&f.host, false)["include_dump"], false);
        let _ = dump;
    }

    #[test]
    fn the_console_cards_keep_duplicate_evidence_without_device_paths() {
        let (f, _) = fixture();
        let card = |id: &str, luid: u32| {
            json!({
                "name": "Radeon", "pnp_id": id, "luid": [luid, 0],
                "vendor": 4098, "dedicated_memory": 4096,
            })
        };
        let a = r"PCI\PrivateDevice";
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("adapter_pnp_id".into(), a.into());
        *f.host.metadata.lock().unwrap() = Some((
            std::time::Instant::now(),
            json!({
                "gpus": [card(a, 12345), card(&a.to_lowercase(), 12345), card(r"ROOT\PrivateDevice", 12346)],
                "audio_sinks": ["PrivateDevice"]
            }),
        ));
        let files = entries(&bundle(&f.host, false).unwrap());
        let text = &files.last().unwrap().1;
        assert!(!text.to_lowercase().contains("privatedevice"));
        let diagnostics: Value = serde_json::from_str(text).unwrap();
        let cards = &diagnostics["graphics_cards"];
        assert!(!cards.to_string().contains("12345"));
        assert_eq!(cards[0], cards[1]);
        assert_eq!(cards[0]["device"], 1);
        assert_eq!(cards[2]["device"], 3);
        assert_eq!(cards[2]["adapter"], 3);
        assert_eq!(cards[2]["bus"], "ROOT");
    }

    #[test]
    fn private_lists_are_hidden_even_for_games_never_played() {
        let (f, _) = fixture();
        *f.host.config.write().unwrap() = butterpollo_config::config::Config::parse(
            r#"steam_exclude_games=[{"name":"Private Adventure"}]
epic_exclude_games=[{"name":"Private Quest"}]
library_local_folders=["/games/Private Collection"]
library_local_exclude=["Private Game"]
library_rom_profiles=[{"args":"--profile PrivatePlayer {rom}"}]
shared_folders=[{"name":"Private Documents","path":"/mnt/private"}]
internet_play_stun_servers=private.example:3478
library_recent_games=12"#,
        )
        .unwrap();
        let files = entries(&bundle(&f.host, false).unwrap());
        let diagnostics: Value = serde_json::from_str(&files.last().unwrap().1).unwrap();
        assert_eq!(diagnostics["config"]["library_recent_games"], "12");
        assert_eq!(diagnostics["config"]["steam_exclude_games"], "[redacted]");
        assert!(!diagnostics.to_string().to_lowercase().contains("private"));
    }

    #[test]
    fn the_users_own_web_addresses_leave_the_bundle() {
        let (f, _) = fixture();
        std::fs::write(
            f.host.directory.join("logs/butterpollo.log"),
            "2026-11-26T10:00:00Z  WARN butterpollo_stream::webhooks: webhook delivery failed hook=https://Home.alice.example:8123 event=\"app.started\"\n",
        )
        .unwrap();
        *f.host.config.write().unwrap() = butterpollo_config::config::Config::parse(
            "csrf_allowed_origins=[\"https://console.alice.example\",\"https://localhost:8443\"]\nwebhooks=[{\"url\":\"https://home.alice.example:8123/api/hook\",\"events\":[\"app.started\"]}]",
        )
        .unwrap();
        let entries = entries(&bundle(&f.host, false).unwrap());
        let everything: String = entries.iter().map(|(_, text)| text.as_str()).collect();
        assert!(!everything.to_lowercase().contains("alice"), "{everything}");
        assert!(entries[0].1.contains("hook=https://[host]:8123 event="));
        let diagnostics: Value = serde_json::from_str(&entries.last().unwrap().1).unwrap();
        assert_eq!(
            diagnostics["config"]["csrf_allowed_origins"],
            "[\"https://[host]\",\"https://localhost:8443\"]"
        );
    }

    #[test]
    fn the_receivers_of_a_refused_webhook_list_leave_the_bundle_too() {
        let (f, _) = fixture();
        std::fs::write(
            f.host.directory.join("logs/butterpollo.log"),
            "2026-11-26T10:00:00Z  WARN butterpollo_stream::webhooks: webhook https://home.alice.example names an unknown event \"app.opened\"\n",
        )
        .unwrap();
        let config =
            "webhooks=[{\"url\":\"https://home.alice.example/hook\",\"events\":[\"app.opened\"]}]";
        *f.host.config.write().unwrap() =
            butterpollo_config::config::Config::parse(config).unwrap();
        let entries = entries(&bundle(&f.host, false).unwrap());
        let everything: String = entries.iter().map(|(_, text)| text.as_str()).collect();
        assert!(!everything.to_lowercase().contains("alice"), "{everything}");
        assert!(
            entries[0]
                .1
                .contains("webhook https://[host] names an unknown event")
        );
    }

    #[test]
    fn a_device_and_a_game_removed_since_leave_the_bundle() {
        let (f, _) = fixture();
        std::fs::write(
            f.host.directory.join("logs/butterpollo.log"),
            "2026-11-26T10:00:00Z  INFO butterpollo::nvhttp: launch client=Old Tablet app=Removed Game codec=hevc\n",
        )
        .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        f.host
            .session_history
            .push(butterpollo_session::session_history::Entry {
                id: "ended".into(),
                device_name: "Old Tablet".into(),
                app: "Removed Game".into(),
                ended_unix_ms: now,
                ..Default::default()
            });
        let log = &entries(&bundle(&f.host, false).unwrap())[0].1;
        assert!(
            log.contains("client=[device-2] app=[app-2] codec=hevc"),
            "{log}"
        );
    }

    #[test]
    fn setups_logs_come_redacted() {
        let (f, _) = fixture();
        let logs = f.host.directory.join("logs");
        std::fs::write(
            logs.join("setup.log"),
            "[   1.250] error: Update failed; the previous version was restored. C:\\\\Users\\\\someone\\\\Rubylight 192.168.1.20 \"nucleus-user\\S-1-5-21-1111111111-2222222222-3333333333-1001\"\n",
        )
        .unwrap();
        std::fs::write(logs.join("setup.log.1"), "[   0.000] exit code 3010\n").unwrap();
        std::fs::write(logs.join("driver-repair.log"), "[   0.000] pnputil 5\n").unwrap();
        let entries = entries(&bundle(&f.host, false).unwrap());
        let text = |name: &str| &entries.iter().find(|(n, _)| n == name).unwrap().1;
        assert!(text("logs/setup.log").contains("the previous version was restored"));
        for leaked in ["someone", "192.168.1.20", "1111111111"] {
            assert!(!text("logs/setup.log").contains(leaked), "{leaked} leaked");
        }
        assert!(text("logs/setup.log.1").contains("exit code 3010"));
        assert!(text("logs/driver-repair.log").contains("pnputil 5"));
    }

    #[test]
    fn the_memory_dump_comes_only_when_asked_for() {
        let (f, dump) = fixture();
        let path = bundle_with_dump(&f.host, || Some(the_dump(&dump))).unwrap();
        let entries = entries(&path);
        assert!(
            entries
                .iter()
                .any(|(name, text)| name == "crashes/butterpollo.exe.1234.dmp"
                    && text.starts_with("MDMP"))
        );
        let diagnostics = &entries
            .iter()
            .find(|(n, _)| n == "diagnostics.json")
            .unwrap()
            .1;
        let diagnostics: Value = serde_json::from_str(diagnostics).unwrap();
        assert_eq!(diagnostics["crash_dump_included"], true);
    }

    #[test]
    fn the_last_crash_is_named_without_its_dump() {
        let (f, dump) = fixture();
        let last = || last_crash(&f.host, &Redactor::new());
        // This one can't be read: still when it was.
        let named = last();
        assert!(named["at"].is_string(), "{named}");
        assert_eq!(named["place"], Value::Null);
        // Windows wrote this one, and its name doesn't say.
        assert_eq!(named["helper"], Value::Null);
        std::fs::remove_file(&dump).unwrap();
        for (name, helper) in [
            ("butterpollo.1234.5.dmp", false),
            ("butterpollo.helper.1234.5.dmp", true),
        ] {
            let dump = dump.with_file_name(name);
            std::fs::write(&dump, "MDMP").unwrap();
            assert_eq!(last()["helper"], helper);
            std::fs::remove_file(&dump).unwrap();
        }
        assert_eq!(last(), Value::Null);
    }

    #[test]
    fn a_window_beginning_at_a_new_line_keeps_that_line() {
        let f = Fixture::new();
        let path = f.host.directory.join("window.log");
        std::fs::write(&path, "old\nfirst\nlast\n").unwrap();
        assert_eq!(log_end(&path, 11), "first\nlast\n");
        assert_eq!(log_end(&path, 10), "last\n");
    }

    #[test]
    fn a_log_longer_than_the_tail_starts_at_a_whole_line() {
        let (f, _) = fixture();
        let line = "2026-11-26T10:00:00Z  INFO butterpollo: tick peer=10.0.0.5\n";
        let repeat = (LOG_TAIL as usize / line.len()) + 10;
        std::fs::write(
            f.host.directory.join("logs/butterpollo.log"),
            format!("cut{}", line.repeat(repeat)),
        )
        .unwrap();
        let path = bundle(&f.host, false).unwrap();
        let log = &entries(&path)[0].1;
        assert!(
            log.starts_with("2026-11-26T10:00:00Z  INFO"),
            "{}",
            &log[..80]
        );
        assert!(!log.contains("10.0.0.5"));
    }

    #[test]
    fn voice_chat_selections_never_leave_in_a_support_bundle() {
        let (f, _) = fixture();
        std::fs::write(
            f.host.directory.join("logs/butterpollo.log"),
            r#"INFO butterpollo_win_io::audio_app_route: game audio device restored exe="d:\work\old phone\private-call.exe"
voice_chat_apps=["private-call.exe|opaque-choice"]
"#,
        ).unwrap();
        f.host.config.write().unwrap().values.insert(
            "voice_chat_apps".into(),
            r#"["private-call.exe|opaque-choice"]"#.into(),
        );
        let files = entries(&bundle(&f.host, false).unwrap());
        for (name, body) in files {
            assert!(
                !body.contains("private-call.exe") && !body.contains("opaque-choice"),
                "{name}"
            );
        }
    }

    #[test]
    fn mixed_case_secret_settings_are_redacted() {
        let (f, _) = fixture();
        {
            let mut config = f.host.config.write().unwrap();
            config
                .values
                .insert("API_Token".into(), "mixed-case-token-value".into());
            config
                .values
                .insert("Custom_Password".into(), "mixed-case-password-value".into());
            config
                .values
                .insert("My_SECRET_Field".into(), "mixed-case-secret-value".into());
        }
        let path = bundle(&f.host, false).unwrap();
        let entries = entries(&path);
        let diagnostics_text = &entries
            .iter()
            .find(|(n, _)| n == "diagnostics.json")
            .unwrap()
            .1;
        for leaked in [
            "mixed-case-token-value",
            "mixed-case-password-value",
            "mixed-case-secret-value",
        ] {
            assert!(!diagnostics_text.contains(leaked), "{leaked} leaked");
        }
        let diagnostics: Value = serde_json::from_str(diagnostics_text).unwrap();
        for key in ["API_Token", "Custom_Password", "My_SECRET_Field"] {
            assert_eq!(diagnostics["config"][key], "[redacted]", "{key}");
        }
    }

    #[test]
    fn failed_bundle_creation_removes_partial_zip() {
        let (f, _) = fixture();
        let missing = f.host.directory.join("crashes").join("gone.dmp");
        assert!(bundle_with_dump(&f.host, || Some(the_dump(&missing))).is_err());
        let support = f.host.directory.join("support");
        let zips: Vec<_> = std::fs::read_dir(&support)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("zip"))
            .collect();
        assert!(
            zips.is_empty(),
            "partial support bundle leaked after error: {zips:?}"
        );
    }

    #[test]
    fn sweep_removes_leftover_zips_only() {
        let (f, _) = fixture();
        let support = f.host.directory.join("support");
        std::fs::create_dir_all(&support).unwrap();
        let leftover = support.join("leftover.zip");
        let keep = support.join("readme.txt");
        std::fs::write(&leftover, b"partial").unwrap();
        std::fs::write(&keep, b"keep").unwrap();
        sweep(&f.host.directory);
        assert!(!leftover.exists());
        assert!(keep.exists());
    }

    #[test]
    fn failed_sign_in_log_lines_leave_no_full_address_in_support_bundle() {
        let (f, _) = fixture();
        std::fs::write(
            f.host.directory.join("logs/butterpollo.log"),
            "2026-11-26T10:00:00Z  WARN butterpollo_web::auth: console sign-in failed source=192.168.1.x reason=\"invalid_credentials\" attempts=3 suppressed=2 grouped=false\n2026-11-26T10:00:05Z  WARN butterpollo_web::auth: console sign-in failed source=192.168.1.42 reason=\"invalid_credentials\" attempts=1\n",
        )
        .unwrap();
        let files = entries(&bundle(&f.host, false).unwrap());
        let log = &files
            .iter()
            .find(|(name, _)| name == "logs/butterpollo.log")
            .unwrap()
            .1;
        assert!(log.contains("source=192.168.1.x"), "{log}");
        assert!(log.contains("attempts=3 suppressed=2"), "{log}");
        assert!(!log.contains("192.168.1.42"), "{log}");
    }
}
