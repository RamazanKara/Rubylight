//! Existing CRC32 application identities, artwork versions and cached aliases.
use crate::state::App;
use anyhow::{Context, Result, bail};
use butterpollo_crypto::crypto;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

/// Covers larger than this are neither served nor hashed.
const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
/// How many files each cache below remembers: covers, wide art and icons of a library of about ten
/// thousand games. A full one starts over.
const REMEMBERED: usize = 32_768;
/// How old a file's time must be before what was read from it is remembered: one changed within the
/// clock's granularity may change again with the same size and time.
const SETTLED: Duration = Duration::from_secs(2);

/// A file's size and time: what was read from it holds while neither moved.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: SystemTime,
}
impl FileStamp {
    fn of(meta: &std::fs::Metadata) -> Option<Self> {
        Some(Self {
            len: meta.len(),
            modified: meta.modified().ok()?,
        })
    }
    fn settled(&self) -> bool {
        self.modified.elapsed().is_ok_and(|age| age >= SETTLED)
    }
    /// The stamp of the cover at `path` as the alias state keeps it, with a checksum for the path:
    /// the state is written with every save.
    fn saved(&self, path: &Path) -> Option<String> {
        let since = self.modified.duration_since(SystemTime::UNIX_EPOCH).ok()?;
        let path = crc(&path.to_string_lossy());
        Some(format!("{}|{}|{path}", self.len, since.as_nanos()))
    }
}

type Remembered<T> = LazyLock<Mutex<HashMap<PathBuf, (FileStamp, T)>>>;
fn recall<T: Clone>(cache: &Remembered<T>, path: &Path, stamp: &FileStamp) -> Option<T> {
    let cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
    let (last, value) = cache.get(path)?;
    (last == stamp).then(|| value.clone())
}
fn remember<T>(cache: &Remembered<T>, path: &Path, stamp: FileStamp, value: T) {
    let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if cache.len() >= REMEMBERED && !cache.contains_key(path) {
        cache.clear();
    }
    cache.insert(path.to_owned(), (stamp, value));
}

/// The covers' hashes this process read, by path.
static HASHES: Remembered<String> = LazyLock::new(Default::default);

