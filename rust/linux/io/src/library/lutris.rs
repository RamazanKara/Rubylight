//! Games installed with Lutris (native and Flatpak), read directly from `pga.db`.
//!
//! Reads the catalogue strictly read-only with bounded lock waits, row lengths, runtime and
//! entry count. Extracts titles, install directories, local artwork, last-played timestamps
//! and playtime in minutes where the database schema provides those columns.
use super::stores::{Client, open_readonly_db, plain};
use anyhow::{Context, Result};
use butterpollo_session::library::Game;
use rusqlite::types::ValueRef;
use std::path::{Path, PathBuf};

const LUTRIS: &str = "net.lutris.Lutris";
const MAX_GAMES: usize = 10_000;

/// Convert Lutris's stored playtime (floating-point hours) to whole minutes.
fn playtime_minutes(value: ValueRef<'_>) -> Option<u64> {
    let hours = match value {
        ValueRef::Real(v) => v,
        ValueRef::Integer(v) => v as f64,
        _ => return None,
    };
    if !hours.is_finite() || hours <= 0.0 || hours > 1e9 {
        return None;
    }
    let minutes = (hours * 60.0).round() as u64;
    (minutes > 0).then_some(minutes)
}

/// Convert Lutris's stored `lastplayed` (Unix seconds) to `Some(ts)` when positive.
fn last_played(value: ValueRef<'_>) -> Option<u64> {
    let ts = match value {
        ValueRef::Integer(v) => v,
        ValueRef::Real(v) if v.is_finite() && v > 0.0 && v < 1e12 => v as i64,
        _ => return None,
    };
    (ts > 0).then_some(ts as u64)
}

fn find_cover(data: &Path, cache: &Path, icons: Option<&Path>, slug: &str) -> Option<PathBuf> {
    if !plain(slug) {
        return None;
    }
    let mut allowed = vec![data, cache];
    if let Some(icons) = icons {
        allowed.push(icons);
    }
    [data, cache]
        .into_iter()
        .flat_map(|root| ["coverart", "banners"].map(|kind| root.join(kind)))
        .flat_map(|dir| ["jpg", "png"].map(|ext| dir.join(format!("{slug}.{ext}"))))
        .chain(icons.into_iter().flat_map(|dir| {
            ["128x128", "64x64"].map(|size| {
                dir.join("hicolor")
                    .join(size)
                    .join("apps")
                    .join(format!("lutris_{slug}.png"))
            })
        }))
        .find_map(|path| butterpollo_session::library::paths::checked_file_within(&path, &allowed))
}

/// Read installed non-Steam games from a Lutris `pga.db` file.
///
/// Older Lutris databases may omit `directory`, `playtime`, `lastplayed`, or the category
/// tables. Returns any games read (up to `MAX_GAMES`) plus a partial-scan error message when
/// the database contains more than `MAX_GAMES` installed entries so sync will not prune the rest.
pub(super) fn read_db(
    file: &Path,
    cache: &Path,
    icons: Option<&Path>,
    client: &Client,
    key: &str,
) -> Result<(Vec<Game>, Option<String>)> {
    let db = open_readonly_db(file, "Invalid Lutris library")?;
    let col = |name: &'static str| -> &'static str {
        if db
            .prepare(&format!("SELECT {name} FROM games LIMIT 0"))
            .is_ok()
        {
            name
        } else {
            "NULL"
        }
    };
    let directory = col("directory");
    let playtime_col = col("playtime");
    let lastplayed_col = col("lastplayed");
    let hidden = if db.table_exists(None, "categories")?
        && db.table_exists(None, "games_categories")?
    {
        "AND id NOT IN (SELECT game_id FROM games_categories JOIN categories ON categories.id = category_id WHERE categories.name = '.hidden')"
    } else {
        ""
    };
    let mut query = db.prepare(&format!(
        "SELECT id, name, slug, {directory}, {playtime_col}, {lastplayed_col} FROM games
        WHERE installed = 1 AND COALESCE(runner, '') != 'steam' {hidden} LIMIT {}",
        MAX_GAMES + 1
    ))?;
    let mut rows = query.query([])?;
    let mut games = Vec::new();
    let mut truncated = None;
    let data = file.parent().context("Missing Lutris data directory")?;
    while let Some(row) = rows.next()? {
        if games.len() >= MAX_GAMES {
            truncated = Some(format!(
                "Only the first {MAX_GAMES} games of {} were read",
                file.display()
            ));
            break;
        }
        let Ok(id) = row.get::<_, i64>(0) else {
            continue;
        };
        let text = |col| {
            row.get_ref(col)
                .ok()
                .and_then(|value| value.as_str().ok())
                .unwrap_or("")
                .trim()
        };
        let slug = text(2);
        let title = if text(1).is_empty() { slug } else { text(1) };
        if id <= 0 || title.is_empty() || title.chars().any(char::is_control) {
            continue;
        }
        let mut game = client.game(
            format!("lutris:{key}{id}"),
            title,
            &[&format!("lutris:rungameid/{id}")],
        );
        if Path::new(text(3)).is_absolute() {
            game.install_dir = text(3).to_owned();
        }
        if let Ok(value) = row.get_ref(4) {
            game.playtime_minutes = playtime_minutes(value);
        }
        if let Ok(value) = row.get_ref(5) {
            game.last_played = last_played(value);
        }
        game.cover = find_cover(data, cache, icons, slug);
        games.push(game);
    }
    Ok((games, truncated))
}

