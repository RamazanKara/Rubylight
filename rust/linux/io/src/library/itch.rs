//! Games installed with the itch.io desktop app (native and Flatpak), read directly from
//! `butler.db`.
//!
//! Opens the SQLite database strictly read-only with bounded lock waits, row lengths, runtime
//! and entry count, delegating verdict/timestamp/cover logic to
//! `butterpollo_session::library::itch_parse`.
use super::stores::{Client, open_readonly_db};
use anyhow::Result;
use butterpollo_session::library::{
    Game,
    itch_parse::{ItchRow, MAX_ITCH_GAMES, build_itch_game, parse_timestamp_str},
};
use rusqlite::types::ValueRef;
use std::path::{Path, PathBuf};

const ITCH: &str = "io.itch.itch";

fn parse_timestamp(value: ValueRef<'_>) -> Option<u64> {
    match value {
        ValueRef::Integer(ts) => (ts > 0).then_some(ts as u64),
        ValueRef::Real(ts) if ts.is_finite() && ts > 0.0 && ts < 1e12 => Some(ts as u64),
        ValueRef::Text(bytes) => std::str::from_utf8(bytes)
            .ok()
            .and_then(parse_timestamp_str),
        _ => None,
    }
}

fn parse_seconds(value: ValueRef<'_>) -> Option<i64> {
    match value {
        ValueRef::Integer(v) => Some(v),
        ValueRef::Real(v) if v.is_finite() && v > 0.0 && v < 1e12 => Some(v as i64),
        _ => None,
    }
}

/// Read installed games from an itch.io `butler.db` SQLite database.
pub(super) fn read_db(
    file: &Path,
    client: Option<&Client>,
    key: &str,
) -> Result<(Vec<Game>, Option<String>)> {
    let db = open_readonly_db(file, "Invalid itch.io library")?;
    if !db.table_exists(None, "caves")?
        || !db.table_exists(None, "games")?
        || !db.table_exists(None, "install_locations")?
    {
        return Ok((vec![], None));
    }
    let has_col = |table: &str, col: &str| {
        db.prepare(&format!("SELECT {col} FROM {table} LIMIT 0"))
            .is_ok()
    };
    let folder_col = if has_col("caves", "install_folder_name") {
        "c.install_folder_name"
    } else if has_col("caves", "install_folder") {
        "c.install_folder"
    } else {
        return Ok((vec![], None));
    };
    let verdict_col = if has_col("caves", "verdict") {
        "c.verdict"
    } else {
        "NULL"
    };
    let seconds_col = if has_col("caves", "seconds_run") {
        "c.seconds_run"
    } else {
        "NULL"
    };
    let touched_col = if has_col("caves", "last_touched_at") {
        "c.last_touched_at"
    } else {
        "NULL"
    };
    let custom_dir_col = if has_col("caves", "custom_install_folder") {
        "c.custom_install_folder"
    } else {
        "NULL"
    };
    let still_cover_col = if has_col("games", "still_cover_url") {
        "g.still_cover_url"
    } else {
        "NULL"
    };
    let cover_col = if has_col("games", "cover_url") {
        "g.cover_url"
    } else {
        "NULL"
    };

    let mut query = db.prepare(&format!(
        "SELECT c.id, c.game_id, g.title, l.path, {folder_col}, {custom_dir_col}, {verdict_col}, {seconds_col}, {touched_col}, {still_cover_col}, {cover_col}
         FROM caves c
         JOIN games g ON g.id = c.game_id
         JOIN install_locations l ON l.id = c.install_location_id
         LIMIT {}",
        MAX_ITCH_GAMES + 1
    ))?;
    let mut rows = query.query([])?;
    let mut games = Vec::new();
    let mut truncated = None;
    while let Some(row) = rows.next()? {
        if games.len() >= MAX_ITCH_GAMES {
            truncated = Some(format!(
                "Only the first {MAX_ITCH_GAMES} games of {} were read",
                file.display()
            ));
            break;
        }
        let text = |col| {
            row.get_ref(col)
                .ok()
                .and_then(|value| value.as_str().ok())
                .unwrap_or("")
                .trim()
        };
        let Ok(game_id) = row.get::<_, i64>(1) else {
            continue;
        };
        let seconds_run = row.get_ref(7).ok().and_then(parse_seconds);
        let last_touched_at = row.get_ref(8).ok().and_then(parse_timestamp);
        if let Some(game) = build_itch_game(
            ItchRow {
                cave_id: text(0),
                game_id,
                title: text(2),
                install_root: text(3),
                folder_name: text(4),
                custom_dir: text(5),
                verdict: text(6),
                seconds_run,
                last_touched_at,
                still_cover_url: text(9),
                cover_url: text(10),
            },
            key,
            client.is_some(),
        ) {
            games.push(game);
        }
    }
    Ok((games, truncated))
}