#[cfg(test)]
thread_local! {
    /// How many files this thread opened for their first bytes, and how many it read whole.
    static OPENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HASHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The SHA-256 of a cover, and its stamp for the alias state once the file is settled. `known` is
/// the hash the state holds with the stamp it was read at, so an unchanged cover is not read again,
/// not even after a restart: a library of 3,000 covers is gigabytes.
fn cover_hash(path: &Path, known: Option<(&str, &str)>) -> Option<(String, Option<String>)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let stamp = FileStamp::of(&meta);
    let saved = stamp
        .filter(FileStamp::settled)
        .and_then(|stamp| stamp.saved(path));
    if let (Some(saved), Some((last, hash))) = (&saved, known)
        && last == saved
    {
        return Some((hash.to_owned(), Some(last.to_owned())));
    }
    if let Some(hash) = stamp.and_then(|stamp| recall(&HASHES, path, &stamp)) {
        return Some((hash, saved));
    }
    #[cfg(test)]
    HASHED.set(HASHED.get() + 1);
    let digest = hex::encode(crypto::hash(&std::fs::read(path).ok()?));
    if let Some(stamp) = stamp {
        remember(&HASHES, path, stamp, digest.clone());
    }
    Some((digest, saved))
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct AliasState {
    #[serde(default)]
    current_id: String,
    #[serde(default)]
    cover_fingerprint: String,
    /// The cover file `cover_fingerprint` was read from ([`FileStamp::saved`]), empty when unknown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    cover_file: String,
    #[serde(default, deserialize_with = "aliases")]
    aliases: BTreeSet<String>,
}
fn aliases<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeSet<String>, D::Error> {
    match Value::deserialize(d)? {
        Value::String(s) if s.is_empty() => Ok(BTreeSet::new()),
        Value::Array(a) => a
            .into_iter()
            .map(|v| {
                v.as_str()
                    .map(|s| s.trim().to_owned())
                    .ok_or_else(|| serde::de::Error::custom("invalid app alias"))
            })
            .collect(),
        _ => Err(serde::de::Error::custom("invalid app aliases")),
    }
}
fn crc(s: &str) -> String {
    (crc32fast::hash(s.as_bytes()) as i32)
        .unsigned_abs()
        .to_string()
}
/// Artwork accepted by Moonlight, bounded before it is read for hashing. A network or device path
/// is never opened ([`crate::network_path`]); [`network_covers`] names the apps that have one. Every
/// library request and save asks this of every cover, so a settled file is opened once.
fn image(path: &Path) -> Option<&'static str> {
    use std::io::Read;
    static KINDS: Remembered<Option<&'static str>> = LazyLock::new(Default::default);
    if crate::network_path::refused(&path.to_string_lossy()).is_some() {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let stamp = FileStamp::of(&meta).filter(FileStamp::settled);
    if let Some(kind) = stamp.and_then(|stamp| recall(&KINDS, path, &stamp)) {
        return kind;
    }
    #[cfg(test)]
    OPENED.set(OPENED.get() + 1);
    // Not remembered: a file another program holds may be readable the next time.
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0; 8];
    file.read_exact(&mut header).ok()?;
    let kind = if &header == b"\x89PNG\r\n\x1a\n" {
        Some("png")
    } else if header.starts_with(b"\xff\xd8\xff") {
        Some("jpeg")
    } else {
        None
    };
    if let Some(stamp) = stamp {
        remember(&KINDS, path, stamp, kind);
    }
    kind
}
/// The icon a Playnite sync saved for `app` (`playnite-icon-path`), served
/// as `/api/apps/{uuid}/icon`. Only a PNG.
pub fn icon(app: &App) -> Option<PathBuf> {
    let path = app
        .extra
        .get("playnite-icon-path")
        .and_then(Value::as_str)?
        .trim();
    (!path.is_empty() && image(Path::new(path)) == Some("png")).then(|| PathBuf::from(path))
}
/// The apps whose cover (`image-path`) or synced icon (`playnite-icon-path`) is a network or device
/// path, which [`artwork`] and [`icon`] no longer open: they get the default cover instead, and the
/// host says so ([`crate::network_path`]).
pub fn network_covers(apps: &[App]) -> Vec<String> {
    apps.iter()
        .filter(|app| {
            ["image-path", "playnite-icon-path"].iter().any(|field| {
                app.extra
                    .get(*field)
                    .and_then(Value::as_str)
                    .is_some_and(|path| crate::network_path::refused(path).is_some())
            })
        })
        .map(|app| app.name.clone())
        .collect()
}
/// Wide hero/banner artwork for `app` (`hero-path`, `steam-hero-path`, or `steam-header-path`).
/// Returns `None` when the app has no valid local wide artwork (rejecting network/device paths).
pub fn hero_artwork(app: &App, assets: &Path) -> Option<PathBuf> {
    for key in ["hero-path", "steam-hero-path", "steam-header-path"] {
        let raw = app
            .extra
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if raw.is_empty() {
            continue;
        }
        let lower = raw.to_ascii_lowercase();
        if ![".png", ".jpg", ".jpeg"]
            .iter()
            .any(|ext| lower.ends_with(ext))
        {
            continue;
        }
        let candidate = assets.join(raw);
        if self::image(&candidate).is_some() {
            return Some(candidate);
        }
        let direct = Path::new(raw);
        if self::image(direct).is_some() {
            return Some(direct.to_path_buf());
        }
    }
    None
}

pub fn artwork(app: &App, assets: &Path) -> PathBuf {
    let image = app
        .extra
        .get("image-path")
        .and_then(Value::as_str)
        .unwrap_or("");
    let fallback = assets.join("box.png");
    if ![".png", ".jpg", ".jpeg"]
        .iter()
        .any(|extension| image.to_ascii_lowercase().ends_with(extension))
    {
        return fallback;
    }
    let valid = |path: &Path| self::image(path).is_some();
    let candidate = assets.join(image);
    if valid(&candidate) {
        candidate
    } else if image == "./assets/steam.png" {
        assets.join("steam.png")
    } else if valid(Path::new(image)) {
        PathBuf::from(image)
    } else {
        fallback
    }
}
/// The pictures Rubylight brings: `box.png` for an app without a cover and the ones its own
/// entries, Desktop and Steam Big Picture, start with.
const BUILT_IN: [&str; 4] = ["box.png", "desktop.png", "desktop-alt.png", "steam.png"];

