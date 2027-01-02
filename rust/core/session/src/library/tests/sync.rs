//! Tests for launcher sync settings, exclusions, recent games, covers, and ownership.
use super::super::stores::base64;
use super::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[test]
fn every_launcher_is_on_and_synced_by_default_like_steam() {
    let defaults = Settings::default();
    for source in [
        Source::Epic,
        Source::Battlenet,
        Source::Ea,
        Source::Ubisoft,
        Source::Gog,
        Source::Microsoft,
    ] {
        assert!(defaults.enabled(source), "{source:?}");
    }
    // Steam's defaults for every launcher and the game folders.
    let steam = crate::steam::Settings::from_config(&butterpollo_config::config::Config::default());
    for source in SYNCED {
        let options = defaults.options(source).unwrap();
        assert_eq!(options.auto_sync, steam.auto_sync, "{source:?}");
        assert_eq!(
            options.remove_uninstalled, steam.remove_uninstalled,
            "{source:?}"
        );
        assert_eq!(
            options.sync_all_installed, steam.sync_all_installed,
            "{source:?}"
        );
        assert_eq!(options.recent_games, steam.recent_games, "{source:?}");
        assert_eq!(
            options.recent_max_age_days, steam.recent_max_age_days,
            "{source:?}"
        );
        assert!(options.exclusions.is_empty(), "{source:?}");
    }
    assert!(
        defaults.options(Source::Steam).is_none(),
        "Steam keeps its own sync"
    );
    assert!(defaults.any_automatic());
    let off = sync_settings(
        "library_battlenet_enabled = false\nlibrary_ea_enabled = false\nlibrary_ubisoft_enabled = false\nlibrary_microsoft_enabled = false\nlibrary_auto_sync = false\n",
    );
    for source in [
        Source::Battlenet,
        Source::Ea,
        Source::Ubisoft,
        Source::Microsoft,
    ] {
        assert!(!off.enabled(source), "{source:?}");
    }
    assert!(off.enabled(Source::Epic) && !off.options(Source::Epic).unwrap().auto_sync);
    assert!(!off.any_automatic());
    // Off for one launcher only: the automatic sync skips it and keeps the rest.
    let gog_by_hand = sync_settings("gog_auto_sync = false\n");
    let automatic = gog_by_hand.automatic();
    assert!(
        gog_by_hand.enabled(Source::Gog),
        "Sync now and Add games still read it"
    );
    assert!(!automatic.options(Source::Gog).unwrap().enabled);
    assert!(automatic.options(Source::Epic).unwrap().enabled);
    // Only Battle.net keeps a play history: the others always add every installed game.
    let recent = sync_settings(
        "battlenet_sync_all_installed = false\nepic_sync_all_installed = false\nbattlenet_recent_games = 3\n",
    );
    assert!(
        !recent
            .options(Source::Battlenet)
            .unwrap()
            .sync_all_installed
    );
    assert_eq!(recent.options(Source::Battlenet).unwrap().recent_games, 3);
    assert!(recent.options(Source::Epic).unwrap().sync_all_installed);
}

#[test]
fn a_launchers_own_sync_key_overrides_the_shared_library_sync() {
    // The shared Library sync value applies to every launcher; one whose own
    // key of earlier releases is still set reads that instead.
    let settings = sync_settings("library_auto_sync = false\ngog_auto_sync = true\n");
    assert!(!settings.options(Source::Epic).unwrap().auto_sync);
    assert!(settings.options(Source::Gog).unwrap().auto_sync);
    // Steam and Playnite read the shared value through their own settings.
    let steam = crate::steam::Settings::from_config(
        &butterpollo_config::config::Config::parse("library_auto_sync = false\n").unwrap(),
    );
    assert!(!steam.auto_sync);
    let playnite = crate::playnite::Settings::from_config(
        &butterpollo_config::config::Config::parse(
            "library_auto_sync = false\nplaynite_auto_sync = true\n",
        )
        .unwrap(),
    );
    assert!(playnite.auto_sync);
    // The recent-games options are shared too, and the shared remove switch
    // reaches the launchers.
    let recent = sync_settings(
        "library_sync_all_installed = false\nlibrary_recent_games = 2\nlibrary_recent_max_age_days = 0\nlibrary_autosync_remove_uninstalled = false\n",
    );
    let options = recent.options(Source::Battlenet).unwrap();
    assert!(!options.sync_all_installed);
    assert_eq!(options.recent_games, 2);
    assert_eq!(options.recent_max_age_days, 0);
    assert!(!options.remove_uninstalled);
    assert!(!recent.options(Source::Epic).unwrap().remove_uninstalled);
}

#[test]
fn a_launchers_games_to_leave_out_are_never_added_and_their_synced_apps_go() {
    let settings = sync_settings(
        "ubisoft_exclude_games = [{\"name\": \"MIRAGE\"}]\nepic_exclude_games = [\"namespace-1:item-2:Orion\"]\n",
    );
    let ubisoft = settings.options(Source::Ubisoft).unwrap();
    assert!(
        ubisoft.excludes("13504", "Mirage"),
        "by name, as names compare"
    );
    assert!(!ubisoft.excludes("13504", "Mirage 2"));
    // A plain entry is an id or a name.
    let plain = sync_settings("gog_exclude_games = [\"1207658924\", \"The Witcher\"]\n");
    let gog = plain.options(Source::Gog).unwrap();
    assert!(gog.excludes("1207658924", "Anything"));
    assert!(gog.excludes("1", "The Witcher™"));
    assert!(!gog.excludes("1", "The Witcher 2"));
    let games = vec![epic_game(), mirage()];
    let mut apps = vec![];
    assert_eq!(
        reconcile(&mut apps, &games, &settings, &Source::ALL, &[]).added,
        0,
        "{apps:?}"
    );
    // Synced before they were left out: they leave, whatever the read; an import stays.
    let mut apps = vec![];
    reconcile(&mut apps, &games, &Settings::default(), &Source::ALL, &[]);
    let mut kept = mirage();
    kept.id = "1".into();
    kept.name = "Mirage".into();
    let mut imported = vec![];
    import(&mut imported, &[kept.clone()], &[selected(&kept)]);
    apps.extend(imported);
    assert_eq!(apps.len(), 3);
    let change = reconcile(&mut apps, &games, &settings, &[], &[]);
    assert_eq!(change.removed, 2);
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0]["launcher-id"], "1");
}

