//! Tests for Steam VDF/appinfo parsing, artwork, launch resolution, and library discovery.
use super::super::launch::library_folder;
use super::super::*;
use super::*;

#[test]
fn newer_apps_find_their_portrait_in_the_hashed_folder_and_on_the_cdn() {
    let root = crate::test_temp_dir().join(format!("rubylight-steam-art-{}", std::process::id()));
    let hash = "0123456789abcdef0123456789abcdef01234567";
    let folder = root
        .join("appcache")
        .join("librarycache")
        .join("2050650")
        .join(hash);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("library_600x900.jpg"), b"jpg").unwrap();
    let (portrait, _, _) = artwork(2050650, &root, &[]);
    let portrait = portrait.unwrap();
    assert_eq!(portrait, folder.join("library_600x900.jpg"));
    assert_eq!(
        hashed_store_portrait_url(2050650, &portrait).as_deref(),
        Some(
            "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/2050650/0123456789abcdef0123456789abcdef01234567/library_600x900_2x.jpg"
        )
    );
    let capsule = folder.join("library_capsule.png");
    assert!(
        hashed_store_portrait_url(7, &capsule)
            .unwrap()
            .ends_with(&format!("/7/{hash}/library_capsule_2x.jpg"))
    );
    // Not a content hash, or not a portrait: keep to the fixed path.
    assert_eq!(
        hashed_store_portrait_url(7, Path::new("cache/7/library_600x900.jpg")),
        None
    );
    assert_eq!(
        hashed_store_portrait_url(7, &folder.join("library_header.jpg")),
        None
    );
    assert_eq!(
        hashed_store_portrait_url(
            7,
            &folder
                .with_file_name("ABCDEF0123456789ABCDEF0123456789ABCDEF01")
                .join("library_600x900.jpg")
        ),
        None
    );
    let _ = std::fs::remove_dir_all(&root);
}
#[test]
fn text_vdf_reads_library_folders_and_manifests() {
    let folders = Vdf::parse(
        r#""libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"apps" { "228980" "1" }
	}
	// a comment
	"1" { "path" "D:\\SteamLibrary" }
	}
}"#,
    );
    let paths: Vec<_> = folders
        .get("libraryfolders")
        .unwrap()
        .entries()
        .iter()
        .filter_map(|(_, f)| f.get("path").and_then(Vdf::text))
        .collect();
    assert_eq!(
        paths,
        ["C:\\Program Files (x86)\\Steam", "D:\\SteamLibrary"]
    );
    let manifest = Vdf::parse(
        "\"AppState\" { \"appid\" \"570\" \"name\" \"Dota 2\" \"installdir\" \"dota 2 beta\" }",
    );
    assert_eq!(
        manifest.at(&["AppState", "appid"]).and_then(Vdf::number),
        Some(570)
    );
    assert_eq!(
        manifest.at(&["appstate", "NAME"]).and_then(Vdf::text),
        Some("Dota 2")
    );
}
#[test]
fn objects_nested_without_end_stop_the_parsers_rather_than_the_host() {
    // Both parsers recurse once per object.
    let deep = "a{".repeat(200_000);
    let parsed = Vdf::parse(&format!("\"first\" \"kept\" {deep}"));
    assert_eq!(parsed.at(&["first"]).and_then(Vdf::text), Some("kept"));
    let (mut at, mut depth) = (&parsed, 0);
    while let Some(inner) = at.get("a") {
        at = inner;
        depth += 1;
    }
    assert_eq!(depth, 64);
    // The older format: a string after each kind byte names the key.
    let kv = [0x00, b'a', 0x00].repeat(200_000);
    let mut data = 0x0756_4428u32.to_le_bytes().to_vec();
    data.extend(1u32.to_le_bytes());
    data.extend(binary_entry(70, &kv));
    data.extend(0u32.to_le_bytes());
    assert!(appinfo(&data, &BTreeSet::from([70])).is_empty());
}
#[test]
fn binary_appinfo_gives_names_and_types() {
    // Format 29: keys are indices into a string table.
    let keys = ["appinfo", "common", "name", "type"];
    let mut kv = vec![0x00];
    kv.extend(0u32.to_le_bytes());
    kv.push(0x00);
    kv.extend(1u32.to_le_bytes());
    kv.push(0x01);
    kv.extend(2u32.to_le_bytes());
    kv.extend(b"Half-Life\0");
    kv.push(0x01);
    kv.extend(3u32.to_le_bytes());
    kv.extend(b"Game\0");
    kv.extend([0x08, 0x08, 0x08]);
    let mut data = 0x0756_4429u32.to_le_bytes().to_vec();
    data.extend(1u32.to_le_bytes());
    data.extend([0; 8]);
    data.extend(binary_entry(70, &kv));
    data.extend(binary_entry(80, &kv));
    data.extend(0u32.to_le_bytes());
    let table = data.len() as u64;
    data[8..16].copy_from_slice(&table.to_le_bytes());
    data.extend((keys.len() as u32).to_le_bytes());
    for key in keys {
        data.extend(key.as_bytes());
        data.push(0);
    }
    let found = appinfo(&data, &BTreeSet::from([70]));
    assert_eq!(found.len(), 1);
    assert_eq!(found[&70], ("Half-Life".into(), "Game".into()));
    assert!(appinfo(&data[..40], &BTreeSet::from([70])).is_empty());

    // Early break: once every wanted app is decoded, trailing corrupt entries are not read.
    let mut early = data.clone();
    let second_entry_size = 16 + 8 + 60 + kv.len() + 4;
    early[second_entry_size..second_entry_size + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        appinfo(&early, &BTreeSet::from([70])),
        BTreeMap::from([(70, ("Half-Life".into(), "Game".into()))])
    );

    // Empty wanted returns immediately without touching malformed string tables.
    let mut bad_table = 0x0756_4429u32.to_le_bytes().to_vec();
    bad_table.extend(1u32.to_le_bytes());
    bad_table.extend(u64::MAX.to_le_bytes());
    assert!(appinfo(&bad_table, &BTreeSet::new()).is_empty());
    // Overflowing table offset or huge string-table count must not panic or over-allocate.
    assert!(appinfo(&bad_table, &BTreeSet::from([70])).is_empty());
    let mut huge_count = 0x0756_4429u32.to_le_bytes().to_vec();
    huge_count.extend(1u32.to_le_bytes());
    huge_count.extend(16u64.to_le_bytes());
    huge_count.extend(u32::MAX.to_le_bytes());
    assert!(appinfo(&huge_count, &BTreeSet::from([70])).is_empty());
}
#[test]
fn the_app_cache_is_read_again_only_when_it_changed() {
    let steam = steam_with_appinfo(&[], &[text("name", "Black Flag"), text("type", "Game")]);
    let path = steam.path().join("appcache").join("appinfo.vdf");
    let wanted = BTreeSet::from([242050]);
    let name = |found: Option<AppNames>| found.map(|found| found[&242050].0.clone());
    assert_eq!(name(app_names(&path, &wanted)), Some("Black Flag".into()));
    // Same size and time: the answer is the remembered one, whatever the bytes say now.
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let data = std::fs::read(&path).unwrap();
    let at = data.windows(5).position(|w| w == b"Black").unwrap();
    let mut renamed = data.clone();
    renamed[at..at + 5].copy_from_slice(b"White");
    std::fs::write(&path, &renamed).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(modified).unwrap();
    drop(file);
    assert_eq!(name(app_names(&path, &wanted)), Some("Black Flag".into()));
    // A new time reads the file again, as do other apps asked for.
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(modified + std::time::Duration::from_secs(2))
        .unwrap();
    drop(file);
    assert_eq!(name(app_names(&path, &wanted)), Some("White Flag".into()));
    assert_eq!(
        app_names(&path, &BTreeSet::from([70])),
        Some(AppNames::new())
    );
    std::fs::remove_file(&path).unwrap();
    assert_eq!(app_names(&path, &wanted), None);
}
#[test]
fn a_steam_game_starts_the_exe_of_its_windows_launch_option() {
    let steam = steam_with_launch_options(&[
        option("0", "AC4BFSP.app", "default", &[("oslist", "macos")]),
        option("1", "bin32\\AC4BFSP.exe", "default", &[("osarch", "32")]),
        option("2", "Launcher.exe", "option1", &[]),
        option(
            "3",
            "beta\\AC4BFSP.exe",
            "default",
            &[("betakey", "public_test")],
        ),
        option(
            "4",
            "bin/AC4BFSP.exe",
            "default",
            &[("oslist", "windows"), ("osarch", "64")],
        ),
    ]);
    let roots = [steam.path().to_path_buf()];
    let game = steam
        .path()
        .join("steamapps")
        .join("common")
        .join("Black Flag");
    assert_eq!(
        game_executable(242050, &roots).unwrap(),
        Launch {
            exe: game.join("bin").join("AC4BFSP.exe"),
            install_dir: game.clone(),
            arguments: String::new(),
            vac: false,
        }
    );
    assert_eq!(
        game_executable(7, &roots).unwrap_err(),
        "Steam app 7 is not installed"
    );
}
#[test]
fn the_manifest_must_install_the_requested_game() {
    let steam = steam_with_launch_options(&[option("0", r"bin\AC4BFSP.exe", "default", &[])]);
    let path = steam.path().join("steamapps/appmanifest_242050.acf");
    let wrong = std::fs::read_to_string(&path)
        .unwrap()
        .replace("242050", "7");
    std::fs::write(path, wrong).unwrap();
    assert!(game_executable(242050, &[steam.path().to_path_buf()]).is_err());
}
#[test]
fn a_steam_launch_options_arguments_come_with_its_exe() {
    // Portal starts hl2.exe -game portal: without them it is Half-Life 2.
    let mut launch = option("0", r"bin\AC4BFSP.exe", "default", &[]);
    let end = launch.len() - 1;
    launch.splice(end..end, text("arguments", " -game portal "));
    let steam = steam_with_launch_options(&[launch]);
    let found = game_executable(242050, &[steam.path().to_path_buf()]).unwrap();
    assert_eq!(found.arguments, "-game portal");
}
#[test]
fn a_steam_game_with_valve_anti_cheat_says_so() {
    let launch = option("0", r"bin\AC4BFSP.exe", "default", &[]);
    let vac = steam_with_appinfo(
        std::slice::from_ref(&launch),
        &[object(
            "category",
            &[text("category_2", "1"), text("category_8", "1")],
        )],
    );
    assert!(
        game_executable(242050, &[vac.path().to_path_buf()])
            .unwrap()
            .vac
    );
    let other = steam_with_appinfo(&[launch], &[object("category", &[text("category_2", "1")])]);
    assert!(
        !game_executable(242050, &[other.path().to_path_buf()])
            .unwrap()
            .vac
    );
}
/// A link's app and an .exe in a Steam library both answer with their
/// app's flag; a plain folder has none, and a cache that can't say is
/// an error.
#[test]
fn valve_anti_cheat_is_read_for_a_link_and_for_an_exe_in_a_library() {
    let launch = option("0", r"bin\AC4BFSP.exe", "default", &[]);
    let category = |flag| object("category", &[text("category_8", flag)]);
    let vac = steam_with_appinfo(std::slice::from_ref(&launch), &[category("1")]);
    let clean = steam_with_appinfo(&[launch], &[category("0")]);
    let exe = |steam: &tempfile::TempDir| {
        steam
            .path()
            .join("steamapps/common/Black Flag/bin/AC4BFSP.exe")
    };
    for (steam, listed) in [(&vac, true), (&clean, false)] {
        let roots = [steam.path().to_path_buf()];
        let plain = steam.path().join("Games/Game.exe");
        assert_eq!(
            valve_anti_cheat(Some(242050), &plain, "", &roots),
            Ok(listed)
        );
        assert_eq!(valve_anti_cheat(None, &exe(steam), "", &roots), Ok(listed));
        assert_eq!(valve_anti_cheat(None, &plain, "", &roots), Ok(false));
    }
    assert_eq!(
        valve_anti_cheat(Some(7), &exe(&vac), "", &[vac.path().to_path_buf()]),
        Err("Steam's app cache does not list app 7: start it once in Steam".into())
    );
}
#[test]
fn an_exe_started_directly_in_a_steam_library_is_its_apps() {
    let launch = option("0", r"bin\AC4BFSP.exe", "default", &[]);
    let steam = steam_with_appinfo(
        std::slice::from_ref(&launch),
        &[object("category", &[text("category_8", "1")])],
    );
    let roots = [steam.path().to_path_buf()];
    let common = steam.path().join("steamapps").join("common");
    // The folder in another case than the manifest's.
    let exe = common.join("BLACK FLAG").join("bin").join("AC4BFSP.exe");
    assert_eq!(
        library_app(&exe, "", &roots).unwrap(),
        Some(LibraryApp {
            appid: 242050,
            install_dir: common.join("Black Flag"),
            vac: true,
        })
    );
    let other = steam_with_appinfo(&[launch], &[]);
    let exe = other.path().join("steamapps/common/Black Flag/AC4BFSP.exe");
    let others = [other.path().to_path_buf()];
    let found = library_app(&exe, "", &others).unwrap();
    assert!(!found.unwrap().vac);
    // A missing app cache file is distinguished from a valid cache that omits the app.
    std::fs::remove_file(other.path().join("appcache/appinfo.vdf")).unwrap();
    let missing_err = library_app(&exe, "", &others).unwrap_err();
    assert!(
        missing_err.contains("Steam's app cache is missing in"),
        "{missing_err}"
    );
    let mut wrong_app = 0x0756_4428u32.to_le_bytes().to_vec();
    wrong_app.extend(1u32.to_le_bytes());
    wrong_app.extend(binary_entry(70, &[]));
    wrong_app.extend(0u32.to_le_bytes());
    std::fs::write(other.path().join("appcache/appinfo.vdf"), wrong_app).unwrap();
    assert_eq!(
        library_app(&exe, "", &others).unwrap_err(),
        "Steam's app cache does not list app 242050: start it once in Steam"
    );
    // An .exe right in `common`, or none in a library: no Steam app.
    for exe in [
        common.join("Black Flag.exe"),
        steam.path().join("Black Flag").join("AC4BFSP.exe"),
    ] {
        assert_eq!(
            library_app(&exe, "", &roots).unwrap(),
            None,
            "{}",
            exe.display()
        );
    }
    // A folder in a listed library that no manifest names is refused.
    std::fs::create_dir_all(common.join("Mod")).unwrap();
    let error = library_app(&common.join("Mod/Mod.exe"), "", &roots).unwrap_err();
    assert!(
        error.ends_with("but no Steam app there installs to Mod: verify the game's files in Steam"),
        "{error}"
    );
}
#[test]
fn a_steam_apps_files_in_a_library_no_steam_lists_are_refused() {
    let launch = option("0", r"bin\AC4BFSP.exe", "default", &[]);
    let steam = steam_with_appinfo(&[launch], &[object("category", &[text("category_8", "1")])]);
    let exe = steam
        .path()
        .join("steamapps/common/Black Flag/bin/AC4BFSP.exe");
    // Its manifest names the folder, but no Steam is found: the Valve
    // Anti-Cheat flag can't be read, so it never streams as a plain .exe.
    let error = library_app(&exe, "", &[]).unwrap_err();
    assert!(
        error.contains(
            "is Steam app 242050's, but no Steam installation on this PC lists its library"
        ),
        "{error}"
    );
    // Nor beside a Steam installation that doesn't list it.
    let installed = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(installed.path().join("steamapps")).unwrap();
    assert!(library_app(&exe, "", &[installed.path().to_path_buf()]).is_err());
    // A `steamapps` no installation lists and no manifest names the
    // folder of is a plain folder.
    let plain = tempfile::tempdir().unwrap();
    let game = plain.path().join("steamapps/common/Puzzle");
    std::fs::create_dir_all(&game).unwrap();
    assert_eq!(
        library_app(&game.join("Puzzle.exe"), "", &[]).unwrap(),
        None
    );
}
#[cfg(windows)]
#[test]
fn a_library_spelled_another_way_is_the_one_steam_lists() {
    let launch = option("0", r"bin\AC4BFSP.exe", "default", &[]);
    let steam = steam_with_launch_options(&[launch]);
    let links = tempfile::tempdir().unwrap();
    let link = links.path().join("Link");
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&link)
        .arg(steam.path())
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let exe = link.join("steamapps/common/Black Flag/bin/AC4BFSP.exe");
    let found = library_app(&exe, "", &[steam.path().to_path_buf()]).unwrap();
    assert_eq!(found.unwrap().appid, 242050);
    std::fs::remove_dir(&link).unwrap();
}
/// A Steam folder with apps that all install to `Half-Life 2`, each with
/// its type, launch options (executable, arguments) and VAC flag.
/// An app: its id, type, launch options (executable, arguments) and
/// whether Steam lists Valve Anti-Cheat for it.
type TestApp<'a> = (u32, &'a str, &'a [(&'a str, &'a str)], bool);
fn half_life_2(apps: &[TestApp]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let steamapps = root.path().join("steamapps");
    std::fs::create_dir_all(steamapps.join("common/Half-Life 2")).unwrap();
    let mut data = 0x0756_4428u32.to_le_bytes().to_vec();
    data.extend(1u32.to_le_bytes());
    for (appid, kind, options, vac) in apps {
        std::fs::write(
            steamapps.join(format!("appmanifest_{appid}.acf")),
            format!("\"AppState\" {{ \"appid\" \"{appid}\" \"installdir\" \"Half-Life 2\" }}"),
        )
        .unwrap();
        let mut common = vec![text("type", kind)];
        if *vac {
            common.push(object("category", &[text("category_8", "1")]));
        }
        let options: Vec<Vec<u8>> = options
            .iter()
            .enumerate()
            .map(|(at, (exe, arguments))| {
                object(
                    &at.to_string(),
                    &[
                        text("executable", exe),
                        text("arguments", arguments),
                        text("type", "default"),
                    ],
                )
            })
            .collect();
        let mut kv = object(
            "appinfo",
            &[
                object("common", &common),
                object("config", &[object("launch", &options)]),
            ],
        );
        kv.extend([0x08, 0x08]);
        data.extend(binary_entry(*appid, &kv));
    }
    data.extend(0u32.to_le_bytes());
    std::fs::create_dir_all(root.path().join("appcache")).unwrap();
    std::fs::write(root.path().join("appcache/appinfo.vdf"), data).unwrap();
    root
}
#[test]
fn half_life_2_and_its_episodes_in_one_folder_are_told_apart() {
    let steam = half_life_2(&[
        (220, "Game", &[("hl2.exe", "")], false),
        (340, "Game", &[("hl2.exe", "-game lostcoast")], false),
        (380, "Game", &[("hl2.exe", "-game episodic")], false),
        (420, "Game", &[("hl2.exe", "-game ep2")], false),
        (218, "Tool", &[("hl2.exe", "")], false),
    ]);
    let roots = [steam.path().to_path_buf()];
    let exe = steam.path().join("steamapps/common/Half-Life 2/hl2.exe");
    let app = |arguments: &str| library_app(&exe, arguments, &roots).unwrap().unwrap();
    assert_eq!(app("").appid, 220);
    assert_eq!(app("-novid").appid, 220);
    assert_eq!(app("-game episodic -novid").appid, 380);
    assert_eq!(app("-GAME ep2").appid, 420);
    // Apps that can't be told apart: the lowest stands for them, with
    // Valve Anti-Cheat when any has it.
    let steam = half_life_2(&[
        (220, "Game", &[("hl2.exe", "")], false),
        (221, "Game", &[(r".\hl2.exe", "")], true),
    ]);
    let exe = steam.path().join("steamapps/common/Half-Life 2/hl2.exe");
    let found = library_app(&exe, "", &[steam.path().to_path_buf()])
        .unwrap()
        .unwrap();
    assert_eq!((found.appid, found.vac), (220, true));
    // Several apps there and none starts the .exe: refused.
    let other = steam.path().join("steamapps/common/Half-Life 2/other.exe");
    assert_eq!(
        library_app(&other, "", &[steam.path().to_path_buf()]).unwrap_err(),
        "Steam apps 220, 221 install to Half-Life 2, and none of them starts other.exe: start the game from its Steam link"
    );
}
#[test]
fn valve_anti_cheat_of_any_app_starting_the_exe_is_never_narrowed_away() {
    // The .exe loads Counter-Strike's game with `-game cstrike`, whichever
    // app id stands for it.
    let steam = half_life_2(&[
        (70, "Game", &[("hl.exe", "")], false),
        (10, "Game", &[("hl.exe", "-game cstrike")], true),
        (90, "Game", &[("other.exe", "")], true),
    ]);
    let roots = [steam.path().to_path_buf()];
    let exe = steam.path().join("steamapps/common/Half-Life 2/hl.exe");
    let app = |arguments: &str| {
        let found = library_app(&exe, arguments, &roots).unwrap().unwrap();
        (found.appid, found.vac)
    };
    // Quoted, the argument still names the anti-cheat app.
    assert_eq!(app(r#"-game "cstrike""#), (10, true));
    // The argument match drops it, and its anti-cheat stays.
    assert_eq!(app("-novid"), (70, true));
    // The type filter drops it, and its anti-cheat stays.
    let steam = half_life_2(&[
        (70, "Game", &[("hl.exe", "")], false),
        (80, "Tool", &[("hl.exe", "")], true),
    ]);
    let found = library_app(&exe_in(&steam, "hl.exe"), "", &[steam.path().to_path_buf()])
        .unwrap()
        .unwrap();
    assert_eq!((found.appid, found.vac), (70, true));
    // An app that starts another .exe in the folder says nothing about
    // this one.
    let steam = half_life_2(&[
        (70, "Game", &[("hl.exe", "")], false),
        (90, "Game", &[("other.exe", "")], true),
    ]);
    let found = library_app(&exe_in(&steam, "hl.exe"), "", &[steam.path().to_path_buf()])
        .unwrap()
        .unwrap();
    assert_eq!((found.appid, found.vac), (70, false));
}
fn exe_in(steam: &tempfile::TempDir, name: &str) -> PathBuf {
    steam.path().join("steamapps/common/Half-Life 2").join(name)
}
#[test]
fn a_library_folder_is_read_from_the_exes_path_on_this_pc_only() {
    let found = |exe: &str| library_folder(Path::new(exe));
    assert_eq!(
        found(r"\\?\D:\SteamLibrary\SteamApps\Common\Game\bin\g.exe"),
        Some((
            PathBuf::from(r"D:\SteamLibrary\SteamApps"),
            "Game".into(),
            r"bin\g.exe".into()
        ))
    );
    assert_eq!(
        found("D:/Steam/steamapps/common/Game/g.exe"),
        Some((
            PathBuf::from(r"D:\Steam\steamapps"),
            "Game".into(),
            "g.exe".into()
        ))
    );
    for exe in [
        r"\\nas\games\steamapps\common\Game\g.exe",
        r"\\?\UNC\nas\games\steamapps\common\Game\g.exe",
        r"\\?\GLOBALROOT\Device\Mup\nas\steamapps\common\Game\g.exe",
        r"\\.\pipe\steamapps\common\Game\g.exe",
        r"D:\Steam\steamapps\common\Game.exe",
        r"D:\Steam\steamapps\common\Game\..\..\..\Other\g.exe",
        r"D:\Games\Game\g.exe",
    ] {
        assert_eq!(found(exe), None, "{exe}");
    }
}
#[test]
fn a_library_on_a_network_share_is_never_opened() {
    let steam = tempfile::tempdir().unwrap();
    let apps = steam.path().join("steamapps");
    std::fs::create_dir_all(&apps).unwrap();
    // A library only a share path reaches, and one on a drive.
    let reached = tempfile::tempdir().unwrap();
    let reached_apps = reached.path().join("steamapps");
    std::fs::create_dir_all(reached_apps.join("common").join("Portal 2")).unwrap();
    std::fs::write(
        reached_apps.join("appmanifest_620.acf"),
        "\"AppState\" { \"appid\" \"620\" \"name\" \"Portal 2\" \"installdir\" \"Portal 2\" }",
    )
    .unwrap();
    let local = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(local.path().join("steamapps")).unwrap();
    let globalroot = format!(r"\\?\GLOBALROOT\GLOBAL??\{}", reached.path().display());
    // NT's namespace, which Windows resolves as well.
    let nt = format!(r"\??\{}", reached.path().display());
    if cfg!(windows) {
        // The paths reach the library: skipping them is what keeps it out.
        assert!(steamapps(Path::new(&globalroot)).is_some());
        assert!(steamapps(Path::new(&nt)).is_some());
    }
    let listed = [
        r"\\nas\games".to_string(),
        r"\\?\UNC\nas\games".into(),
        r"\\.\UNC\nas\games".into(),
        r"\??\UNC\nas\games".into(),
        globalroot,
        nt,
        local.path().display().to_string(),
    ];
    let folders: String = listed
        .iter()
        .enumerate()
        .map(|(at, path)| {
            format!(
                "\"{at}\" {{ \"path\" \"{}\" }}\n",
                path.replace('\\', "\\\\")
            )
        })
        .collect();
    std::fs::write(
        apps.join("libraryfolders.vdf"),
        format!("\"libraryfolders\" {{\n{folders}}}"),
    )
    .unwrap();
    let roots = [steam.path().to_path_buf()];
    assert_eq!(libraries(&roots), [apps, local.path().join("steamapps")]);
    assert_eq!(
        game_executable(620, &roots).unwrap_err(),
        "Steam app 620 is not installed"
    );
    assert!(discover(&roots).is_empty());
    // A Steam folder on a share is no root either.
    assert!(libraries(&[PathBuf::from(r"\\nas\Steam")]).is_empty());
}
#[test]
fn a_library_folder_that_appears_later_is_listed_with_the_vdf_unchanged() {
    let steam = tempfile::tempdir().unwrap();
    let apps = steam.path().join("steamapps");
    std::fs::create_dir_all(&apps).unwrap();
    // A library on a drive that is not there yet.
    let later = tempfile::tempdir().unwrap();
    let missing = later.path().join("Games");
    std::fs::write(
        apps.join("libraryfolders.vdf"),
        format!(
            "\"libraryfolders\" {{\n\"0\" {{ \"path\" \"{}\" }}\n}}",
            missing.display().to_string().replace('\\', "\\\\")
        ),
    )
    .unwrap();
    let roots = [steam.path().to_path_buf()];
    assert_eq!(libraries(&roots), std::slice::from_ref(&apps));
    // The drive appears; the file is not rewritten.
    std::fs::create_dir_all(missing.join("steamapps")).unwrap();
    assert_eq!(libraries(&roots), [apps, missing.join("steamapps")]);
}
#[test]
fn a_steam_launch_option_outside_its_folder_or_missing_is_refused() {
    let steam = steam_with_launch_options(&[option("0", "..\\Other\\Other.exe", "", &[])]);
    let roots = [steam.path().to_path_buf()];
    let error = game_executable(242050, &roots).unwrap_err();
    assert!(error.contains("outside its folder"), "{error}");
    let steam = steam_with_launch_options(&[option("0", "Gone.exe", "", &[])]);
    let error = game_executable(242050, &[steam.path().to_path_buf()]).unwrap_err();
    assert!(error.contains("Gone.exe is missing"), "{error}");
    let steam = steam_with_launch_options(&[option("0", "run.sh", "", &[])]);
    let error = game_executable(242050, &[steam.path().to_path_buf()]).unwrap_err();
    assert!(
        error.contains("no launch option that starts an .exe"),
        "{error}"
    );
    // Names and types still read from the same cache.
    let data = std::fs::read(steam.path().join("appcache").join("appinfo.vdf")).unwrap();
    assert_eq!(
        appinfo(&data, &BTreeSet::from([242050]))[&242050],
        (String::new(), String::new())
    );
}

#[test]
fn steam_rejects_escaped_or_remote_installdir_and_preserves_unreadable_library_apps() {
    let steam = tempfile::tempdir().unwrap();
    let apps = steam.path().join("steamapps");
    let outside = tempfile::tempdir().unwrap();
    let escaped_dir = outside.path().join("Secret");
    std::fs::create_dir_all(apps.join("common").join("ValidGame")).unwrap();
    std::fs::create_dir_all(&escaped_dir).unwrap();
    for (id, name, dir) in [
        (100, "UNC", r"\\attacker\share"),
        (101, "Traversal", r"..\..\Outside"),
        (102, "Drive", r"D:\Other"),
        (103, "ValidGame", "ValidGame"),
    ] {
        std::fs::write(
            apps.join(format!("appmanifest_{id}.acf")),
            format!(
                "\"AppState\" {{ \"appid\" \"{id}\" \"name\" \"{name}\" \"installdir\" \"{dir}\" }}"
            ),
        )
        .unwrap();
    }
    // Unreadable/oversized manifest marks discovery incomplete and preserves appid 104.
    std::fs::write(
        apps.join("appmanifest_104.acf"),
        vec![b' '; (MAX_STEAM_TEXT as usize) + 64],
    )
    .unwrap();
    let discovery = discover_checked(&[steam.path().to_path_buf()]);
    let ids: Vec<u32> = discovery.games.iter().map(|g| g.appid).collect();
    assert_eq!(ids, [103]);
    assert!(discovery.incomplete);
    assert!(discovery.unreadable_apps.contains(&104));
    assert!(discovery.unreadable_libraries.contains(&apps));

    // Lexical dotdot resolving back inside ValidGame still finds ValidGame cleanly.
    let linked_install = apps.join("common").join("ValidGame").join("sub");
    std::fs::create_dir_all(&linked_install).unwrap();
    let exe = apps.join("common").join("ValidGame").join("game.exe");
    std::fs::write(&exe, b"").unwrap();
    assert_eq!(
        super::super::launch::library_folder(&linked_install.join("..").join("game.exe"))
            .map(|(lib, game, rel)| (same_path(&lib, &apps), game, rel)),
        Some((true, "ValidGame".into(), "game.exe".into()))
    );
}

fn intern_v42_key(keys: &mut Vec<String>, key: &str) -> u32 {
    if let Some(pos) = keys.iter().position(|existing| existing == key) {
        return pos as u32;
    }
    keys.push(key.to_owned());
    (keys.len() - 1) as u32
}

fn v42_object(keys: &mut Vec<String>, key: &str, children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0x00];
    out.extend(intern_v42_key(keys, key).to_le_bytes());
    for child in children {
        out.extend(child);
    }
    out.push(0x08);
    out
}

fn v42_text(keys: &mut Vec<String>, key: &str, value: &str) -> Vec<u8> {
    let mut out = vec![0x01];
    out.extend(intern_v42_key(keys, key).to_le_bytes());
    out.extend(value.as_bytes());
    out.push(0);
    out
}

fn v42_launch_option(
    keys: &mut Vec<String>,
    id: &str,
    exe: &str,
    args: &str,
    kind: &str,
    config: &[(&str, &str)],
) -> Vec<u8> {
    let mut fields = vec![
        v42_text(keys, "executable", exe),
        v42_text(keys, "arguments", args),
    ];
    if !kind.is_empty() {
        fields.push(v42_text(keys, "type", kind));
    }
    let cfg: Vec<Vec<u8>> = config.iter().map(|(k, v)| v42_text(keys, k, v)).collect();
    fields.push(v42_object(keys, "config", &cfg));
    v42_object(keys, id, &fields)
}

fn v42_app_record(
    keys: &mut Vec<String>,
    name: &str,
    app_type: &str,
    vac: bool,
    launch_options: Vec<Vec<u8>>,
) -> Vec<u8> {
    let mut common = vec![
        v42_text(keys, "name", name),
        v42_text(keys, "type", app_type),
    ];
    if vac {
        let cat = v42_text(keys, "category_8", "1");
        common.push(v42_object(keys, "category", &[cat]));
    }
    let common_obj = v42_object(keys, "common", &common);
    let launch_obj = v42_object(keys, "launch", &launch_options);
    let config_obj = v42_object(keys, "config", &[launch_obj]);
    let mut root = v42_object(keys, "appinfo", &[common_obj, config_obj]);
    root.push(0x08);
    root
}

fn build_appinfo_v42_shard(shard_index: u8, keys: &[String], apps: &[(u32, &[u8])]) -> Vec<u8> {
    let entries: Vec<(u32, u32, &[u8])> = apps.iter().map(|&(id, vdf)| (id, 64, vdf)).collect();
    build_appinfo_v42_shard_with_summaries(shard_index, keys, &entries)
}

fn build_appinfo_v42_shard_with_summaries(
    shard_index: u8,
    keys: &[String],
    apps: &[(u32, u32, &[u8])],
) -> Vec<u8> {
    let mut index = Vec::new();
    let mut data_section = Vec::new();
    for &(appid, summary_size, vdf_bytes) in apps {
        let offset = data_section.len() as u32;
        let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, vdf_bytes);
        data_section.extend_from_slice(digest.as_ref());
        data_section.extend_from_slice(vdf_bytes);
        let size = (20 + vdf_bytes.len()) as u32;
        index.extend(appid.to_le_bytes());
        index.extend(offset.to_le_bytes());
        index.extend(size.to_le_bytes());
        index.extend(summary_size.to_le_bytes());
        index.resize(index.len() + summary_size as usize, 0);
    }
    let mut string_table = Vec::new();
    for key in keys {
        string_table.extend(key.as_bytes());
        string_table.push(0);
    }
    let mut shard = Vec::with_capacity(44 + index.len() + string_table.len() + data_section.len());
    shard.extend(0x0756_442au32.to_le_bytes());
    shard.extend(1u32.to_le_bytes());
    shard.extend(u32::from(shard_index).to_le_bytes());
    shard.extend(super::super::vdf::APPINFO_SHARD_COUNT.to_le_bytes());
    shard.extend((apps.len() as u32).to_le_bytes());
    shard.extend((index.len() as u32).to_le_bytes());
    shard.extend((keys.len() as u32).to_le_bytes());
    shard.extend((string_table.len() as u32).to_le_bytes());
    shard.extend((data_section.len() as u32).to_le_bytes());
    shard.extend([0u8; 8]);
    shard.extend(index);
    shard.extend(string_table);
    shard.extend(data_section);
    shard
}

