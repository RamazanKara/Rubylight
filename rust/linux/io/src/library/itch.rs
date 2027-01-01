//! Games installed with the itch.io desktop app (native and Flatpak), read directly from
//! `butler.db`.
//!
//! Opens the SQLite database strictly read-only with bounded lock waits, row lengths, runtime
//! and entry count. Launches a verified native executable from `verdict` directly when present,
//! falling back to `itch://install?game_id=<id>&launch` only if the itch client is installed.
use super::stores::{Client, open_readonly_db, plain};
use anyhow::Result;
use butterpollo_session::library::{Game, Launch, Source};
use rusqlite::types::ValueRef;
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};

const ITCH: &str = "io.itch.itch";
const MAX_GAMES: usize = 10_000;

#[derive(Deserialize)]
struct Verdict {
    #[serde(default)]
    candidates: Vec<Candidate>,
}

#[derive(Deserialize)]
struct Candidate {
    path: String,
    #[serde(default)]
    flavor: String,
    #[serde(default)]
    arch: String,
    #[serde(default)]
    depth: u32,
}

/// Only accept HTTPS cover images hosted on itch.io's image CDN.
fn itch_cover_url(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .is_some_and(|host| {
            let host = host.to_ascii_lowercase();
            host.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                && (host == "itch.zone" || host.ends_with(".itch.zone"))
        })
        && !url.contains(|c: char| c.is_whitespace() || matches!(c, '"' | '\\' | '<' | '>'))
}

/// Join a relative executable path onto `folder`, refusing absolute paths and `..` traversal.
fn safe_relative(folder: &Path, value: &str) -> Option<PathBuf> {
    if value.is_empty()
        || value.contains(['\0', ':'])
        || value.starts_with(['/', '\\'])
        || value.split(['/', '\\']).any(|part| part == "..")
    {
        return None;
    }
    let path = Path::new(value);
    if !path
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    Some(folder.join(path))
}

/// Pick the best native Linux executable from a cave's `verdict` JSON.
fn pick_executable(install_dir: &Path, verdict_json: &str) -> Option<PathBuf> {
    let verdict: Verdict = serde_json::from_str(verdict_json).ok()?;
    verdict
        .candidates
        .into_iter()
        .filter(|candidate| {
            matches!(
                candidate.flavor.to_ascii_lowercase().as_str(),
                "linux" | "script" | ""
            )
        })
        .filter_map(|candidate| {
            let path = safe_relative(install_dir, &candidate.path)?;
            if !path.is_file() {
                return None;
            }
            let flavor_rank = match candidate.flavor.to_ascii_lowercase().as_str() {
                "linux" => 0u8,
                "script" => 1u8,
                _ => 2u8,
            };
            let arch_rank = match candidate.arch.to_ascii_lowercase().as_str() {
                "amd64" | "x86_64" => 0u8,
                "386" | "" => 1u8,
                _ => 2u8,
            };
            Some(((flavor_rank, arch_rank, candidate.depth), path))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, path)| path)
}

/// Convert days since 1970-01-01 using Howard Hinnant's civil-from-days inverse.
fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Parse an itch.io timestamp (Unix seconds integer/string or RFC 3339 date-time string).
fn parse_timestamp(value: ValueRef<'_>) -> Option<u64> {
    match value {
        ValueRef::Integer(ts) => (ts > 0).then_some(ts as u64),
        ValueRef::Real(ts) if ts.is_finite() && ts > 0.0 && ts < 1e12 => Some(ts as u64),
        ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes).ok()?.trim();
            if text.is_empty() {
                return None;
            }
            if let Ok(ts) = text.parse::<i64>() {
                return (ts > 0).then_some(ts as u64);
            }
            // RFC 3339 / SQLite ISO-8601: YYYY-MM-DD[T ]HH:MM:SS[.frac](Z|+HH:MM|-HH:MM)
            let (date, rest) = text.split_once(['T', ' '])?;
            let mut d = date.split('-');
            let year: i64 = d.next()?.parse().ok()?;
            let month: i64 = d.next()?.parse().ok()?;
            let day: i64 = d.next()?.parse().ok()?;
            if d.next().is_some() {
                return None;
            }
            let (time_part, offset_secs) = if let Some(t) = rest.strip_suffix(['Z', 'z']) {
                (t, 0i64)
            } else if let Some(pos) = rest.rfind(['+', '-']) {
                let sign = if rest.as_bytes()[pos] == b'+' {
                    1i64
                } else {
                    -1i64
                };
                let tz = &rest[pos + 1..];
                let (hh, mm) = tz.split_once(':')?;
                let hours: i64 = hh.parse().ok()?;
                let mins: i64 = mm.parse().ok()?;
                (&rest[..pos], sign * (hours * 3600 + mins * 60))
            } else {
                (rest, 0i64)
            };
            let time_no_frac = time_part
                .split_once('.')
                .map_or(time_part, |(main, _)| main);
            let mut t = time_no_frac.split(':');
            let hour: i64 = t.next()?.parse().ok()?;
            let min: i64 = t.next()?.parse().ok()?;
            let sec: i64 = t.next()?.parse().ok()?;
            if !(0..24).contains(&hour) || !(0..60).contains(&min) || !(0..61).contains(&sec) {
                return None;
            }
            let days = days_from_civil(year, month, day)?;
            let total = days * 86_400 + hour * 3600 + min * 60 + sec - offset_secs;
            (total > 0).then_some(total as u64)
        }
        _ => None,
    }
}

