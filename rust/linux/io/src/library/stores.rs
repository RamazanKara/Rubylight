//! Games added to the Bottles library (native and Flatpak), plus shared helpers for local
//! launcher catalogue modules.
use crate::process::{find_program, open_unfollowed, quoted};
use anyhow::{Result, ensure};
use butterpollo_session::library::{Game, Launch, Source};
use rusqlite::{Connection, OpenFlags, limits::Limit};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const BOTTLES: &str = "com.usebottles.bottles";

/// A program and literal arguments. The host retains the typed action for launch.
pub(super) struct Client {
    pub(super) binary: String,
    pub(super) prefix: Vec<&'static str>,
}

impl Client {
    pub(super) fn find(name: &'static str, package: Option<&'static str>) -> Option<Self> {
        let mut prefix = vec![];
        let binary = if let Some(id) = package {
            prefix.push("run");
            if id == BOTTLES {
                prefix.push("--command=bottles-cli");
            }
            prefix.push(id);
            super::flatpak(id)?
        } else {
            find_program(name)?
        };
        Some(Self {
            binary: binary.to_str()?.to_owned(),
            prefix,
        })
    }

    pub(super) fn game(&self, id: String, title: &str, args: &[&str]) -> Game {
        let arguments = self
            .prefix
            .iter()
            .chain(args)
            .map(|s| quoted(s))
            .collect::<Vec<_>>()
            .join(" ");
        let mut game = Game::new(
            Source::Local,
            id,
            title.to_owned(),
            Path::new(""),
            Some(Launch::Program {
                program: self.binary.clone(),
                arguments,
            }),
        );
        game.working_dir = std::env::home_dir().unwrap_or_default();
        game
    }
}

pub(super) fn plain(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

/// Open a launcher SQLite catalogue strictly read-only with bounded lock waits, row size,
/// untrusted-schema disabled, and a 3 s progress timeout.
pub(super) fn open_readonly_db(file: &Path, label: &str) -> Result<Connection> {
    let meta = std::fs::symlink_metadata(file)?;
    ensure!(meta.is_file() && meta.len() <= 256 * 1024 * 1024, "{label}");
    let mut db = Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_millis(100))?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 16 * 1024 * 1024)?;
    db.pragma_update(None, "trusted_schema", false)?;
    let until = Instant::now() + Duration::from_secs(3);
    db.progress_handler(50_000, Some(move || Instant::now() >= until))?;
    Ok(db)
}

#[derive(Deserialize)]
struct Entry {
    name: Option<String>,
    bottle: Option<Bottle>,
    thumbnail: Option<String>,
}
#[derive(Deserialize)]
struct Bottle {
    name: String,
    path: Option<String>,
}

fn bottles(file: &Path, client: &Client, key: &str) -> Result<Vec<Game>> {
    let mut bytes = vec![];
    open_unfollowed(file, false)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1024 * 1024, "Invalid Bottles library");
    let records: BTreeMap<String, Entry> = serde_yaml_ng::from_slice(&bytes)?;
    Ok(records
        .into_iter()
        .filter_map(|(id, entry)| {
            let bottle = entry.bottle?;
            let title = entry.name.as_deref()?.trim();
            if !plain(&id)
                || !plain(&bottle.name)
                || title.is_empty()
                || title.chars().any(char::is_control)
            {
                return None;
            }
            let mut game = client.game(
                format!("bottles:{key}{id}"),
                title,
                &["run", "-b", &bottle.name, "-p", title],
            );
            if let Some(name) = bottle.path.filter(|name| plain(name))
                && let Some(picture) = entry
                    .thumbnail
                    .as_deref()
                    .and_then(|s| s.strip_prefix("grid:"))
                    .filter(|p| plain(p))
            {
                let cover = file
                    .parent()?
                    .join("bottles")
                    .join(name)
                    .join("grids")
                    .join(picture);
                game.cover = cover.is_file().then_some(cover);
            }
            Some(game)
        })
        .collect())
}

pub(super) fn discover(games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let Some(home) = std::env::home_dir() else {
        return;
    };
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"));
    let package = home.join(".var/app").join(BOTTLES);
    for (file, source, key) in [
        (data.join("bottles/library.yml"), None, ""),
        (
            package.join("data/bottles/library.yml"),
            Some(BOTTLES),
            "flatpak:",
        ),
    ] {
        if !file.is_file() {
            continue;
        }
        let Some(client) = Client::find("bottles-cli", source) else {
            continue;
        };
        match bottles(&file, &client, key) {
            Ok(found) => games.extend(found),
            Err(error) => errors.push(format!("Reading {}: {error:#}", file.display())),
        }
    }
}

#[test]
fn bottles_pass_titles_as_literal_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("library.yml");
    std::fs::write(
        &file,
        "abc:\n  name: One's $(game)\n  bottle:\n    name: My games\n",
    )
    .unwrap();
    let client = Client {
        binary: "/usr/bin/bottles-cli".into(),
        prefix: vec![],
    };
    let games = bottles(&file, &client, "").unwrap();
    let action = games[0].launch.as_ref().unwrap();
    assert!(!super::shared(action));
    assert_eq!(
        super::command(action, false).unwrap().1,
        ["run", "-b", "My games", "-p", "One's $(game)"]
    );
}