fn write_v42_shard(root: &Path, shard_index: u8, bytes: &[u8]) -> PathBuf {
    let dir = root.join("appcache").join("appinfo");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("appinfo_{shard_index:02x}.vdf"));
    std::fs::write(&path, bytes).unwrap();
    path
}

fn install_synthetic_game(
    steamapps: &Path,
    appid: u32,
    name: &str,
    dir: &str,
    rel_exe: &str,
) -> PathBuf {
    let game_dir = steamapps.join("common").join(dir);
    let exe_path = game_dir.join(rel_exe);
    std::fs::create_dir_all(exe_path.parent().unwrap()).unwrap();
    std::fs::write(&exe_path, b"MZ").unwrap();
    std::fs::write(
        steamapps.join(format!("appmanifest_{appid}.acf")),
        format!(
            "\"AppState\" {{ \"appid\" \"{appid}\" \"name\" \"{name}\" \"installdir\" \"{dir}\" }}"
        ),
    )
    .unwrap();
    exe_path
}

#[test]
fn hogwarts_legacy_990080_resolves_from_sharded_v42_cache_for_uri_direct_exe_and_discovery() {
    assert_eq!(appinfo_shard(990080), 0x04);
    assert_eq!(appinfo_shard_file_name(990080), "appinfo_04.vdf");

    let root = tempfile::tempdir().unwrap();
    let steamapps = root.path().join("steamapps");
    let root_exe = install_synthetic_game(
        &steamapps,
        990080,
        "Hogwarts Legacy",
        "Hogwarts Legacy",
        "HogwartsLegacy.exe",
    );
    let direct_exe = root_exe
        .parent()
        .unwrap()
        .join("Phoenix")
        .join("Binaries")
        .join("Win64")
        .join("HogwartsLegacy.exe");
    std::fs::create_dir_all(direct_exe.parent().unwrap()).unwrap();
    std::fs::write(&direct_exe, b"MZ").unwrap();

    let mut keys = Vec::new();
    let beta = v42_launch_option(
        &mut keys,
        "0",
        "Phoenix-Win64-Test.exe",
        "-SaveToUserDir",
        "option1",
        &[
            ("oslist", "windows"),
            ("osarch", "64"),
            ("BetaKey", "development"),
        ],
    );
    let default = v42_launch_option(
        &mut keys,
        "13",
        "HogwartsLegacy.exe",
        "-SaveToUserDir -UserDir=\"Hogwarts Legacy\"",
        "default",
        &[("oslist", "windows"), ("osarch", "64")],
    );
    let rec = v42_app_record(
        &mut keys,
        "Hogwarts Legacy",
        "Game",
        false,
        vec![beta, default],
    );
    let shard = build_appinfo_v42_shard(0x04, &keys, &[(990080, &rec)]);
    write_v42_shard(root.path(), 0x04, &shard);

    let roots = [root.path().to_path_buf()];
    let launch = game_executable(990080, &roots).unwrap();
    assert_eq!(launch.exe, root_exe);
    assert_eq!(
        launch.install_dir,
        steamapps.join("common").join("Hogwarts Legacy")
    );
    assert_eq!(
        launch.arguments,
        "-SaveToUserDir -UserDir=\"Hogwarts Legacy\""
    );
    assert!(!launch.vac);

    let lib_app = library_app(&direct_exe, "", &roots).unwrap().unwrap();
    assert_eq!(lib_app.appid, 990080);
    assert!(!lib_app.vac);
    assert_eq!(valve_anti_cheat(None, &direct_exe, "", &roots), Ok(false));

    let discovered = discover_checked(&roots);
    assert_eq!(discovered.games.len(), 1);
    assert_eq!(discovered.games[0].appid, 990080);
    assert_eq!(discovered.games[0].name, "Hogwarts Legacy");
    assert_eq!(discovered.games[0].app_type, "game");
}