pub(super) fn discover(games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let Some(home) = std::env::home_dir() else {
        return;
    };
    let xdg = |name, fallback: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join(fallback))
    };
    let data = xdg("XDG_DATA_HOME", ".local/share");
    let cache = xdg("XDG_CACHE_HOME", ".cache");
    let package = home.join(".var/app").join(LUTRIS);
    for (file, cache, icons, source, key) in [
        (
            data.join("lutris/pga.db"),
            cache.join("lutris"),
            Some(data.join("icons")),
            None,
            "",
        ),
        (
            package.join("data/lutris/pga.db"),
            package.join("cache/lutris"),
            Some(package.join("data/icons")),
            Some(LUTRIS),
            "flatpak:",
        ),
    ] {
        if !file.is_file() {
            continue;
        }
        let Some(client) = Client::find("lutris", source) else {
            continue;
        };
        match read_db(&file, &cache, icons.as_deref(), &client, key) {
            Ok((found, warning)) => {
                games.extend(found);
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

    const SAMPLE_SQL: &str = include_str!("fixtures/lutris/pga_sample.sql");

    fn test_client() -> Client {
        Client {
            binary: "/usr/bin/lutris".into(),
            prefix: vec![],
        }
    }

    #[test]
    fn parses_recorded_sample_with_playtime_covers_and_null_runner() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("lutris");
        let cache = dir.path().join("cache");
        let icons = dir.path().join("icons");
        std::fs::create_dir_all(data.join("coverart")).unwrap();
        std::fs::create_dir_all(icons.join("hicolor/128x128/apps")).unwrap();
        let cover = data.join("coverart/celeste-sample.jpg");
        let icon = icons.join("hicolor/128x128/apps/lutris_slug-only-game.png");
        std::fs::write(&cover, b"jpg").unwrap();
        std::fs::write(&icon, b"png").unwrap();

        let file = data.join("pga.db");
        Connection::open(&file)
            .unwrap()
            .execute_batch(SAMPLE_SQL)
            .unwrap();

        let (games, warning) = read_db(&file, &cache, Some(&icons), &test_client(), "").unwrap();
        assert!(warning.is_none(), "{warning:?}");
        let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
        // Hidden (2), Steam (3), uninstalled (4), control-char title (6) are skipped.
        // NULL runner (5) and empty name with slug (7) are preserved.
        assert_eq!(ids, ["lutris:1", "lutris:5", "lutris:7", "lutris:8"]);

        let celeste = &games[0];
        assert_eq!(celeste.name, "Celeste Sample");
        assert_eq!(celeste.install_dir, "/games/celeste");
        assert_eq!(celeste.playtime_minutes, Some(750));
        assert_eq!(celeste.last_played, Some(1_735_689_600));
        assert_eq!(celeste.cover.as_deref(), Some(cover.as_path()));
        assert!(super::super::shared(celeste.launch.as_ref().unwrap()));

        let slug_only = &games[1];
        assert_eq!(slug_only.name, "slug-only-game");
        assert_eq!(slug_only.playtime_minutes, Some(15));
        assert_eq!(slug_only.last_played, None);
        assert_eq!(slug_only.cover.as_deref(), Some(icon.as_path()));

        let no_playtime = &games[3];
        assert_eq!(no_playtime.install_dir, "");
        assert_eq!(no_playtime.playtime_minutes, None);
        assert_eq!(no_playtime.last_played, None);
    }

    #[test]
    fn supports_minimal_older_schema_without_optional_columns_or_categories() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pga.db");
        Connection::open(&file)
            .unwrap()
            .execute_batch(
                "CREATE TABLE games (id INTEGER, name TEXT, slug TEXT, runner TEXT, installed INTEGER);
                 INSERT INTO games VALUES (9, 'Legacy', 'legacy', 'wine', 1);",
            )
            .unwrap();
        let (games, warning) =
            read_db(&file, dir.path(), None, &test_client(), "flatpak:").unwrap();
        assert!(warning.is_none());
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "lutris:flatpak:9");
        assert_eq!(games[0].playtime_minutes, None);
        assert_eq!(games[0].last_played, None);
    }

    #[test]
    fn caps_large_libraries_at_ten_thousand_and_reports_partial_scan() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pga.db");
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE games (id INTEGER, name TEXT, slug TEXT, runner TEXT, installed INTEGER);",
        )
        .unwrap();
        let mut stmt = conn
            .prepare("INSERT INTO games VALUES (?, ?, ?, 'wine', 1)")
            .unwrap();
        for i in 1..=10_005_i64 {
            stmt.execute((i, format!("Game {i}"), format!("game-{i}")))
                .unwrap();
        }
        drop(stmt);
        conn.execute_batch("COMMIT;").unwrap();

        let (games, warning) = read_db(&file, dir.path(), None, &test_client(), "").unwrap();
        assert_eq!(games.len(), MAX_GAMES);
        assert!(warning.is_some_and(|msg| msg.contains("10000")));
    }

    #[test]
    fn refuses_symlink_database() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.db");
        Connection::open(&real)
            .unwrap()
            .execute_batch(SAMPLE_SQL)
            .unwrap();
        let link = dir.path().join("pga.db");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(read_db(&link, dir.path(), None, &test_client(), "").is_err());
    }
}