#[test]
fn a_launcher_with_a_play_history_can_keep_only_its_recent_games_as_steam_does() {
    const DAY: u64 = 86_400;
    let now = 1_800_000_000;
    let game = |uid: &str, played: Option<u64>| {
        let mut game = battlenet(
            uid,
            "",
            Path::new(&format!("C:/Games/{uid}")),
            Some(Path::new("C:/Battle.net/Battle.net.exe")),
        )
        .unwrap();
        game.last_played = played;
        game
    };
    let games = vec![
        game("wow", Some(now - DAY)),
        game("fen", Some(now - 2 * DAY)),
        game("odin", Some(now - 40 * DAY)),
        game("w3", None),
    ];
    let recent =
        sync_settings("battlenet_sync_all_installed = false\nbattlenet_recent_games = 1\n");
    let mut apps = vec![];
    let change = reconcile_at(&mut apps, &games, &recent, &Source::ALL, &[], now);
    assert_eq!(change.added, 1);
    assert_eq!(apps[0]["name"], "World of Warcraft");
    // Two, played within 30 days: Diablo IV joins; Modern Warfare is too old, Warcraft III never played.
    let two = sync_settings("battlenet_sync_all_installed = false\nbattlenet_recent_games = 2\n");
    assert_eq!(
        reconcile_at(&mut apps, &games, &two, &Source::ALL, &[], now).added,
        1
    );
    let any_age = sync_settings(
        "battlenet_sync_all_installed = false\nbattlenet_recent_games = 5\nbattlenet_recent_max_age_days = 0\n",
    );
    assert_eq!(chosen(&games, &any_age, now).len(), 3);
    // Fallen out of the list: the synced app leaves even with Remove uninstalled games off, as Steam's.
    let one_kept = sync_settings(
        "battlenet_sync_all_installed = false\nbattlenet_recent_games = 1\nbattlenet_autosync_remove_uninstalled = false\n",
    );
    let change = reconcile_at(&mut apps, &games, &one_kept, &Source::ALL, &[], now);
    assert_eq!(change.removed, 1);
    assert_eq!(apps.len(), 1);
    // None at all: every recent app leaves.
    let none = sync_settings("battlenet_sync_all_installed = false\nbattlenet_recent_games = 0\n");
    assert_eq!(
        reconcile_at(&mut apps, &games, &none, &Source::ALL, &[], now).removed,
        1
    );
    // Every installed game, the default: all four.
    assert_eq!(
        reconcile_at(
            &mut apps,
            &games,
            &Settings::default(),
            &Source::ALL,
            &[],
            now
        )
        .added,
        4
    );
}

