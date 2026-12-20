//! The games Steam and Heroic have installed on this PC, read from the files they keep.

use crate::{
    app::{Entry, Store},
    cover::Cover,
};
use serde::{Deserialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// Shared files that Steam installs like a game.
const REDISTRIBUTABLES: u32 = 228_980;
/// In `StateFlags`: the game is complete.
const INSTALLED: u32 = 4;

/// The installed games, by title.
pub(crate) fn games(home: &Path) -> Vec<Entry> {
    let mut games = steam(&home.join(".local/share/Steam"));
    games.extend(heroic(&home.join(".config/heroic")));
    games.sort_by_cached_key(|game| game.title.to_lowercase());
    games
}

/// The file's text; nothing, said in the log, if it is there but can't be read.
fn read(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!("could not read {}: {error}", path.display());
            None
        }
    }
}

fn files(folder: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|file| file.path())
}

/// The names and values in Valve's text format, in order, whatever block they are in.
pub(crate) fn pairs(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut name = None;
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        match c {
            '"' => {
                let mut word = String::new();
                while let Some(c) = rest.next() {
                    match c {
                        '"' => break,
                        '\\' => match rest.next() {
                            Some('n') => word.push('\n'),
                            Some('t') => word.push('\t'),
                            Some(c) => word.push(c),
                            None => {}
                        },
                        c => word.push(c),
                    }
                }
                match name.take() {
                    Some(name) => pairs.push((name, word)),
                    None => name = Some(word),
                }
            }
            // The word before was the name of a block.
            '{' | '}' => name = None,
            _ => {}
        }
    }
    pairs
}

fn steam(root: &Path) -> Vec<Entry> {
    let folders = read(&root.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
    let mut games = Vec::new();
    for (_, library) in pairs(&folders).iter().filter(|(name, _)| name == "path") {
        let library = Path::new(library).join("steamapps");
        for file in files(&library) {
            if file.extension().is_some_and(|kind| kind == "acf")
                && let Some(manifest) = read(&file)
                && let Some((id, title)) = installed(&manifest, &library.join("common"))
            {
                games.push(Entry::game(
                    &format!("steam:{id}"),
                    title,
                    // Inside Steam's own screen, so that its questions can be answered.
                    ["/usr/bin/steam", "-steamos3", "-gamepadui"]
                        .map(str::to_owned)
                        .into_iter()
                        .chain([format!("steam://rungameid/{id}")])
                        .collect(),
                    Store::Steam,
                    steam_cover(&root.join("appcache/librarycache").join(id.to_string()))
                        .map(Cover::Picture),
                ));
            }
        }
    }
    games
}

/// The number and title in a manifest, if it is of a game that is ready to play.
fn installed(manifest: &str, common: &Path) -> Option<(u32, String)> {
    let pairs = pairs(manifest);
    let value = |wanted: &str| {
        let (_, value) = pairs.iter().find(|(name, _)| name == wanted)?;
        Some(value)
    };
    let id: u32 = value("appid")?.parse().ok()?;
    let state: u32 = value("StateFlags")?.parse().ok()?;
    // Proton and the Linux runtimes say how to run other programs with them.
    let tool = common
        .join(value("installdir")?)
        .join("toolmanifest.vdf")
        .exists();
    (id != REDISTRIBUTABLES && state & INSTALLED != 0 && !tool)
        .then_some((id, value("name")?.clone()))
}

/// The upright cover, which is in the game's folder or one below.
fn steam_cover(folder: &Path) -> Option<PathBuf> {
    let covers = ["library_600x900.jpg", "library_capsule.jpg"];
    std::iter::once(folder.to_owned())
        .chain(files(folder).filter(|inner| inner.is_dir()))
        .flat_map(|folder| covers.map(|cover| folder.join(cover)))
        .find(|cover| cover.is_file())
}

fn json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_str(&read(path)?)
        .inspect_err(|error| tracing::warn!("could not read {}: {error}", path.display()))
        .ok()
}

/// A game installed from Epic, by its number.
#[derive(Deserialize)]
struct Epic {
    title: String,
    #[serde(default)]
    is_dlc: bool,
}

#[derive(Deserialize)]
struct GogGames {
    installed: Vec<Gog>,
}

#[derive(Deserialize)]
struct Gog {
    #[serde(rename = "appName")]
    id: String,
    #[serde(default)]
    is_dlc: bool,
}

/// What Heroic knows about every game the user owns.
#[derive(Deserialize)]
struct Known {
    #[serde(alias = "library")]
    games: Vec<About>,
}

#[derive(Deserialize)]
struct About {
    app_name: String,
    title: String,
    #[serde(default)]
    art_square: String,
}

fn heroic(root: &Path) -> Vec<Entry> {
    let known = |file: &str| -> HashMap<String, About> {
        json::<Known>(&root.join("store_cache").join(file))
            .map(|known| known.games)
            .unwrap_or_default()
            .into_iter()
            .map(|game| (game.app_name.clone(), game))
            .collect()
    };
    let mut games = Vec::new();
    let mut add = |id: &str, runner: &str, title: String, about: Option<&About>| {
        // Goes into an address; the stores use nothing else.
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
            tracing::warn!(title, "left out a game with an unusual number");
            return;
        }
        games.push(Entry::game(
            &format!("{runner}:{id}"),
            title,
            vec![
                "/usr/bin/env".to_owned(),
                // Keeps Heroic off the desktop's session bus.
                "DBUS_SESSION_BUS_ADDRESS=disabled:".to_owned(),
                "/usr/bin/heroic".to_owned(),
                "--no-gui".to_owned(),
                "--no-sandbox".to_owned(),
                format!("heroic://launch?appName={id}&runner={runner}"),
            ],
            Store::Heroic,
            about
                .and_then(|about| heroic_cover(&root.join("images-cache"), &about.art_square))
                .map(Cover::Picture),
        ));
    };
    let epic: HashMap<String, Epic> =
        json(&root.join("legendaryConfig/legendary/installed.json")).unwrap_or_default();
    let about = known("legendary_library.json");
    for (id, game) in epic.into_iter().filter(|(_, game)| !game.is_dlc) {
        add(&id, "legendary", game.title, about.get(&id));
    }
    let gog = json::<GogGames>(&root.join("gog_store/installed.json"));
    let about = known("gog_library.json");
    for game in gog.into_iter().flat_map(|games| games.installed) {
        if !game.is_dlc {
            let about = about.get(&game.id);
            let title = about.map_or_else(|| game.id.clone(), |about| about.title.clone());
            add(&game.id, "gog", title, about);
        }
    }
    games
}

/// Heroic keeps pictures under the hash of their address, usually of a small version.
fn heroic_cover(cache: &Path, address: &str) -> Option<PathBuf> {
    ["?h=400&resize=1&w=300", ""]
        .iter()
        .map(|size| cache.join(hex::encode(Sha256::digest(format!("{address}{size}")))))
        .find(|cover| cover.is_file())
}