/// The cover somebody chose or a launcher brought, for Nightjar's library. `None` for an app that
/// has only a picture Rubylight brings: Nightjar draws such an app itself, while other clients
/// still get [`artwork`].
pub fn own_artwork(app: &App, assets: &Path) -> Option<PathBuf> {
    let path = artwork(app, assets);
    let brought = BUILT_IN.iter().any(|name| {
        let ours = assets.join(name);
        // An older profile may hold a copy among its covers.
        path == ours
            || path.file_name() == ours.file_name()
                && std::fs::read(&path)
                    .is_ok_and(|copy| std::fs::read(&ours).is_ok_and(|ours| copy == ours))
    });
    (!brought).then_some(path)
}

pub fn assign(apps: &mut [App], document: &mut Value, assets: &Path) -> Result<()> {
    if !document.is_object() {
        bail!("app alias state must be an object");
    }
    if document.get("root").is_none() {
        document["root"] = json!({});
    }
    if !document["root"].is_object() {
        bail!("app alias root must be an object");
    }
    let v = document["root"]
        .get("app_id_aliases")
        .cloned()
        .unwrap_or(json!({}));
    let mut persisted: BTreeMap<String, AliasState> = if v == json!("") {
        BTreeMap::new()
    } else {
        serde_json::from_value(v).context("invalid app ID aliases")?
    };
    let mut occupied = BTreeSet::new();
    let mut active = BTreeSet::new();
    for (index, app) in apps.iter_mut().enumerate() {
        app.aliases.clear();
        let uuid = app.extra.get("uuid").and_then(Value::as_str).unwrap_or("");
        let path = artwork(app, assets);
        let cover = if path == assets.join("box.png") {
            None
        } else {
            let known = persisted.get(uuid).and_then(|state| {
                let hash = state.cover_fingerprint.strip_prefix("sha256:")?;
                Some((state.cover_file.as_str(), hash))
            });
            cover_hash(&path, known)
        };
        let (hash, cover_file) = match cover {
            Some((hash, file)) => (Some(hash), file.unwrap_or_default()),
            None => (None, String::new()),
        };
        let legacy = if uuid.is_empty() {
            format!("{}{}", app.name, hash.clone().unwrap_or_default())
        } else {
            uuid.to_owned()
        };
        let plain = crc(&legacy);
        let indexed = crc(&format!("{legacy}{index}"));
        if uuid.is_empty() {
            app.computed_id = Some(
                if occupied.contains(&plain) {
                    indexed
                } else {
                    plain
                }
                .parse()?,
            );
        } else {
            active.insert(uuid.to_owned());
            let fingerprint = hash
                .map(|h| format!("sha256:{h}"))
                .unwrap_or_else(|| "default".into());
            let state = persisted
                .entry(uuid.to_owned())
                .or_insert_with(|| AliasState {
                    current_id: plain.clone(),
                    cover_fingerprint: fingerprint.clone(),
                    ..AliasState::default()
                });
            state.cover_file = cover_file;
            if state.current_id.is_empty() {
                state.current_id = plain.clone();
            }
            if state.cover_fingerprint.is_empty() {
                state.cover_fingerprint = fingerprint.clone();
            }
            let versioned = crc(&format!("{uuid}\n{fingerprint}"));
            let versioned_index = crc(&format!("{uuid}\n{fingerprint}{index}"));
            if state.cover_fingerprint != fingerprint || state.current_id == plain {
                let previous = state.current_id.clone();
                state.current_id = if occupied.contains(&versioned) {
                    versioned_index.clone()
                } else {
                    versioned
                };
                state.cover_fingerprint = fingerprint;
                state.aliases.insert(previous);
                state.aliases.insert(plain.clone());
            }
            if occupied.contains(&state.current_id) {
                state.aliases.insert(state.current_id.clone());
                state.current_id = if occupied.contains(&versioned_index) {
                    indexed
                } else {
                    versioned_index
                };
            }
            app.computed_id = Some(state.current_id.parse()?);
            app.aliases = state
                .aliases
                .iter()
                .map(|s| s.parse())
                .collect::<std::result::Result<Vec<_>, _>>()?;
        }
        if !occupied.insert(app.id().to_string()) {
            bail!("duplicate application identity");
        }
    }
    persisted.retain(|uuid, _| active.contains(uuid));
    let mut counts = BTreeMap::new();
    for app in apps.iter() {
        for alias in &app.aliases {
            *counts.entry(*alias).or_insert(0usize) += 1;
        }
    }
    for app in apps {
        app.aliases
            .retain(|id| !occupied.contains(&id.to_string()) && counts[id] == 1);
        if let Some(uuid) = app.extra.get("uuid").and_then(Value::as_str)
            && let Some(state) = persisted.get_mut(uuid)
        {
            state.aliases = app.aliases.iter().map(u32::to_string).collect();
        }
    }
    document["root"]["app_id_aliases"] = serde_json::to_value(persisted)?;
    Ok(())
}