#[test]
fn apps_in_different_v42_shards_resolve_and_stay_cached_together() {
    let other_id = (1u32..).find(|&id| appinfo_shard(id) != 0x04).unwrap();
    let other_shard = appinfo_shard(other_id);

    let root = tempfile::tempdir().unwrap();
    let steamapps = root.path().join("steamapps");
    let exe_a = install_synthetic_game(&steamapps, 990080, "Game A", "GameA", "a.exe");
    let exe_b = install_synthetic_game(&steamapps, other_id, "Game B", "GameB", "b.exe");

    let mut keys_a = Vec::new();
    let opt_a = v42_launch_option(&mut keys_a, "0", "a.exe", "", "default", &[]);
    let rec_a = v42_app_record(&mut keys_a, "Game A", "Game", false, vec![opt_a]);
    write_v42_shard(
        root.path(),
        0x04,
        &build_appinfo_v42_shard(0x04, &keys_a, &[(990080, &rec_a)]),
    );

    let mut keys_b = Vec::new();
    let opt_b = v42_launch_option(&mut keys_b, "0", "b.exe", "", "default", &[]);
    let rec_b = v42_app_record(&mut keys_b, "Game B", "Game", true, vec![opt_b]);
    write_v42_shard(
        root.path(),
        other_shard,
        &build_appinfo_v42_shard(other_shard, &keys_b, &[(other_id, &rec_b)]),
    );

    let roots = [root.path().to_path_buf()];
    let launch_a = game_executable(990080, &roots).unwrap();
    let launch_b = game_executable(other_id, &roots).unwrap();
    assert_eq!(launch_a.exe, exe_a);
    assert!(!launch_a.vac);
    assert_eq!(launch_b.exe, exe_b);
    assert!(launch_b.vac);
}