/// Convert `seconds_run` to minutes (rounding to nearest minute, keeping at least 1 for > 0s).
fn seconds_to_minutes(value: ValueRef<'_>) -> Option<u64> {
    let secs = match value {
        ValueRef::Integer(v) => v,
        ValueRef::Real(v) if v.is_finite() && v > 0.0 && v < 1e12 => v as i64,
        _ => return None,
    };
    if secs <= 0 {
        return None;
    }
    Some(((secs as u64).saturating_add(30) / 60).max(1))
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
        MAX_GAMES + 1
    ))?;
    let mut rows = query.query([])?;
    let mut games = Vec::new();
    let mut truncated = None;
    while let Some(row) = rows.next()? {
        if games.len() >= MAX_GAMES {
            truncated = Some(format!(
                "Only the first {MAX_GAMES} games of {} were read",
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
        let cave_id = text(0);
        let Ok(game_id) = row.get::<_, i64>(1) else {
            continue;
        };
        let title = text(2);
        let root = text(3);
        let folder_name = text(4);
        let custom_dir = text(5);
        if game_id <= 0
            || !plain(cave_id)
            || title.is_empty()
            || title.chars().any(char::is_control)
        {
            continue;
        }
        let install_dir = if !custom_dir.is_empty() && Path::new(custom_dir).is_absolute() {
            PathBuf::from(custom_dir)
        } else if Path::new(root).is_absolute() && plain(folder_name) {
            Path::new(root).join(folder_name)
        } else {
            continue;
        };
        let verdict = text(6);
        let launch = if let Some(exe) = pick_executable(&install_dir, verdict) {
            Some(Launch::Program {
                program: exe.to_string_lossy().into_owned(),
                arguments: String::new(),
            })
        } else if client.is_some() {
            Some(Launch::Uri {
                uri: format!("itch://install?game_id={game_id}&launch"),
            })
        } else {
            None
        };
        let mut game = Game::new(
            Source::Local,
            format!("itch:{key}{cave_id}"),
            title.to_owned(),
            &install_dir,
            launch,
        );
        if let Ok(value) = row.get_ref(7) {
            game.playtime_minutes = seconds_to_minutes(value);
        }
        if let Ok(value) = row.get_ref(8) {
            game.last_played = parse_timestamp(value);
        }
        game.cover_url = [text(9), text(10)]
            .into_iter()
            .find(|url| itch_cover_url(url))
            .map(str::to_owned);
        if let Some(local) = ["cover.png", "cover.jpg", "folder.jpg"]
            .into_iter()
            .map(|name| install_dir.join(name))
            .find(|path| path.is_file())
        {
            game.cover = Some(local);
        }
        games.push(game);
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
        Connection::open(&file).unwrap().execute_batch(&sql).unwrap();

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
            c.execute((format!("c-{i}"), i, format!("dir-{i}"))).unwrap();
        }
        drop(g);
        drop(c);
        conn.execute_batch("COMMIT;").unwrap();

        let (games, warning) = read_db(&file, Some(&test_client()), "").unwrap();
        assert_eq!(games.len(), MAX_GAMES);
        assert!(warning.is_some_and(|msg| msg.contains("10000")));

        let link = dir.path().join("link.db");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(read_db(&link, Some(&test_client()), "").is_err());
    }
}
