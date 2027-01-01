//! What a made-up manifest says about an app's update.
use super::*;
use rubylight_native_api::library::{GameUpdate, UpdateState};
use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

const APP: u32 = 570;

/// Writes `appmanifest_570.acf` into `steamapps` with these lines after its folder.
fn manifest(steamapps: &Path, lines: &[(&str, &str)]) -> PathBuf {
    let mut text = format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{APP}\"\n\t\"installdir\"\t\t\"dota 2 beta\"\n"
    );
    for (key, value) in lines {
        text.push_str(&format!("\t\"{key}\"\t\t\"{value}\"\n"));
    }
    text.push_str("}\n");
    let path = steamapps.join(format!("appmanifest_{APP}.acf"));
    std::fs::write(&path, text).unwrap();
    path
}
/// A Steam folder with the game's folder in it and this manifest.
fn steam(lines: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let apps = root.path().join("steamapps");
    std::fs::create_dir_all(apps.join("common").join("dota 2 beta")).unwrap();
    manifest(&apps, lines);
    root
}
fn read(roots: &[&Path], running: bool) -> Option<GameUpdate> {
    let roots: Vec<PathBuf> = roots.iter().map(|root| root.to_path_buf()).collect();
    updates(&roots, &BTreeSet::from([APP]), || running).remove(&APP)
}
fn state(flags: &str, total: &str, done: &str, running: bool) -> Option<GameUpdate> {
    let root = steam(&[
        ("StateFlags", flags),
        ("BytesToDownload", total),
        ("BytesDownloaded", done),
    ]);
    read(&[root.path()], running)
}
fn update(state: UpdateState, bytes: Option<(u64, u64)>) -> Option<GameUpdate> {
    Some(GameUpdate {
        state,
        bytes_total: bytes.map(|(total, _)| total),
        bytes_done: bytes.map(|(_, done)| done),
    })
}

#[test]
fn an_up_to_date_game_says_nothing() {
    assert_eq!(state("4", "0", "0", true), None);
    // The last update's bytes stay in the file.
    assert_eq!(state("4", "2000", "2000", true), None);
    // Installed and running, installed and being checked: no update either.
    assert_eq!(state("68", "0", "0", true), None);
    assert_eq!(state("131076", "0", "0", true), None);
}

#[test]
fn an_update_waits_with_its_size_once_steam_knows_it() {
    use UpdateState::Waiting;
    assert_eq!(state("6", "0", "0", true), update(Waiting, None));
    assert_eq!(
        state("6", "12000000000", "0", true),
        update(Waiting, Some((12_000_000_000, 0)))
    );
}

#[test]
fn a_download_shows_its_progress_only_while_steam_runs() {
    use UpdateState::{Updating, Waiting};
    let bytes = Some((1000, 400));
    for flags in ["1026", "1030", "262", "1048838"] {
        assert_eq!(state(flags, "1000", "400", true), update(Updating, bytes));
        // Steam was closed in the middle: the flags stay, nothing downloads.
        assert_eq!(state(flags, "1000", "400", false), update(Waiting, bytes));
    }
    // More than all of it is all of it.
    assert_eq!(
        state("1030", "1000", "4000", true),
        update(Updating, Some((1000, 1000)))
    );
}

#[test]
fn a_paused_update_is_paused_with_steam_open_or_closed() {
    for running in [true, false] {
        assert_eq!(
            state("1542", "1000", "400", running),
            update(UpdateState::Paused, Some((1000, 400)))
        );
    }
}

#[test]
fn a_game_that_is_leaving_or_a_file_that_says_nothing_has_no_update() {
    assert_eq!(state("2050", "0", "0", true), None, "being uninstalled");
    assert_eq!(state("3", "0", "0", true), None, "uninstalled");
    for flags in ["", "-2", "six", "99999999999999999999999"] {
        assert_eq!(state(flags, "1000", "0", true), None, "{flags:?}");
    }
    assert_eq!(read(&[steam(&[]).path()], true), None, "no flags at all");
    // Odd sizes lose the size, not the state.
    assert_eq!(
        state("6", "many", "-1", true),
        update(UpdateState::Waiting, None)
    );
}