#[test]
fn missing_app_in_valid_v42_shard_reports_not_listed() {
    let target = 990080u32;
    let shard_id = appinfo_shard(target);
    let sibling = (1u32..)
        .find(|&id| id != target && appinfo_shard(id) == shard_id)
        .unwrap();

    let root = tempfile::tempdir().unwrap();
    let steamapps = root.path().join("steamapps");
    install_synthetic_game(&steamapps, target, "Missing", "Missing", "m.exe");

    let mut keys = Vec::new();
    let opt = v42_launch_option(&mut keys, "0", "s.exe", "", "default", &[]);
    let rec = v42_app_record(&mut keys, "Sibling", "Game", false, vec![opt]);
    write_v42_shard(
        root.path(),
        shard_id,
        &build_appinfo_v42_shard(shard_id, &keys, &[(sibling, &rec)]),
    );

    let err = game_executable(target, &[root.path().to_path_buf()]).unwrap_err();
    assert_eq!(
        err,
        "Steam's app cache does not list app 990080: start it once in Steam"
    );
}

#[test]
fn missing_v42_shard_file_reports_missing_shard() {
    let target = 990080u32;
    let other_shard = (appinfo_shard(target)).wrapping_add(1);

    let root = tempfile::tempdir().unwrap();
    let steamapps = root.path().join("steamapps");
    install_synthetic_game(
        &steamapps,
        target,
        "Hogwarts Legacy",
        "Hogwarts Legacy",
        "h.exe",
    );
    write_v42_shard(
        root.path(),
        other_shard,
        &build_appinfo_v42_shard(other_shard, &[], &[]),
    );

    let err = game_executable(target, &[root.path().to_path_buf()]).unwrap_err();
    assert!(
        err.contains("missing shard appinfo_04.vdf") && err.contains("990080"),
        "{err}"
    );
}