#[test]
fn battlenet_play_history_and_epic_box_art_are_read_from_the_launchers_files() {
    let config = br#"{"Client": {}, "Games": {"battle_net": {"Resumable": "false"},
        "W3": {"LastPlayed": "1785312857"}, "odin": {"LastPlayed": 1767294556}, "fen": {"LastPlayed": "0"}}}"#;
    let mut with_bom = b"\xef\xbb\xbf".to_vec();
    with_bom.extend_from_slice(config);
    let played = battlenet_last_played(&with_bom).unwrap();
    assert_eq!(played.len(), 2, "{played:?}");
    assert_eq!(played["w3"], 1_785_312_857);
    assert_eq!(played["odin"], 1_767_294_556);
    assert!(battlenet_last_played(b"not json").is_err());
    // catcache.bin: base64 of the catalog items, as the launcher writes it.
    let items = json!([
        {"namespace": "namespace-1", "id": "item-2", "keyImages": [
            {"type": "DieselGameBox", "url": "https://cdn1.epicgames.com/wide.jpg"},
            {"type": "DieselGameBoxTall", "url": "https://cdn1.epicgames.com/item/tall_1200x1600.jpg"}]},
        {"namespace": "other", "id": "offer", "keyImages": [
            {"type": "OfferImageTall", "url": "https://cdn1.epicgames.com/offer.png"}]},
        {"namespace": "evil", "id": "1", "keyImages": [
            {"type": "DieselGameBoxTall", "url": "https://cdn1.epicgames.com.example.org/x.jpg"}]},
        {"namespace": "evil", "id": "2", "keyImages": [
            {"type": "DieselGameBoxTall", "url": "http://cdn1.epicgames.com/x.jpg"}]},
        {"namespace": "evil", "id": "3", "keyImages": [
            {"type": "DieselGameBoxTall", "url": "https://user@cdn1.epicgames.com/x.jpg"}]},
        {"namespace": "none", "id": "4"},
        null,
        123,
        {"namespace": "null-images", "id": "5", "keyImages": null},
        {"namespace": "bad-images", "id": "6", "keyImages": "not-an-array"},
        {"namespace": "mixed", "id": "7", "keyImages": [
            null,
            123,
            "str",
            [1],
            {"type": 9, "url": null},
            {"type": "DieselGameBoxTall", "url": "https://cdn1.epicgames.com/mixed.jpg"}
        ]},
    ]);
    let encoded = base64_for_test(items.to_string().as_bytes());
    let covers = epic_covers(encoded.as_bytes()).unwrap();
    assert_eq!(covers.len(), 3, "{covers:?}");
    assert_eq!(covers["mixed:7"], "https://cdn1.epicgames.com/mixed.jpg");
    let game = epic_game();
    let key = epic_cover_key(&game.id).unwrap();
    assert_eq!(key, "namespace-1:item-2");
    assert_eq!(
        covers[&key],
        "https://cdn1.epicgames.com/item/tall_1200x1600.jpg"
    );
    assert_eq!(
        covers["other:offer"],
        "https://cdn1.epicgames.com/offer.png"
    );
    assert_eq!(epic_cover_key("no-app"), None);
    assert!(epic_covers(b"not base64!").is_err());
    // Every length decodes, with and without padding and line breaks.
    for length in 0..8 {
        let bytes: Vec<u8> = (0..length).map(|at| (at * 37 % 256) as u8).collect();
        let text = base64_for_test(&bytes);
        assert_eq!(base64(text.as_bytes()).unwrap(), bytes, "{text}");
        assert_eq!(
            base64(text.trim_end_matches('=').as_bytes()).unwrap(),
            bytes
        );
        let wrapped = format!("{}\r\n{}", &text[..text.len() / 2], &text[text.len() / 2..]);
        assert_eq!(base64(wrapped.as_bytes()).unwrap(), bytes);
    }
}
/// Standard base64 with padding, to write what the Epic launcher writes.
fn base64_for_test(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let value = chunk.iter().enumerate().fold(0u32, |value, (at, byte)| {
            value | (u32::from(*byte) << (16 - 8 * at))
        });
        for at in 0..4 {
            if at <= chunk.len() {
                text.push(ALPHABET[((value >> (18 - 6 * at)) & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

#[test]
fn an_app_of_a_launchers_game_without_a_cover_gets_the_launchers_and_a_users_cover_stays() {
    let mut covered = mirage();
    covered.cover = Some(PathBuf::from(r"C:\Profile\covers\launcher_mirage.png"));
    let mut apps = vec![];
    // Synced before covers were read.
    reconcile(
        &mut apps,
        &[mirage()],
        &Settings::default(),
        &Source::ALL,
        &[],
    );
    assert!(apps[0].get("image-path").is_none());
    let mut imported_game = mirage();
    imported_game.id = "2".into();
    imported_game.name = "Imported".into();
    import(
        &mut apps,
        &[imported_game.clone()],
        &[selected(&imported_game)],
    );
    apps.push(json!({"name": "Mine", "launcher-source": "ubisoft", "launcher-id": "3", "image-path": "D:/mine.png"}));
    let mut mine = mirage();
    mine.id = "3".into();
    mine.name = "Mine".into();
    mine.cover = covered.cover.clone();
    let mut imported_cover = imported_game.clone();
    imported_cover.cover = covered.cover.clone();
    let change = reconcile(
        &mut apps,
        &[covered, imported_cover, mine],
        &Settings::default(),
        &Source::ALL,
        &[],
    );
    assert_eq!(change.covered, 2);
    assert_eq!(
        apps[0]["image-path"],
        "C:/Profile/covers/launcher_mirage.png"
    );
    assert_eq!(
        apps[1]["image-path"],
        "C:/Profile/covers/launcher_mirage.png"
    );
    assert_eq!(apps[2]["image-path"], "D:/mine.png");
    // Once: nothing more to fill.
    assert!(!reconcile(&mut apps, &[], &Settings::default(), &[], &[]).changed());
}

#[test]
fn the_launcher_sync_adds_installed_games_once_and_leaves_steam_imports_and_dismissed_games() {
    let settings = Settings::default();
    let epic = epic_game();
    let mut broken = mirage();
    broken.id = "999".into();
    broken.name = "Broken".into();
    broken.unavailable_reason = Some("Install or repair Ubisoft Connect.".into());
    let mut dismissed = mirage();
    dismissed.id = "777".into();
    dismissed.name = "Deleted by the user".into();
    let steam = Game::new(
        Source::Steam,
        "570".into(),
        "Dota 2".into(),
        Path::new("C:/Steam/dota"),
        Some(Launch::Uri {
            uri: "steam://rungameid/570".into(),
        }),
    );
    let games = vec![epic.clone(), mirage(), broken, dismissed, steam];
    let mut apps = vec![json!({"name": "Desktop", "uuid": "d"})];
    let change = reconcile(
        &mut apps,
        &games,
        &settings,
        &Source::ALL,
        &["ubisoft:777".into()],
    );
    assert_eq!(
        change,
        SyncChange {
            added: 2,
            ..SyncChange::default()
        }
    );
    let synced: Vec<&str> = apps
        .iter()
        .filter_map(|app| managed_key(app).map(|_| app["name"].as_str().unwrap()))
        .collect();
    assert_eq!(synced, [epic.name.as_str(), "Mirage"]);
    assert!(apps.iter().all(|app| app["launcher-source"] != "steam"));
    // Idempotent.
    assert_eq!(
        reconcile(
            &mut apps,
            &games,
            &settings,
            &Source::ALL,
            &["ubisoft:777".into()]
        ),
        SyncChange::default()
    );
    // A game imported by hand is not synced twice.
    let mut manual = vec![];
    import(&mut manual, &games, &[selected(&epic)]);
    assert_eq!(
        reconcile(&mut manual, &games[..1], &settings, &Source::ALL, &[]),
        SyncChange::default()
    );
    // Not synced automatically: the automatic sync changes nothing; Sync now adds the games,
    // as Steam's does.
    let off = sync_settings("library_auto_sync = false\n");
    let mut none = vec![];
    assert!(
        !reconcile(&mut none, &games, &off.automatic(), &Source::ALL, &[]).changed()
            && none.is_empty()
    );
    assert_eq!(
        reconcile(
            &mut none,
            &games,
            &off,
            &Source::ALL,
            &["ubisoft:777".into()]
        )
        .added,
        2
    );
    // A launcher that is off syncs nothing.
    let no_ubisoft = sync_settings("library_ubisoft_enabled = false\n");
    let mut epic_only = vec![];
    reconcile(&mut epic_only, &games, &no_ubisoft, &Source::ALL, &[]);
    assert_eq!(epic_only.len(), 1);
}

#[test]
fn an_uninstalled_synced_game_leaves_only_after_a_clean_read_and_manual_apps_stay() {
    let settings = Settings::default();
    let games = vec![epic_game(), mirage()];
    let mut apps = vec![];
    reconcile(&mut apps, &games, &settings, &Source::ALL, &[]);
    let mut kept = mirage();
    kept.id = "1".into();
    kept.name = "Imported by hand".into();
    import(&mut apps, &[kept.clone()], &[selected(&kept)]);
    assert_eq!(apps.len(), 3);
    // Ubisoft's read failed: its games stay although the scan has none.
    let read: Vec<Source> = Source::ALL
        .into_iter()
        .filter(|s| *s != Source::Ubisoft)
        .collect();
    assert_eq!(
        reconcile(&mut apps, &games[..1], &settings, &read, &[]).removed,
        0
    );
    // A readable Ubisoft record on an offline drive still identifies the game.
    let offline = [epic_game(), mirage().defer()];
    assert!(!reconcile(&mut apps, &offline, &settings, &Source::ALL, &[]).changed());
    assert!(!prune_uninstalled(&mut apps, &offline, &settings, &Source::ALL).changed());
    // A clean read without Mirage removes the synced copy, never the import.
    let change = reconcile(&mut apps, &games[..1], &settings, &Source::ALL, &[]);
    assert_eq!(
        change,
        SyncChange {
            removed: 1,
            ..SyncChange::default()
        }
    );
    assert!(apps.iter().any(|app| app["name"] == "Imported by hand"));
    assert!(!apps.iter().any(|app| app["name"] == "Mirage"));
    // Without remove-uninstalled the synced copy stays.
    let keep = sync_settings("library_autosync_remove_uninstalled = false\n");
    let mut apps = vec![];
    reconcile(&mut apps, &games, &keep, &Source::ALL, &[]);
    assert_eq!(
        reconcile(&mut apps, &[], &keep, &Source::ALL, &[]).removed,
        0
    );
    assert_eq!(apps.len(), 2);
}

#[test]
fn a_synced_launchers_app_gets_its_launch_fields_refreshed_until_it_is_edited() {
    let settings = Settings::default();
    let mut apps = vec![];
    reconcile(&mut apps, &[mirage()], &settings, &Source::ALL, &[]);
    assert_eq!(apps[0]["cmd"], "uplay://launch/13504");
    assert_eq!(apps[0][LAUNCHER_COMMAND], "uplay://launch/13504");
    assert_eq!(apps[0][LAUNCHER_NAME], "Mirage");
    apps[0]["custom"] = json!(true);
    apps[0]["image-path"] = json!("D:/mine.png");
    // The launcher moved the game, renamed it and launches it another way.
    let mut moved = mirage();
    moved.name = "Mirage Reborn".into();
    moved.install_dir = r"F:\Games\Mirage2".into();
    moved.working_dir = PathBuf::from(r"F:\Games\Mirage2");
    moved.launch = Some(Launch::Program {
        program: r"C:\UbisoftConnect.exe".into(),
        arguments: "-launch 13504".into(),
    });
    let change = reconcile(&mut apps, &[moved.clone()], &settings, &Source::ALL, &[]);
    assert_eq!(change.updated, 1, "{change:?}");
    assert_eq!(change.handed_over, 0);
    assert_eq!(apps[0]["name"], "Mirage Reborn");
    assert_eq!(apps[0][LAUNCHER_NAME], "Mirage Reborn");
    assert_eq!(apps[0]["cmd"], r#""C:\UbisoftConnect.exe" -launch 13504"#);
    assert_eq!(apps[0][LAUNCHER_COMMAND], apps[0]["cmd"]);
    assert_eq!(apps[0]["launcher-install-dir"], r"F:\Games\Mirage2");
    assert_eq!(apps[0]["custom"], json!(true), "custom fields stay");
    assert_eq!(
        apps[0]["image-path"], "D:/mine.png",
        "the user's cover stays"
    );
    // Nothing left to refresh.
    assert_eq!(
        reconcile(&mut apps, &[moved], &settings, &Source::ALL, &[]),
        SyncChange::default()
    );
    let mut renamed = mirage();
    renamed.name = "Mirage Again".into();
    // Edited outside the console: handed over instead of rewritten, and kept even
    // when the game later leaves.
    apps[0]["cmd"] = json!("my command");
    let change = reconcile(&mut apps, &[renamed.clone()], &settings, &Source::ALL, &[]);
    assert_eq!(change.handed_over, 1);
    assert_eq!(apps[0]["cmd"], "my command");
    assert_eq!(apps[0]["name"], "Mirage Reborn");
    assert_eq!(apps[0].get(SYNCED_BY), None);
    assert_eq!(apps[0][MANAGED], "manual");
    assert_eq!(
        reconcile(&mut apps, &[], &settings, &Source::ALL, &[]),
        SyncChange::default()
    );
    assert_eq!(apps.len(), 1);
    // A name edited outside the console hands over too.
    let mut apps = vec![];
    reconcile(&mut apps, &[mirage()], &settings, &Source::ALL, &[]);
    apps[0]["name"] = json!("My Mirage");
    let change = reconcile(&mut apps, &[renamed], &settings, &Source::ALL, &[]);
    assert_eq!(change.handed_over, 1);
    assert_eq!(apps[0]["name"], "My Mirage");
}

#[test]
fn a_synced_app_from_before_the_name_baseline_keeps_its_name_but_gets_its_command() {
    let settings = Settings::default();
    let mut apps = vec![json!({
        "name": "My Mirage", "uuid": mirage().uuid(),
        "launcher-source": "ubisoft", "launcher-id": "13504",
        "launcher-managed": "auto", "synced-by": "launcher",
        "cmd": "uplay://launch/13504", "launcher-command": "uplay://launch/13504",
        "working-dir": r"F:\Games\Mirage",
    })];
    let mut moved = mirage();
    moved.name = "Mirage Reborn".into();
    moved.launch = Some(Launch::Program {
        program: r"C:\UbisoftConnect.exe".into(),
        arguments: "-launch 13504".into(),
    });
    let change = reconcile(&mut apps, &[moved], &settings, &Source::ALL, &[]);
    assert_eq!(change.updated, 1);
    assert_eq!(change.handed_over, 0);
    assert_eq!(
        apps[0]["name"], "My Mirage",
        "no baseline: preserved, never guessed"
    );
    assert!(apps[0].get(LAUNCHER_NAME).is_none());
    assert_eq!(apps[0]["cmd"], r#""C:\UbisoftConnect.exe" -launch 13504"#);
}

#[test]
fn the_ownership_stamp_runs_once_and_takes_steam_apps_only_after_the_old_opt_in() {
    let document = || {
        json!({"apps": [
            {"name": "Vibepollo's Portal", "steam-id": "620", "steam-managed": "auto"},
            {"name": "Mirage", "launcher-source": "ubisoft", "launcher-id": "13504", "launcher-managed": "auto"},
            {"name": "Kart", "playnite-id": "aa", "playnite-managed": "auto"},
            {"name": "Imported", "steam-id": "570", "steam-managed": "manual"},
            {"name": "Desktop"},
        ]})
    };
    let mut without = document();
    assert_eq!(
        stamp_synced(&mut without, false),
        Some(Stamped {
            steam: 0,
            launcher: 1,
            playnite: 1
        })
    );
    let stamps: Vec<&Value> = without["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|app| &app[SYNCED_BY])
        .collect();
    assert_eq!(
        stamps,
        [
            &Value::Null,
            &json!("launcher"),
            &json!("playnite"),
            &Value::Null,
            &Value::Null
        ]
    );
    assert_eq!(without[SYNC_OWNER_VERSION], 1);
    // Once: a later start stamps nothing, even an app that lost its stamp.
    let ran = without.clone();
    assert_eq!(stamp_synced(&mut without, true), None);
    assert_eq!(without, ran);
    let mut opted_in = document();
    assert_eq!(stamp_synced(&mut opted_in, true).unwrap().steam, 1);
    assert_eq!(opted_in["apps"][0][SYNCED_BY], "steam");
    assert_eq!(opted_in["apps"][3].get(SYNCED_BY), None);
}

#[test]
fn a_handed_over_app_loses_its_stamp_and_the_launcher_sync_leaves_it() {
    let settings = Settings::default();
    let games = vec![mirage()];
    let mut apps = vec![];
    reconcile(&mut apps, &games, &settings, &Source::ALL, &[]);
    assert_eq!(apps[0][SYNCED_BY], "launcher");
    hand_over(&mut apps[0], "launcher");
    assert_eq!(apps[0].get(SYNCED_BY), None);
    assert_eq!(apps[0][MANAGED], "manual");
    // Uninstalled: the user's app stays, and the game is not added a second time.
    assert_eq!(
        reconcile(&mut apps, &[], &settings, &Source::ALL, &[]),
        SyncChange::default()
    );
    assert_eq!(
        reconcile(&mut apps, &games, &settings, &Source::ALL, &[]),
        SyncChange::default()
    );
    assert_eq!(apps.len(), 1);
    // An unstamped `launcher-managed: auto` app is the user's as well.
    let mut theirs = vec![json!({"name": "Mirage", "launcher-source": "ubisoft",
        "launcher-id": "13504", "launcher-managed": "auto"})];
    assert!(!reconcile(&mut theirs, &[], &settings, &Source::ALL, &[]).changed());
    assert_eq!(theirs.len(), 1);
    assert_eq!(dismissal_keys(&theirs[0]), ["ubisoft:13504"]);
}

#[test]
fn externally_edited_launcher_app_is_handed_over_even_if_uninstalled_or_aged_out() {
    let mut settings = Settings::default();
    settings
        .sources
        .get_mut(&Source::Ubisoft)
        .unwrap()
        .remove_uninstalled = true;
    let games = vec![mirage()];
    let mut apps = vec![];
    reconcile(&mut apps, &games, &settings, &Source::ALL, &[]);
    apps[0]["cmd"] = json!("D:/Custom/custom_launcher.exe");
    let change = reconcile(&mut apps, &[], &settings, &Source::ALL, &[]);
    assert_eq!(change.handed_over, 1);
    assert_eq!(change.removed, 0);
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].get(SYNCED_BY), None);
    assert_eq!(apps[0][MANAGED], "manual");
}

#[test]
fn playnite_leaves_launcher_cleanup_to_each_readable_store() {
    let settings = Settings::default();
    let mut game = mirage();
    game.source = Source::Epic;
    let read = [Source::Epic];
    let mut apps = Vec::new();
    reconcile(
        &mut apps,
        std::slice::from_ref(&game),
        &settings,
        &read,
        &[],
    );
    assert_eq!(apps.len(), 1);
    let mut edited = apps[0].clone();
    edited["cmd"] = json!("custom");
    apps.push(edited);
    apps.push(json!({"name":"Manual", "launcher-source":"epic", "launcher-id":"abc"}));
    assert!(!prune_uninstalled(&mut apps, &[game], &settings, &read).changed());
    assert!(!prune_uninstalled(&mut apps, &[], &settings, &[]).changed());
    let keep = sync_settings("library_autosync_remove_uninstalled = false\n");
    assert!(!prune_uninstalled(&mut apps, &[], &keep, &read).changed());
    assert_eq!(
        prune_uninstalled(&mut apps, &[], &settings, &read).removed,
        1
    );
    assert_eq!(apps[0]["cmd"], "custom");
    assert_eq!(apps[1]["name"], "Manual");
}

#[test]
fn sync_now_fills_missing_epic_installs_beside_playnite_without_duplicates() {
    let settings = Settings::default();
    let mut apps = Vec::new();
    let games = [epic_game(), mirage()];
    let read = [Source::Epic, Source::Ubisoft];
    let sync = |apps: &mut Vec<Value>,
                games: &[Game],
                read: &[Source],
                dismissed: &[String],
                automatic| {
        reconcile_with_playnite(apps, games, &settings, read, dismissed, automatic)
    };
    assert!(!sync(&mut apps, &games, &read, &[], true).changed());
    assert!(!sync(&mut apps, &games, &[], &[], false).changed());
    assert_eq!(sync(&mut apps, &games, &read, &[], false).added, 1);
    let original = apps.clone();
    assert!(games[0].matches(&apps[0]));
    assert!(!sync(&mut apps, &games, &read, &[], false).changed());
    assert!(!sync(&mut apps, &[], &[], &[], false).changed());
    assert_eq!(sync(&mut apps, &[], &read, &[], true).removed, 1);
    assert_eq!(sync(&mut apps, &games, &read, &[], false).added, 1);
    assert_eq!(apps, original);
    let dismissed = dismissal_keys(&apps.pop().unwrap());
    assert!(!sync(&mut apps, &games, &read, &dismissed, false).changed());
    apps.push(json!({"name":"Étoile", "playnite-id":"p1", "playnite-plugin-name":"Epic Library"}));
    assert!(!sync(&mut apps, &games, &read, &[], false).changed());
    assert_eq!(apps.len(), 1);
}

#[test]
fn epic_unavailability_cannot_prove_an_uninstall() {
    let settings = Settings::default();
    let mut apps = Vec::new();
    reconcile(&mut apps, &[epic_game()], &settings, &[Source::Epic], &[]);
    for (available, signed_out, error) in [
        (false, false, false),
        (true, true, false),
        (true, false, true),
        (true, false, false),
    ] {
        let discovery = Discovery::scan(&settings, |status, _| {
            status.signed_out = signed_out;
            if error {
                status.errors.push("unreadable manifest".into());
            }
            available
        });
        let read: Vec<_> = discovery
            .sources
            .iter()
            .filter(|s| s.read_for_sync())
            .map(|s| s.source)
            .collect();
        let change = reconcile_with_playnite(&mut apps, &[], &settings, &read, &[], false);
        assert_eq!(
            change.removed,
            usize::from(available && !signed_out && !error)
        );
    }
}

#[test]
fn stale_store_records_keep_only_offline_or_incomplete_installs() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap().join("Game");
    let mut record: Value = serde_json::from_slice(EPIC_ITEM).unwrap();
    record["InstallLocation"] = json!(folder);
    let epic_manifest = |pending| {
        let mut data = record.clone();
        data["bIsIncompleteInstall"] = json!(pending);
        epic(&serde_json::to_vec(&data).unwrap()).unwrap().unwrap()
    };
    let settings = Settings::default();
    for game in [
        epic_manifest(false),
        ubisoft("13504", &folder, "Mirage").unwrap(),
    ] {
        let read = [game.source];
        for playnite in [false, true] {
            std::fs::create_dir(&folder).unwrap();
            let mut apps = vec![];
            let installed = game.clone().installed_with_cover().unwrap();
            assert_eq!(
                reconcile(&mut apps, &[installed], &settings, &read, &[]).added,
                1
            );
            let original = apps.clone();
            std::fs::remove_dir(&folder).unwrap();
            let sync = |apps: &mut Vec<Value>, entry: Option<Game>, automatic| {
                let mut entry = entry;
                let discovery = Discovery::scan(&settings, |status, games| {
                    if status.source == game.source {
                        games.extend(entry.take());
                    }
                    true
                });
                assert!(discovery.games.is_empty());
                let games = discovery.into_sync_games();
                if playnite {
                    reconcile_with_playnite(apps, &games, &settings, &read, &[], automatic)
                } else {
                    reconcile(apps, &games, &settings, &read, &[])
                }
            };
            let offline = game.clone().installed_on(|root| {
                assert!(root == folder || root == folder.ancestors().last().unwrap());
                Err(std::io::ErrorKind::NotFound.into())
            });
            assert!(!sync(&mut vec![], offline.clone(), false).changed());
            assert!(!sync(&mut apps, offline, true).changed());
            if game.source == Source::Epic {
                assert!(
                    !sync(&mut apps, epic_manifest(true).installed_with_cover(), false).changed()
                );
            }
            assert_eq!(apps, original);
            assert_eq!(
                sync(&mut apps, game.clone().installed_with_cover(), false).removed,
                1
            );
            assert!(apps.is_empty());
            let mut gone = original;
            assert_eq!(sync(&mut gone, None, true).removed, 1);
        }
    }
}

#[test]
fn inaccessible_epic_folder_preserves_existing_apps_without_importing() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap().join("Game");
    let mut game = epic_game();
    game.install_dir = folder.to_string_lossy().into_owned();
    let settings = Settings::default();
    let read = [Source::Epic];
    let mut original = vec![];
    reconcile(
        &mut original,
        std::slice::from_ref(&game),
        &settings,
        &read,
        &[],
    );
    assert_eq!(original.len(), 1);
    std::fs::create_dir(&folder).unwrap();
    let recovered = [game.clone().installed_with_cover().unwrap()];
    for error in [
        std::io::ErrorKind::PermissionDenied,
        std::io::ErrorKind::Other,
    ] {
        let blocked = [game
            .clone()
            .installed_on(|path| {
                if path == folder {
                    Err(error.into())
                } else {
                    Ok(true)
                }
            })
            .unwrap()];
        for playnite in [false, true] {
            let sync = |apps: &mut Vec<Value>, games: &[Game]| {
                if playnite {
                    reconcile_with_playnite(apps, games, &settings, &read, &[], false)
                } else {
                    reconcile(apps, games, &settings, &read, &[])
                }
            };
            let mut apps = original.clone();
            assert!(!sync(&mut apps, &blocked).changed());
            assert!(!sync(&mut vec![], &blocked).changed());
            assert!(!sync(&mut apps, &recovered).changed());
            assert_eq!(apps, original);
        }
    }
}

fn epic_transition() -> (Game, Game) {
    let mut record: Value = serde_json::from_slice(EPIC_ITEM).unwrap();
    record["CatalogNamespace"] = json!("ns-1");
    record["CatalogItemId"] = json!("item-2");
    record["AppName"] = json!("LegacyAppName");
    record["MainGameAppName"] = json!("");
    let legacy = epic(&serde_json::to_vec(&record).unwrap())
        .unwrap()
        .unwrap();
    let (mut games, errors) = epic_v2(
        json!({
            "installationId":"V2-1", "complete":true, "dir":r"F:\New\Garden",
            "platform":"Windows", "namespace":"ns-1", "itemId":"item-2",
            "artifactId":"artifact-x", "launchExecutable":"Garden.exe"
        })
        .to_string()
        .as_bytes(),
        |_| "Garden".into(),
    )
    .unwrap();
    assert!(errors.is_empty());
    (legacy, games.pop().unwrap())
}

#[test]
fn late_alias_epic_replacement_repairs_only_the_original_launch_action() {
    let (legacy, current) = epic_transition();
    let read = [Source::Epic];
    let mut moved = current.clone();
    moved.install_dir = r"G:\Moved".into();
    moved.working_dir = moved.install_dir.clone().into();
    let mut settings = Settings::default();
    let mut imported = vec![];
    reconcile_with_playnite(
        &mut imported,
        std::slice::from_ref(&legacy),
        &settings,
        &read,
        &[],
        false,
    );
    for edit in [
        json!({"name":"My title"}),
        json!({"working-dir":"custom"}),
        json!({"image-path":"mine.png","working-dir":"custom"}),
        json!({"image-path":"mine.png"}),
        json!({"cmd":"mine.exe"}),
        json!({"cmd":"mine.exe","image-path":"mine.png","name":"My title"}),
    ] {
        for active in [false, true] {
            for running in [false, true] {
                // The host defers removals while the game runs.
                settings
                    .sources
                    .get_mut(&Source::Epic)
                    .unwrap()
                    .remove_uninstalled = !running;
                let mut apps = imported.clone();
                apps[0]
                    .as_object_mut()
                    .unwrap()
                    .extend(edit.as_object().unwrap().clone());
                let original = apps[0].clone();
                for (enabled, game) in [
                    (active, &current),
                    (active, &moved),
                    (!active, &legacy),
                    (active, &current),
                ] {
                    let pass = |apps: &mut Vec<Value>| {
                        let games = std::slice::from_ref(game);
                        if enabled {
                            reconcile_with_playnite(apps, games, &settings, &read, &[], false)
                        } else {
                            reconcile(apps, games, &settings, &read, &[])
                        }
                    };
                    pass(&mut apps);
                    assert!(!pass(&mut apps).changed());
                    assert_eq!(apps.len(), 1);
                    for key in ["name", "image-path", "uuid", "launcher-id"] {
                        assert_eq!(apps[0][key], original[key]);
                    }
                    if edit.get("cmd").is_some() {
                        assert_eq!(apps[0]["cmd"], "mine.exe");
                        assert_ne!(apps[0]["cmd"], apps[0][LAUNCHER_COMMAND]);
                        for key in ["working-dir", "launcher-install-dir", "launcher-launch"] {
                            assert_eq!(apps[0][key], original[key]);
                        }
                    } else {
                        let (launch, cmd) = game.launch_command().unwrap();
                        assert_eq!(apps[0]["cmd"], cmd, "{edit} active={enabled}");
                        assert_eq!(apps[0][LAUNCHER_COMMAND], cmd);
                        assert_eq!(apps[0]["launcher-launch"], json!(launch));
                        let cwd = edit["working-dir"].as_str().unwrap_or(&game.install_dir);
                        assert_eq!(apps[0]["working-dir"], cwd, "{edit} active={enabled}");
                        assert_eq!(apps[0]["launcher-install-dir"], game.install_dir);
                    }
                }
            }
        }
    }
}

#[test]
fn epic_manifest_transition_keeps_the_tile_and_legacy_dismissal() {
    let settings = Settings::default();
    let read = [Source::Epic];
    let (legacy, current) = epic_transition();
    for playnite in [false, true] {
        let sync = |apps: &mut Vec<Value>, games: &[Game], deleted: &[String]| {
            if playnite {
                reconcile_with_playnite(apps, games, &settings, &read, deleted, false)
            } else {
                reconcile(apps, games, &settings, &read, deleted)
            }
        };
        let mut apps = vec![];
        sync(&mut apps, std::slice::from_ref(&legacy), &[]);
        apps[0]["image-path"] = json!("my-cover.png");
        let original = apps[0].clone();
        let deleted = dismissal_keys(&original);
        for pass in [
            vec![legacy.clone().defer(), current.clone()],
            vec![current.clone()],
        ] {
            let change = sync(&mut apps, &pass, &[]);
            assert_eq!((change.removed, change.added), (0, 0));
            assert_eq!(apps.len(), 1);
            for key in ["name", "uuid", "image-path"] {
                assert_eq!(apps[0][key], original[key]);
            }
            assert!(apps[0]["cmd"].as_str().unwrap().contains("artifact-x"));
            assert!(!sync(&mut vec![], &pass, &deleted).changed());
        }
        let retained = apps.clone();
        let back = std::slice::from_ref(&legacy);
        assert_eq!(sync(&mut apps, back, &[]).updated, 1);
        for key in [
            "cmd",
            "launcher-launch",
            "uuid",
            "launcher-id",
            "image-path",
            "name",
        ] {
            assert_eq!(apps[0][key], original[key]);
        }
        assert!(!sync(&mut apps, back, &[]).changed());
        if !playnite {
            for exclusion in [&legacy.id, &current.id, &current.name] {
                let mut filtered = settings.clone();
                filtered.sources.get_mut(&Source::Epic).unwrap().exclusions =
                    vec![(exclusion.clone(), String::new())];
                let mut other = current.clone();
                other.id = "different:item-2:artifact-x".into();
                other.name = "Other game".into();
                let games = [current.clone(), other.clone()];
                let mut apps = retained.clone();
                assert_eq!(
                    reconcile(&mut apps, &games, &filtered, &read, &[]).removed,
                    1
                );
                assert_eq!(apps.len(), 1);
                assert_eq!(apps[0]["launcher-id"], other.id);
                assert!(!reconcile(&mut apps, &games, &filtered, &read, &[]).changed());
            }
        }
    }
}
#[test]
fn renamed_playnite_epic_keeps_custom_artwork_and_only_matches_a_unique_title() {
    let game = epic_game();
    let settings = Settings::default();
    let mut apps = vec![json!({"name":"My custom game","playnite-name":game.name,
        "playnite-id":"p1","playnite-plugin-name":"Epic Library","image-path":"my.png"})];
    let original = apps.clone();
    let sync = |apps: &mut Vec<Value>, games: &[Game]| {
        reconcile_with_playnite(apps, games, &settings, &[Source::Epic], &[], false)
    };
    assert!(!sync(&mut apps, std::slice::from_ref(&game)).changed());
    assert_eq!(apps, original);
    let mut other = game.clone();
    other.id = "other:item:other".into();
    let mut renamed = other.clone();
    renamed.name = "My custom game".into();
    let mut distinct = original.clone();
    assert_eq!(
        sync(&mut distinct, &[game.clone(), renamed.clone()]).added,
        1
    );
    assert!(!renamed.matches(&distinct[0]));
    assert!(renamed.matches(&distinct[1]));
    assert_eq!(sync(&mut apps, &[game, other]).added, 2);
}

#[test]
fn turning_emulators_and_itch_off_keeps_already_synced_itch_and_rom_games() {
    let on = sync_settings(
        r#"library_local_folders = ["D:\\Games"]
library_auto_sync = true
library_autosync_remove_uninstalled = true
library_emulators_and_itch_enabled = true
"#,
    );
    let off = sync_settings(
        r#"library_local_folders = ["D:\\Games"]
library_auto_sync = true
library_autosync_remove_uninstalled = true
library_emulators_and_itch_enabled = false
"#,
    );
    let itch_game = Game::new(
        Source::Local,
        "itch:cave-1".into(),
        "Star Drifter".into(),
        Path::new(r"D:\itch\star-drifter"),
        Some(Launch::Uri {
            uri: "itch://install?game_id=1&launch".into(),
        }),
    );
    let rom_game = Game::new(
        Source::Emulator,
        "rom:/roms/snes/chrono.sfc".into(),
        "Chrono Sample".into(),
        Path::new(""),
        Some(Launch::Program {
            program: "/usr/bin/retroarch".into(),
            arguments: String::new(),
        }),
    );
    let mut apps = Vec::new();
    let added = reconcile(&mut apps, &[itch_game, rom_game], &on, &Source::ALL, &[]);
    assert_eq!(added.added, 2);
    assert_eq!(apps.len(), 2);

    // Turning the switch off omits both from the scan, yet neither may be removed.
    let kept = reconcile(&mut apps, &[], &off, &Source::ALL, &[]);
    assert_eq!(kept.removed, 0, "{kept:?} {apps:?}");
    assert_eq!(apps.len(), 2);
}