pub(super) fn discover(games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let Some(home) = std::env::home_dir() else {
        return;
    };
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let package = home.join(".var/app").join(ITCH);
    for (file, source, key) in [
        (config.join("itch/butler.db"), None, ""),
        (
            package.join("config/itch/butler.db"),
            Some(ITCH),
            "flatpak:",
        ),
    ] {
        if !file.is_file() {
            continue;
        }
        let client = Client::find("itch", source);
        match read_db(&file, client.as_ref(), key) {
            Ok((found, warning)) => {
                games.extend(found.into_iter().filter_map(Game::installed_with_cover));
                if let Some(warning) = warning {
                    errors.push(warning);
                }
            }
            Err(error) => errors.push(format!("Reading {}: {error:#}", file.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_session::library::Launch;
    use rusqlite::Connection;

    const SAMPLE_SQL: &str = include_str!("fixtures/itch/butler_sample.sql");

    fn test_client() -> Client {
        Client {
            binary: "/usr/bin/itch".into(),
            prefix: vec![],
        }
    }

    #[test]
    fn parses_recorded_sample_verdicts_timestamps_and_covers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("apps");
        let exe = root.join("star-drifter/bin/star-drifter.x86_64");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"elf").unwrap();
        let local_cover = root.join("star-drifter/cover.png");
        std::fs::write(&local_cover, b"png").unwrap();

        let sql = SAMPLE_SQL.replace("__INSTALL_ROOT__", root.to_str().unwrap());
        let file = dir.path().join("butler.db");
        Connection::open(&file)
            .unwrap()
            .execute_batch(&sql)
            .unwrap();

        let (games, warning) = read_db(&file, Some(&test_client()), "").unwrap();
        assert!(warning.is_none());
        // cave-103 (`../escape`) is rejected.
        let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["itch:cave-101", "itch:cave-102", "itch:cave-104"]);

        let drifter = &games[0];
        assert_eq!(drifter.name, "Star Drifter");
        assert_eq!(
            drifter.launch,
            Some(Launch::Program {
                program: exe.to_string_lossy().into_owned(),
                arguments: String::new(),
            })
        );
        assert_eq!(drifter.playtime_minutes, Some(91));
        assert_eq!(drifter.last_played, Some(1_798_755_330));
        assert_eq!(
            drifter.cover_url.as_deref(),
            Some("https://img.itch.zone/aW1nLzEwMS5wbmc=/315x250%23c/abc.png")
        );
        assert_eq!(drifter.cover.as_deref(), Some(local_cover.as_path()));

        // HTML-only cave falls back to itch:// when client is present; evil cover URL rejected.
        let toy = &games[1];
        assert_eq!(
            toy.launch,
            Some(Launch::Uri {
                uri: "itch://install?game_id=102&launch".into(),
            })
        );
        assert_eq!(toy.cover_url, None);
        assert_eq!(toy.playtime_minutes, Some(2));
        assert_eq!(toy.last_played, Some(1_735_689_600));

        // Windows traversal candidate is rejected, falling back to itch://.
        let win = &games[2];
        assert_eq!(
            win.launch,
            Some(Launch::Uri {
                uri: "itch://install?game_id=104&launch".into(),
            })
        );
        assert_eq!(win.playtime_minutes, None);
        assert_eq!(win.last_played, None);

        // Without itch client installed, HTML-only cave has no launch action.
        let (no_client, _) = read_db(&file, None, "flatpak:").unwrap();
        assert_eq!(no_client[1].id, "itch:flatpak:cave-102");
        assert_eq!(no_client[1].launch, None);
    }

    #[test]
    fn parses_rfc3339_offsets_and_unix_timestamps() {
        assert_eq!(
            parse_timestamp(ValueRef::Text(b"2026-12-30T10:00:00+02:00")),
            Some(1_798_617_600)
        );
        assert_eq!(
            parse_timestamp(ValueRef::Text(b"2026-12-30 08:00:00.500Z")),
            Some(1_798_617_600)
        );
        assert_eq!(parse_timestamp(ValueRef::Integer(0)), None);
        assert_eq!(parse_timestamp(ValueRef::Text(b"not-a-date")), None);
    }

    #[test]
    fn refuses_symlink_and_caps_at_ten_thousand() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("butler.db");
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE install_locations (id TEXT, path TEXT);
             CREATE TABLE games (id INTEGER, title TEXT);
             CREATE TABLE caves (id TEXT, game_id INTEGER, install_location_id TEXT, install_folder_name TEXT);
             INSERT INTO install_locations VALUES ('d', '/games');",
        )
        .unwrap();
        let mut g = conn.prepare("INSERT INTO games VALUES (?, ?)").unwrap();
        let mut c = conn
            .prepare("INSERT INTO caves VALUES (?, ?, 'd', ?)")
            .unwrap();
        for i in 1..=10_005_i64 {
            g.execute((i, format!("Itch {i}"))).unwrap();
            c.execute((format!("c-{i}"), i, format!("dir-{i}")))
                .unwrap();
        }
        drop(g);
        drop(c);
        conn.execute_batch("COMMIT;").unwrap();

        let (games, warning) = read_db(&file, Some(&test_client()), "").unwrap();
        assert_eq!(games.len(), MAX_ITCH_GAMES);
        assert!(warning.is_some_and(|msg| msg.contains("10000")));

        let link = dir.path().join("link.db");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(read_db(&link, Some(&test_client()), "").is_err());
    }
}