#[test]
fn corrupt_truncated_or_unsupported_v42_shards_are_distinguished_gracefully() {
    let target = 990080u32;
    let shard_id = appinfo_shard(target);
    let mut keys = Vec::new();
    let opt = v42_launch_option(&mut keys, "0", "h.exe", "", "default", &[]);
    let rec = v42_app_record(&mut keys, "Hogwarts Legacy", "Game", false, vec![opt]);
    let valid = build_appinfo_v42_shard(shard_id, &keys, &[(target, &rec)]);

    // Truncated header (< 44 bytes).
    assert_eq!(
        parse_appinfo_entries(&valid[..20], &BTreeSet::from([target])),
        Err(AppInfoError::Corrupt {
            reason: "truncated v42 header"
        })
    );

    // Truncated index_bytes.
    let mut bad_idx = valid.clone();
    bad_idx[20..24].copy_from_slice(&40u32.to_le_bytes());
    assert_eq!(
        parse_appinfo_entries(&bad_idx, &BTreeSet::from([target])),
        Err(AppInfoError::Corrupt {
            reason: "truncated shard index"
        })
    );

    // Truncated section length.
    let mut trunc_sec = valid.clone();
    trunc_sec.truncate(valid.len() - 5);
    assert_eq!(
        parse_appinfo_entries(&trunc_sec, &BTreeSet::from([target])),
        Err(AppInfoError::Corrupt {
            reason: "truncated shard sections"
        })
    );

    // Unterminated string table.
    let mut bad_str = valid.clone();
    let strings_start = 44 + 80;
    let str_len = u32::from_le_bytes(valid[28..32].try_into().unwrap()) as usize;
    bad_str[strings_start..strings_start + str_len].fill(b'a');
    assert_eq!(
        parse_appinfo_entries(&bad_str, &BTreeSet::from([target])),
        Err(AppInfoError::Corrupt {
            reason: "truncated string table"
        })
    );

    // Out-of-bounds record offset/size.
    let mut oob = valid.clone();
    oob[44 + 8..44 + 12].copy_from_slice(&999_999u32.to_le_bytes());
    assert_eq!(
        parse_appinfo_entries(&oob, &BTreeSet::from([target])),
        Err(AppInfoError::Corrupt {
            reason: "app record out of bounds"
        })
    );

    // Record SHA-1 mismatch (torn update).
    let mut bad_sha = valid.clone();
    let last = bad_sha.len() - 1;
    bad_sha[last] ^= 0xff;
    assert_eq!(
        parse_appinfo_entries(&bad_sha, &BTreeSet::from([target])),
        Err(AppInfoError::Corrupt {
            reason: "app record SHA-1 mismatch"
        })
    );

    // Malformed binary VDF payload (with matching SHA-1).
    let bad_vdf = vec![0x7fu8; 8];
    let bad_vdf_shard = build_appinfo_v42_shard(shard_id, &keys, &[(target, &bad_vdf)]);
    assert_eq!(
        parse_appinfo_entries(&bad_vdf_shard, &BTreeSet::from([target])),
        Err(AppInfoError::Corrupt {
            reason: "malformed binary VDF record"
        })
    );

    // Unsupported future AppInfo version magic.
    let mut unsupported = valid.clone();
    unsupported[0..4].copy_from_slice(&0x0756_442bu32.to_le_bytes());
    assert_eq!(
        parse_appinfo_entries(&unsupported, &BTreeSet::from([target])),
        Err(AppInfoError::UnsupportedFormat { magic: 0x0756_442b })
    );

    // Launch errors propagate the distinction between corrupt and unsupported caches.
    let root = tempfile::tempdir().unwrap();
    let steamapps = root.path().join("steamapps");
    install_synthetic_game(
        &steamapps,
        target,
        "Hogwarts Legacy",
        "Hogwarts Legacy",
        "h.exe",
    );
    write_v42_shard(root.path(), shard_id, &bad_sha);
    let err = game_executable(target, &[root.path().to_path_buf()]).unwrap_err();
    assert!(
        err.contains("corrupt or incomplete") && err.contains("SHA-1"),
        "{err}"
    );
    write_v42_shard(root.path(), shard_id, &unsupported);
    let err = game_executable(target, &[root.path().to_path_buf()]).unwrap_err();
    assert!(
        err.contains("unsupported format") && err.contains("0x0756442b"),
        "{err}"
    );
}