/// Previous reorder semantics: ignore unknown/duplicate IDs, then append every
/// application omitted by the caller in its existing relative order.
pub fn reorder(apps: &[App], order: &[Value]) -> Vec<App> {
    let mut by_uuid: std::collections::HashMap<&str, Vec<usize>> =
        std::collections::HashMap::with_capacity(apps.len());
    for (index, app) in apps.iter().enumerate().rev() {
        if let Some(id) = app.extra.get("uuid").and_then(Value::as_str) {
            by_uuid.entry(id).or_default().push(index);
        }
    }
    let mut moved = vec![false; apps.len()];
    let mut next = Vec::with_capacity(apps.len());
    for id in order.iter().filter_map(Value::as_str) {
        if let Some(indices) = by_uuid.get_mut(id)
            && let Some(index) = indices.pop()
        {
            moved[index] = true;
            next.push(apps[index].clone());
        }
    }
    for (index, app) in apps.iter().enumerate() {
        if !moved[index] {
            next.push(app.clone());
        }
    }
    next
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reorder_ignores_invalid_ids_and_preserves_omitted_apps_and_unknown_fields() {
        let apps: Vec<App> = ["a", "b", "c", "d"]
            .iter()
            .map(|uuid| {
                serde_json::from_value(json!({"name":uuid,"uuid":uuid,"custom":{"nested":true}}))
                    .unwrap()
            })
            .collect();
        let ordered = reorder(
            &apps,
            &[
                json!("c"),
                json!(17),
                json!(null),
                json!("c"),
                json!("missing"),
                json!("a"),
            ],
        );
        assert_eq!(
            ordered
                .iter()
                .map(|a| a.extra["uuid"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["c", "a", "b", "d"]
        );
        assert!(ordered.iter().all(|a| a.extra["custom"]["nested"] == true));
    }
    #[test]
    fn renaming_preserves_uuid_and_old_ids_resolve_after_cover_changes() {
        let d = tempfile::tempdir().unwrap();
        let mut a = App::desktop();
        a.extra
            .insert("uuid".into(), json!("f773d31b-43da-470c-80d5-02e777a6d993"));
        let mut apps = vec![a];
        let mut doc = json!({"root":{"other":123}});
        assign(&mut apps, &mut doc, d.path()).unwrap();
        let old = apps[0].id();
        assert!(
            apps[0]
                .aliases
                .contains(&crc("f773d31b-43da-470c-80d5-02e777a6d993").parse().unwrap())
        );
        apps[0].name = "Renamed".into();
        assign(&mut apps, &mut doc, d.path()).unwrap();
        assert_eq!(old, apps[0].id());
        std::fs::write(d.path().join("cover.png"), b"\x89PNG\r\n\x1a\nnew-cover").unwrap();
        apps[0]
            .extra
            .insert("image-path".into(), json!("cover.png"));
        assign(&mut apps, &mut doc, d.path()).unwrap();
        assert_ne!(old, apps[0].id());
        assert!(apps[0].aliases.contains(&old));
        assert_eq!(doc["root"]["other"], 123);
    }
    /// A library of 3,000 games, each with these pictures, saved an hour ago.
    fn big_library(folder: &Path, pictures: &[&str]) -> Vec<App> {
        let old = SystemTime::now() - Duration::from_secs(3600);
        let art = |name: String| {
            let path = folder.join(name);
            let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
            bytes.extend_from_slice(path.to_string_lossy().as_bytes());
            std::fs::write(&path, bytes).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(old).unwrap();
            path.display().to_string()
        };
        (0..GAMES)
            .map(|at| {
                let mut app = json!({"name": format!("Game {at}"), "uuid": format!("game-{at}")});
                for picture in pictures {
                    app[*picture] = json!(art(format!("{picture}-{at}.png")));
                }
                serde_json::from_value(app).unwrap()
            })
            .collect()
    }
    const GAMES: usize = 3000;
    #[test]
    fn covers_of_a_big_library_are_read_once_and_not_again_after_a_restart() {
        let d = tempfile::tempdir().unwrap();
        let mut apps = big_library(d.path(), &["image-path"]);
        let mut state = json!({});
        let mut reads = |apps: &mut Vec<App>| {
            HASHED.set(0);
            assign(apps, &mut state, d.path()).unwrap();
            HASHED.get()
        };
        assert_eq!(reads(&mut apps), GAMES);
        let ids: Vec<u32> = apps.iter().map(App::id).collect();
        // A restarted host has only the saved state.
        HASHES.lock().unwrap().clear();
        assert_eq!(reads(&mut apps), 0);
        assert_eq!(apps.iter().map(App::id).collect::<Vec<_>>(), ids);
        // One new cover is one read, and gives that game alone a new id.
        let changed = apps[7].extra["image-path"].as_str().unwrap();
        std::fs::write(changed, b"\x89PNG\r\n\x1a\nanother cover").unwrap();
        assert_eq!(reads(&mut apps), 1);
        let differ = apps.iter().zip(&ids).filter(|(app, id)| app.id() != **id);
        assert_eq!(differ.count(), 1);
    }
    #[test]
    fn a_library_request_opens_a_settled_picture_once() {
        let d = tempfile::tempdir().unwrap();
        let apps = big_library(d.path(), &["image-path", "hero-path"]);
        let look = || {
            OPENED.set(0);
            for app in &apps {
                assert_ne!(artwork(app, d.path()), d.path().join("box.png"));
                assert!(hero_artwork(app, d.path()).is_some());
            }
            OPENED.get()
        };
        assert_eq!(look(), 2 * GAMES);
        assert_eq!(look(), 0);
        // A picture that is replaced or goes is seen at once.
        let cover = PathBuf::from(apps[0].extra["image-path"].as_str().unwrap());
        std::fs::write(&cover, b"no picture any more").unwrap();
        assert_eq!(artwork(&apps[0], d.path()), d.path().join("box.png"));
        std::fs::remove_file(&cover).unwrap();
        assert_eq!(artwork(&apps[0], d.path()), d.path().join("box.png"));
    }
    #[test]
    fn the_icon_is_the_synced_png_and_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        let mut app = App::desktop();
        assert_eq!(icon(&app), None);
        let png = d.path().join("playnite_icon_game.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nicon").unwrap();
        let text = d.path().join("secrets.txt");
        std::fs::write(&text, b"not an image").unwrap();
        for (path, expected) in [
            (png.clone(), Some(png.clone())),
            (text, None),
            (d.path().join("missing.png"), None),
            (d.path().to_path_buf(), None),
        ] {
            app.extra.insert(
                "playnite-icon-path".into(),
                json!(format!(" {} ", path.display())),
            );
            assert_eq!(icon(&app), expected);
        }
    }

    #[test]
    fn a_cover_on_a_network_or_device_path_is_never_opened_and_is_named() {
        let d = tempfile::tempdir().unwrap();
        let png = d.path().join("cover.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\ncover").unwrap();
        let mut local = App::desktop();
        local.name = "Local".into();
        local
            .extra
            .insert("image-path".into(), json!(png.display().to_string()));
        assert_eq!(artwork(&local, d.path()), png);
        let mut share = App::desktop();
        share.name = "Share".into();
        share
            .extra
            .insert("image-path".into(), json!(r"\\192.0.2.1\covers\game.png"));
        assert_eq!(artwork(&share, d.path()), d.path().join("box.png"));
        // The same local file through a device path: opened before the guard, refused now.
        let mut device = App::desktop();
        device.name = "Device".into();
        device.extra.insert(
            "playnite-icon-path".into(),
            json!(format!(r"\\?\{}", png.display())),
        );
        assert_eq!(icon(&device), None);
        assert_eq!(
            network_covers(&[local, share, device]),
            ["Share".to_owned(), "Device".to_owned()]
        );
    }

    #[test]
    fn jpeg_covers_are_served_and_change_the_client_art_version() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("cover.jpg");
        std::fs::write(&path, b"\xff\xd8\xfffirst-cover").unwrap();
        let mut app = App::desktop();
        app.extra.insert("uuid".into(), json!("jpeg-game"));
        app.extra.insert("image-path".into(), json!("cover.jpg"));
        assert_eq!(artwork(&app, d.path()), path);
        let mut apps = vec![app];
        let mut aliases = json!({});
        assign(&mut apps, &mut aliases, d.path()).unwrap();
        let previous = apps[0].id();
        std::fs::write(&path, b"\xff\xd8\xffsecond-cover").unwrap();
        assign(&mut apps, &mut aliases, d.path()).unwrap();
        assert_ne!(apps[0].id(), previous);
        assert!(apps[0].aliases.contains(&previous));
        std::fs::write(&path, b"not an image").unwrap();
        assert_eq!(artwork(&apps[0], d.path()), d.path().join("box.png"));
    }

    #[test]
    fn a_picture_rubylight_brings_is_no_cover_of_the_apps_own() {
        let d = tempfile::tempdir().unwrap();
        for name in BUILT_IN.into_iter().chain(["mine.png"]) {
            std::fs::write(d.path().join(name), b"\x89PNG\r\n\x1a\npicture").unwrap();
        }
        std::fs::create_dir(d.path().join("covers")).unwrap();
        std::fs::write(d.path().join("covers/desktop.png"), b"\x89PNG\r\n\x1a\nown").unwrap();
        let own = |image: &str| {
            let mut app = App::desktop();
            app.extra.insert("image-path".into(), json!(image));
            // Moonlight goes on getting the picture either way.
            assert!(artwork(&app, d.path()).is_file(), "{image}");
            own_artwork(&app, d.path())
        };
        for brought in [
            "",
            "missing.png",
            "box.png",
            "desktop.png",
            "desktop-alt.png",
            "steam.png",
            "./assets/steam.png",
        ] {
            assert_eq!(own(brought), None, "{brought:?}");
        }
        let absolute = d.path().join("desktop.png").display().to_string();
        assert_eq!(own(&absolute), None, "named by its whole path");
        assert_eq!(own("mine.png"), Some(d.path().join("mine.png")));
        assert_eq!(
            own("covers/desktop.png"),
            Some(d.path().join("covers/desktop.png")),
            "somebody's own picture, though it has the name"
        );
        std::fs::copy(
            d.path().join("desktop.png"),
            d.path().join("covers/desktop.png"),
        )
        .unwrap();
        assert_eq!(own("covers/desktop.png"), None, "an older profile's copy");
    }

    #[test]
    fn hero_artwork_prefers_hero_over_header_and_rejects_network_paths() {
        let d = tempfile::tempdir().unwrap();
        let hero = d.path().join("library_hero.jpg");
        let header = d.path().join("header.jpg");
        std::fs::write(&hero, b"\xff\xd8\xffhero-art").unwrap();
        std::fs::write(&header, b"\xff\xd8\xffheader-art").unwrap();

        let mut app = App::desktop();
        assert_eq!(hero_artwork(&app, d.path()), None);

        app.extra.insert(
            "steam-header-path".into(),
            json!(header.display().to_string()),
        );
        assert_eq!(hero_artwork(&app, d.path()), Some(header.clone()));

        app.extra
            .insert("steam-hero-path".into(), json!(hero.display().to_string()));
        assert_eq!(hero_artwork(&app, d.path()), Some(hero.clone()));

        let mut unc = App::desktop();
        unc.extra.insert(
            "steam-hero-path".into(),
            json!(r"\\192.0.2.1\share\hero.jpg"),
        );
        assert_eq!(hero_artwork(&unc, d.path()), None);
    }
}