#[test]
fn a_damaged_manifest_says_nothing_and_leaves_the_others_alone() {
    let root = steam(&[("StateFlags", "6")]);
    let apps = root.path().join("steamapps");
    let broken = [
        String::new(),
        "\"AppState\"".to_owned(),
        "\0\0\0\0".to_owned(),
        "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"StateFlags\"\t\t\"6\"\n}".to_owned(),
        "{".repeat(5000),
    ];
    for (index, text) in broken.iter().enumerate() {
        std::fs::write(apps.join("appmanifest_730.acf"), text).unwrap();
        let found = updates(
            &[root.path().to_owned()],
            &BTreeSet::from([APP, 730]),
            || true,
        );
        assert_eq!(found.keys().copied().collect::<Vec<_>>(), [APP], "{index}");
    }
}

#[test]
fn a_moved_game_is_read_where_it_is_now() {
    // Steam's own folder still has the old manifest, the game itself is in the second library.
    let old = steam(&[("StateFlags", "4")]);
    let new = steam(&[("StateFlags", "6"), ("BytesToDownload", "70")]);
    let folder = old.path().join("steamapps").join("common");
    std::fs::remove_dir_all(folder.join("dota 2 beta")).unwrap();
    let waiting = update(UpdateState::Waiting, Some((70, 0)));
    assert_eq!(read(&[old.path(), new.path()], true), waiting);
    // In either order.
    assert_eq!(read(&[new.path(), old.path()], true), waiting);
    std::fs::remove_dir_all(
        new.path()
            .join("steamapps")
            .join("common")
            .join("dota 2 beta"),
    )
    .unwrap();
    assert_eq!(read(&[old.path(), new.path()], true), None, "both are gone");
}

#[test]
fn a_changed_manifest_is_read_again_and_an_old_one_is_kept() {
    let root = steam(&[("StateFlags", "6")]);
    let apps = root.path().join("steamapps");
    let age = |path: &Path, seconds: u64| {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(seconds))
            .unwrap();
    };
    age(&manifest(&apps, &[("StateFlags", "6")]), 100);
    assert_eq!(
        read(&[root.path()], true),
        update(UpdateState::Waiting, None)
    );
    // The same size at another time.
    age(&manifest(&apps, &[("StateFlags", "4")]), 50);
    assert_eq!(read(&[root.path()], true), None);
    // Rewritten twice within a moment, as a download does.
    for done in ["10", "20"] {
        manifest(
            &apps,
            &[
                ("StateFlags", "1030"),
                ("BytesToDownload", "100"),
                ("BytesDownloaded", done),
            ],
        );
        assert_eq!(
            read(&[root.path()], true),
            update(UpdateState::Updating, Some((100, done.parse().unwrap())))
        );
    }
}

#[test]
fn steam_is_looked_for_only_when_a_game_has_an_update() {
    let root = steam(&[("StateFlags", "4")]);
    let found = updates(&[root.path().to_owned()], &BTreeSet::from([APP]), || {
        panic!("nothing to ask for")
    });
    assert!(found.is_empty());
}

#[test]
fn launch_curtain_never_accepts_an_incomplete_manifest() {
    let root = steam(&[
        ("StateFlags", "1542"),
        ("BytesToDownload", "500"),
        ("BytesDownloaded", "321"),
    ]);
    let path = root.path().join("steamapps/appmanifest_570.acf");
    let full = std::fs::read_to_string(&path).unwrap();
    let sample = || launch_update(&[root.path().to_owned()], APP, || true);
    assert_eq!(sample(), Ok(update(UpdateState::Paused, Some((500, 321)))));
    for cut in ["\"BytesToDownload\"", "\"BytesDownloaded\"", "1\"\n}"] {
        std::fs::write(&path, &full[..full.find(cut).unwrap()]).unwrap();
        assert_eq!(read(&[root.path()], true), None, "{cut}");
        assert_eq!(sample(), Err(ManifestUnavailable));
    }
    std::fs::remove_file(&path).unwrap();
    assert_eq!(sample(), Err(ManifestUnavailable));
    manifest(&root.path().join("steamapps"), &[("StateFlags", "4")]);
    assert_eq!(sample(), Ok(None));
}