#[test]
fn empty_v42_shard_parses_cleanly_and_reports_app_not_listed() {
    let target = 990080u32;
    let shard_id = appinfo_shard(target);
    let empty_shard = build_appinfo_v42_shard(shard_id, &[], &[]);
    assert_eq!(empty_shard.len(), 44);
    assert_eq!(
        parse_appinfo_entries(&empty_shard, &BTreeSet::from([target])),
        Ok(BTreeMap::new())
    );

    let root = tempfile::tempdir().unwrap();
    let steamapps = root.path().join("steamapps");
    install_synthetic_game(
        &steamapps,
        target,
        "Hogwarts Legacy",
        "Hogwarts Legacy",
        "h.exe",
    );
    write_v42_shard(root.path(), shard_id, &empty_shard);
    assert_eq!(
        game_executable(target, &[root.path().to_path_buf()]).unwrap_err(),
        "Steam's app cache does not list app 990080: start it once in Steam"
    );
}

#[test]
fn multiple_app_records_in_one_v42_shard_resolve_independently() {
    assert_eq!(appinfo_shard(990080), 0x04);
    assert_eq!(appinfo_shard(3086180), 0x04);

    let root = tempfile::tempdir().unwrap();
    let steamapps = root.path().join("steamapps");
    let exe1 = install_synthetic_game(
        &steamapps,
        990080,
        "Hogwarts Legacy",
        "Hogwarts Legacy",
        "h.exe",
    );
    install_synthetic_game(
        &steamapps,
        3086180,
        "Shared Config",
        "SharedConfig",
        "c.exe",
    );

    let mut keys = Vec::new();
    let opt1 = v42_launch_option(&mut keys, "0", "h.exe", "-arg1", "default", &[]);
    let rec1 = v42_app_record(&mut keys, "Hogwarts Legacy", "Game", false, vec![opt1]);
    let opt2 = v42_launch_option(&mut keys, "0", "c.exe", "", "default", &[]);
    let rec2 = v42_app_record(&mut keys, "Shared Config", "Config", true, vec![opt2]);
    let shard = build_appinfo_v42_shard(0x04, &keys, &[(990080, &rec1), (3086180, &rec2)]);
    write_v42_shard(root.path(), 0x04, &shard);

    let roots = [root.path().to_path_buf()];
    let launch1 = game_executable(990080, &roots).unwrap();
    assert_eq!(launch1.exe, exe1);
    assert_eq!(launch1.arguments, "-arg1");
    assert!(!launch1.vac);

    let launch2 = game_executable(3086180, &roots).unwrap();
    assert!(launch2.vac);

    let discovered = discover_checked(&roots);
    let cfg = discovered
        .games
        .iter()
        .find(|g| g.appid == 3086180)
        .unwrap();
    assert_eq!(cfg.app_type, "config");
    let game = discovered.games.iter().find(|g| g.appid == 990080).unwrap();
    assert_eq!(game.app_type, "game");
}

