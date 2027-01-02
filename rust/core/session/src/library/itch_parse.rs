//! Pure itch.io `butler.db` record helpers shared across Linux and Windows hosts.
//!
//! Handles verdict candidate selection, safe relative paths, cover CDN allowlisting,
//! RFC 3339 / Unix timestamp parsing, and `seconds_run` conversion without tying callers
//! to a specific SQLite binding.
use super::{Game, Launch, Source, paths};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Maximum number of itch.io caves read per database.
pub const MAX_ITCH_GAMES: usize = 10_000;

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
pub fn itch_cover_url(url: &str) -> bool {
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
pub fn safe_relative(folder: &Path, value: &str) -> Option<PathBuf> {
    if !paths::is_safe_rel_path(value) {
        return None;
    }
    Some(folder.join(value))
}

/// Pick the best native executable from a cave's `verdict` JSON for the current OS.
pub fn pick_executable(install_dir: &Path, verdict_json: &str) -> Option<PathBuf> {
    let is_windows = cfg!(windows);
    pick_executable_for(install_dir, verdict_json, is_windows)
}

/// Pick the best executable from a cave's `verdict` JSON for either Windows or POSIX hosts.
pub fn pick_executable_for(
    install_dir: &Path,
    verdict_json: &str,
    windows: bool,
) -> Option<PathBuf> {
    let verdict: Verdict = serde_json::from_str(verdict_json).ok()?;
    verdict
        .candidates
        .into_iter()
        .filter(|candidate| {
            let flavor = candidate.flavor.to_ascii_lowercase();
            if windows {
                matches!(flavor.as_str(), "windows" | "windows-script" | "")
            } else {
                matches!(flavor.as_str(), "linux" | "script" | "")
            }
        })
        .filter_map(|candidate| {
            let path = safe_relative(install_dir, &candidate.path)?;
            let path = paths::checked_file_within(&path, &[install_dir])?;
            let flavor = candidate.flavor.to_ascii_lowercase();
            let flavor_rank = match flavor.as_str() {
                "linux" | "windows" => 0u8,
                "script" | "windows-script" => 1u8,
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
pub fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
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

/// Parse an itch.io timestamp string (Unix seconds or RFC 3339 / ISO-8601 date-time).
pub fn parse_timestamp_str(raw: &str) -> Option<u64> {
    let text = raw.trim();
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

/// Convert `seconds_run` to minutes (rounded to nearest minute, keeping at least 1 for > 0 s).
pub fn seconds_to_minutes(secs: i64) -> Option<u64> {
    if secs <= 0 {
        return None;
    }
    Some(((secs as u64).saturating_add(30) / 60).max(1))
}

/// Reject names that are empty, relative markers, contain path separators or control characters.
pub fn plain_segment(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

/// Raw cave row extracted from `butler.db` by either platform SQLite reader.
pub struct ItchRow<'a> {
    pub cave_id: &'a str,
    pub game_id: i64,
    pub title: &'a str,
    pub install_root: &'a str,
    pub folder_name: &'a str,
    pub custom_dir: &'a str,
    pub verdict: &'a str,
    pub seconds_run: Option<i64>,
    pub last_touched_at: Option<u64>,
    pub still_cover_url: &'a str,
    pub cover_url: &'a str,
}

/// Build a [`Game`] from one `butler.db` row if its fields and install path are valid.
pub fn build_itch_game(row: ItchRow<'_>, key: &str, has_client: bool) -> Option<Game> {
    if row.game_id <= 0
        || !plain_segment(row.cave_id)
        || row.title.is_empty()
        || row.title.chars().any(char::is_control)
    {
        return None;
    }
    let install_dir = if !row.custom_dir.is_empty()
        && paths::is_safe_abs_path(Path::new(row.custom_dir))
    {
        PathBuf::from(row.custom_dir)
    } else if paths::is_safe_abs_path(Path::new(row.install_root)) && plain_segment(row.folder_name)
    {
        let joined = Path::new(row.install_root).join(row.folder_name);
        if !paths::is_safe_abs_path(&joined) {
            return None;
        }
        joined
    } else {
        return None;
    };
    let launch = if let Some(exe) = pick_executable(&install_dir, row.verdict) {
        Some(Launch::Program {
            program: exe.to_string_lossy().into_owned(),
            arguments: String::new(),
        })
    } else if has_client {
        Some(Launch::Uri {
            uri: format!("itch://install?game_id={}&launch", row.game_id),
        })
    } else {
        None
    };
    let mut game = Game::new(
        Source::Local,
        format!("itch:{key}{}", row.cave_id),
        row.title.to_owned(),
        &install_dir,
        launch,
    );
    game.playtime_minutes = row.seconds_run.and_then(seconds_to_minutes);
    game.last_played = row.last_touched_at;
    game.cover_url = [row.still_cover_url, row.cover_url]
        .into_iter()
        .find(|url| itch_cover_url(url))
        .map(str::to_owned);
    game.cover = ["cover.png", "cover.jpg", "folder.jpg"]
        .into_iter()
        .find_map(|name| paths::checked_file_within(&install_dir.join(name), &[&install_dir]));
    Some(game)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_cover_urls_and_timestamps() {
        assert!(itch_cover_url(
            "https://img.itch.zone/aW1nLzEwMS5wbmc=/315x250%23c/abc.png"
        ));
        assert!(!itch_cover_url("http://img.itch.zone/a.png"));
        assert!(!itch_cover_url("https://evil.example.com/a.png"));
        assert_eq!(
            parse_timestamp_str("2026-12-30T10:00:00+02:00"),
            Some(1_798_617_600)
        );
        assert_eq!(
            parse_timestamp_str("2026-12-30 08:00:00.500Z"),
            Some(1_798_617_600)
        );
        assert_eq!(parse_timestamp_str("1735689600"), Some(1_735_689_600));
        assert_eq!(parse_timestamp_str("0"), None);
        assert_eq!(parse_timestamp_str("bad"), None);
        assert_eq!(seconds_to_minutes(0), None);
        assert_eq!(seconds_to_minutes(10), Some(1));
        assert_eq!(seconds_to_minutes(125), Some(2));
    }

    #[test]
    fn picks_platform_executable_and_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let win = dir.path().join("bin/game.exe");
        let lin = dir.path().join("bin/game.x86_64");
        std::fs::create_dir_all(win.parent().unwrap()).unwrap();
        std::fs::write(&win, b"pe").unwrap();
        std::fs::write(&lin, b"elf").unwrap();
        let verdict = r#"{"candidates":[
            {"path":"../../evil.exe","flavor":"windows","arch":"amd64","depth":0},
            {"path":"bin/game.exe","flavor":"windows","arch":"amd64","depth":1},
            {"path":"bin/game.x86_64","flavor":"linux","arch":"amd64","depth":1}
        ]}"#;
        assert_eq!(
            pick_executable_for(dir.path(), verdict, false),
            Some(paths::clean_canonical(std::fs::canonicalize(&lin).unwrap()))
        );
        assert_eq!(
            pick_executable_for(dir.path(), verdict, true),
            Some(paths::clean_canonical(std::fs::canonicalize(&win).unwrap()))
        );
        assert!(safe_relative(dir.path(), "../escape").is_none());
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let target = outside.path().join("evil.x86_64");
            std::fs::write(&target, b"elf").unwrap();
            let link = dir.path().join("escape.x86_64");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let link_verdict =
                r#"{"candidates":[{"path":"escape.x86_64","flavor":"linux","arch":"amd64"}]}"#;
            assert!(pick_executable_for(dir.path(), link_verdict, false).is_none());
        }
    }
}