#[test]
fn non_default_steam_root_external_library_multi_root_and_missing_root_paths() {
    let base = tempfile::tempdir().unwrap();
    let stale_root = base.path().join("StaleSteam");
    std::fs::create_dir_all(&stale_root).unwrap();
    let custom_root = base.path().join("CustomSteamDir");
    let main_apps = custom_root.join("steamapps");
    std::fs::create_dir_all(&main_apps).unwrap();
    let ext_lib = base.path().join("ExternalLibrary");
    let ext_apps = ext_lib.join("steamapps");
    let exe = install_synthetic_game(
        &ext_apps,
        990080,
        "Hogwarts Legacy",
        "Hogwarts Legacy",
        "h.exe",
    );
    std::fs::write(
        main_apps.join("libraryfolders.vdf"),
        format!(
            "\"libraryfolders\" {{ \"0\" {{ \"path\" \"{}\" }} }}",
            ext_lib.display().to_string().replace('\\', "\\\\")
        ),
    )
    .unwrap();

    let mut keys = Vec::new();
    let opt = v42_launch_option(&mut keys, "0", "h.exe", "", "default", &[]);
    let rec = v42_app_record(&mut keys, "Hogwarts Legacy", "Game", false, vec![opt]);
    write_v42_shard(
        &custom_root,
        0x04,
        &build_appinfo_v42_shard(0x04, &keys, &[(990080, &rec)]),
    );

    let launch = game_executable(990080, &[stale_root, custom_root]).unwrap();
    assert_eq!(launch.exe, exe);

    let missing_root = base.path().join("DoesNotExist");
    let err = library_app(&exe, "", std::slice::from_ref(&missing_root)).unwrap_err();
    assert!(
        err.contains("no Steam installation on this PC lists its library"),
        "{err}"
    );
    let err = valve_anti_cheat(Some(990080), &exe, "", &[missing_root]).unwrap_err();
    assert!(
        err.contains("Steam installation was not found for app 990080"),
        "{err}"
    );
}

#[test]
fn legacy_appinfo_v28_v29_and_hybrid_v42_migration_coexistence() {
    let legacy_only = (1u32..).find(|&id| appinfo_shard(id) != 0x04).unwrap();
    let root = tempfile::tempdir().unwrap();
    let steamapps = root.path().join("steamapps");
    let exe_v42 = install_synthetic_game(
        &steamapps,
        990080,
        "Hogwarts Legacy",
        "Hogwarts Legacy",
        "new.exe",
    );
    let exe_old = install_synthetic_game(
        &steamapps,
        legacy_only,
        "Legacy Game",
        "LegacyGame",
        "old.exe",
    );

    // Stale legacy v28 appinfo.vdf has old exe for 990080 and the only entry for legacy_only.
    let mut legacy = 0x0756_4428u32.to_le_bytes().to_vec();
    legacy.extend(1u32.to_le_bytes());
    let mut kv_990080 = object(
        "appinfo",
        &[
            object("common", &[text("name", "Old Name"), text("type", "Game")]),
            object(
                "config",
                &[object(
                    "launch",
                    &[option("0", "stale.exe", "default", &[])],
                )],
            ),
        ],
    );
    kv_990080.extend([0x08, 0x08]);
    let mut kv_old = object(
        "appinfo",
        &[
            object(
                "common",
                &[text("name", "Legacy Game"), text("type", "Game")],
            ),
            object(
                "config",
                &[object("launch", &[option("0", "old.exe", "default", &[])])],
            ),
        ],
    );
    kv_old.extend([0x08, 0x08]);
    legacy.extend(binary_entry(990080, &kv_990080));
    legacy.extend(binary_entry(legacy_only, &kv_old));
    legacy.extend(0u32.to_le_bytes());
    std::fs::create_dir_all(root.path().join("appcache")).unwrap();
    std::fs::write(root.path().join("appcache").join("appinfo.vdf"), legacy).unwrap();

    // Sharded v42 takes precedence for 990080.
    let mut keys = Vec::new();
    let opt = v42_launch_option(&mut keys, "0", "new.exe", "", "default", &[]);
    let rec = v42_app_record(&mut keys, "Hogwarts Legacy", "Game", false, vec![opt]);
    write_v42_shard(
        root.path(),
        0x04,
        &build_appinfo_v42_shard(0x04, &keys, &[(990080, &rec)]),
    );

    let roots = [root.path().to_path_buf()];
    assert_eq!(game_executable(990080, &roots).unwrap().exe, exe_v42);
    assert_eq!(game_executable(legacy_only, &roots).unwrap().exe, exe_old);

    let discovered = discover_checked(&roots);
    assert_eq!(
        discovered
            .games
            .iter()
            .find(|g| g.appid == 990080)
            .unwrap()
            .name,
        "Hogwarts Legacy"
    );
    assert_eq!(
        discovered
            .games
            .iter()
            .find(|g| g.appid == legacy_only)
            .unwrap()
            .name,
        "Legacy Game"
    );
}

#[test]
fn v42_variable_summary_size_and_hostile_string_count() {
    // Real Steam v42 index entries vary in length (`16 + summary_size`) when an app
    // carries `additionalcontentforapps` or `ReleaseStateOverrideCountries`.
    assert_eq!(appinfo_shard(990080), 0x04);
    assert_eq!(appinfo_shard(3086180), 0x04);

    let mut keys = Vec::new();
    let opt1 = v42_launch_option(&mut keys, "0", "first.exe", "", "default", &[]);
    let rec1 = v42_app_record(&mut keys, "Extended Summary", "Game", false, vec![opt1]);
    let opt2 = v42_launch_option(&mut keys, "0", "second.exe", "", "default", &[]);
    let rec2 = v42_app_record(&mut keys, "Target Game", "Game", true, vec![opt2]);

    // First entry has summary_size = 84 (larger than minimum 64), second has 72.
    let shard = build_appinfo_v42_shard_with_summaries(
        0x04,
        &keys,
        &[(3086180, 84, &rec1), (990080, 72, &rec2)],
    );
    let parsed = parse_appinfo_entries(&shard, &BTreeSet::from([990080])).unwrap();
    assert_eq!(
        parsed[&990080].at(&["common", "name"]).and_then(Vdf::text),
        Some("Target Game")
    );

    // Hostile string_count on an all-zero table must fail cleanly without huge allocation.
    let mut hostile = shard.clone();
    hostile[24..28].copy_from_slice(&10_000_000u32.to_le_bytes());
    assert_eq!(
        parse_appinfo_entries(&hostile, &BTreeSet::from([990080])),
        Err(AppInfoError::Corrupt {
            reason: "truncated string table"
        })
    );
}

#[test]
fn v42_5000_app_library_lookup_is_fast() {
    let mut by_shard: BTreeMap<u8, Vec<(u32, Vec<u8>)>> = BTreeMap::new();
    let mut keys = Vec::new();
    for appid in 1..=5000u32 {
        let opt = v42_launch_option(&mut keys, "0", "game.exe", "", "default", &[]);
        let rec = v42_app_record(
            &mut keys,
            &format!("Game {appid}"),
            "Game",
            false,
            vec![opt],
        );
        by_shard
            .entry(appinfo_shard(appid))
            .or_default()
            .push((appid, rec));
    }
    let shards: BTreeMap<u8, Vec<u8>> = by_shard
        .iter()
        .map(|(&shard, apps)| {
            let refs: Vec<(u32, &[u8])> = apps.iter().map(|(id, v)| (*id, v.as_slice())).collect();
            (shard, build_appinfo_v42_shard(shard, &keys, &refs))
        })
        .collect();

    // Measure single-app lookup (launch path) and full 5,000-app parse (discovery path).
    let single_start = std::time::Instant::now();
    let single_shard = &shards[&appinfo_shard(4999)];
    let single = parse_appinfo_entries(single_shard, &BTreeSet::from([4999])).unwrap();
    let single_elapsed = single_start.elapsed();
    assert_eq!(
        single[&4999].at(&["common", "name"]).and_then(Vdf::text),
        Some("Game 4999")
    );

    let all_start = std::time::Instant::now();
    let mut total = 0usize;
    for (shard, bytes) in &shards {
        let wanted: BTreeSet<u32> = by_shard[shard].iter().map(|(id, _)| *id).collect();
        total += parse_appinfo_entries(bytes, &wanted).unwrap().len();
    }
    let all_elapsed = all_start.elapsed();
    assert_eq!(total, 5000);
    eprintln!(
        "v42 5000-app timing: single={:?}, all_5000={:?}",
        single_elapsed, all_elapsed
    );
}
