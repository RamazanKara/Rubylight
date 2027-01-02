//! Installed games exported to the native XDG application menu (Flatpak exports live in
//! `flatpak.rs`).
use super::{bytes, catalogue};
use butterpollo_session::library::{Game, Launch, Source};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Lower-cased names already catalogued by dedicated store modules so desktop entries do not
/// duplicate them.
pub(super) fn catalogued_names(games: &[Game]) -> HashSet<String> {
    games
        .iter()
        .filter(|game| {
            game.source == Source::Local
                && ["lutris:", "bottles:", "itch:"]
                    .iter()
                    .any(|prefix| game.id.starts_with(prefix))
        })
        .map(|game| game.name.to_lowercase())
        .collect()
}

/// Scan user-local (`XDG_DATA_HOME`) menu overrides so they win over Flatpak exports.
pub(super) fn discover_user(games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let home = std::env::home_dir();
    let Some(data) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(".local/share")))
    else {
        return;
    };
    discover_roots(&[data], games, errors);
}

/// The programs of the system desktop menu that are games, excluding launchers, Flatpak exports
/// (handled by `flatpak.rs`) and games Steam, Heroic, Lutris, Bottles or itch.io list themselves.
pub(super) fn discover_system(games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let system = std::env::var_os("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty());
    let mut roots: Vec<PathBuf> =
        std::env::split_paths(&system.unwrap_or_else(|| "/usr/local/share:/usr/share".into()))
            .collect();
    roots.push(PathBuf::from("/var/lib/snapd/desktop"));
    discover_roots(&roots, games, errors);
}

fn discover_roots(roots: &[PathBuf], games: &mut Vec<Game>, errors: &mut Vec<String>) {
    let flatpak_roots: HashSet<_> = super::flatpak::export_roots().into_iter().collect();
    let mut seen: std::collections::BTreeSet<String> = games
        .iter()
        .filter(|game| game.source == Source::Local)
        .filter_map(|game| game.id.strip_prefix("menu:"))
        .map(|id| format!("{id}.desktop"))
        .collect();
    let mut scanned = std::collections::BTreeSet::new();
    let catalogued = catalogued_names(games);
    for root in roots.iter().filter(|root| root.is_absolute()) {
        if flatpak_roots.contains(root) || !scanned.insert(root.clone()) {
            continue;
        }
        for path in catalogue(&root.join("applications"), errors) {
            let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !id.ends_with(".desktop") || !seen.insert(id.to_owned()) {
                continue;
            }
            let text = bytes(&path, 256 * 1024).map_err(|error| {
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_none_or(|error| error.kind() != std::io::ErrorKind::NotFound)
                {
                    errors.push(format!("Reading {}: {error:#}", path.display()));
                }
            });
            if let Some(game) = text
                .ok()
                .and_then(|text| menu_entry(&path, &String::from_utf8_lossy(&text)))
                && !catalogued.contains(&game.name.to_lowercase())
            {
                games.push(game);
            }
        }
    }
}

pub(super) fn parse_desktop_fields(text: &str) -> BTreeMap<&str, &str> {
    let mut entry = BTreeMap::new();
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
        } else if inside && let Some((key, value)) = line.split_once('=') {
            entry.entry(key.trim()).or_insert(value.trim());
        }
    }
    entry
}

pub(super) fn menu_entry_with_fields(path: &Path, entry: &BTreeMap<&str, &str>) -> Option<Game> {
    let id = path.file_stem()?.to_str()?;
    if matches!(
        id,
        "com.valvesoftware.Steam"
            | "com.heroicgameslauncher.hgl"
            | "net.lutris.Lutris"
            | "com.usebottles.bottles"
            | "io.itch.itch"
    ) {
        return None;
    }
    let get = |key: &str| entry.get(key).copied().unwrap_or("");
    let categories: Vec<_> = get("Categories").split(';').collect();
    if get("Type") != "Application"
        || get("NoDisplay") == "true"
        || get("Hidden") == "true"
        || get("Terminal") == "true"
        || (!get("TryExec").is_empty() && crate::process::find_program(get("TryExec")).is_none())
        || !categories.contains(&"Game")
        || categories.contains(&"PackageManager")
    {
        return None;
    }
    let exec = get("Exec");
    if exec.contains("steam://") || exec.contains("heroic://") {
        return None;
    }
    // File and URL field codes (and Flatpak's markers around them) have no values.
    // Insert names as literal arguments, never as part of a shell command.
    let mut words = Vec::new();
    for word in crate::process::words(exec) {
        match word.as_str() {
            "@@" | "@@u" | "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            "%i" => {
                if !get("Icon").is_empty() {
                    words.extend(["--icon".to_owned(), get("Icon").to_owned()]);
                }
            }
            "%k" => words.push(path.to_str()?.to_owned()),
            "%c" => words.push(get("Name").to_owned()),
            _ => words.push(word.replace("%%", "%")),
        }
    }
    let (program, arguments) = words.split_first()?;
    let program = crate::process::find_program(program)?;
    let launcher = program.file_name()?.to_str()?.to_lowercase();
    if [
        "steam",
        "steam-runtime",
        "steam-native",
        "lutris",
        "heroic",
        "bottles",
        "itch",
    ]
    .contains(&launcher.as_str())
        && arguments.is_empty()
    {
        return None;
    }
    let folder = Some(PathBuf::from(get("Path")))
        .filter(|path| path.is_absolute() && path.is_dir())
        .or_else(std::env::home_dir)?;
    let quoted: Vec<_> = arguments
        .iter()
        .map(|word| crate::process::quoted(word))
        .collect();
    let mut game = Game::new(
        Source::Local,
        format!("menu:{id}"),
        get("Name").to_owned(),
        Path::new(""),
        Some(Launch::Program {
            program: program.to_string_lossy().into_owned(),
            arguments: quoted.join(" "),
        }),
    );
    // /usr/bin, the Flatpak runner and $HOME are shared. They are never this game's
    // installation directory, nor a reason to collapse unrelated games into one.
    game.working_dir = folder;
    let icon = PathBuf::from(get("Icon"));
    game.cover = (icon.is_absolute() && icon.is_file()).then_some(icon);
    (!game.name.is_empty()).then_some(game)
}

fn menu_entry(path: &Path, text: &str) -> Option<Game> {
    menu_entry_with_fields(path, &parse_desktop_fields(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_games_are_found_and_launchers_left_out() {
        let entry = |exec: &str, categories: &str| {
            menu_entry(
                Path::new("test.desktop"),
                &format!(
                    "[Desktop Entry]\nType=Application\nName=A Game\nExec={exec}\nCategories={categories}\n[Desktop Action x]\nExec=false\n"
                ),
            )
        };
        let game = entry("sh -c \"echo a b\" %U", "Game;ArcadeGame;").unwrap();
        assert_eq!(game.id, "menu:test");
        let Some(Launch::Program { program, arguments }) = game.launch else {
            panic!("no program");
        };
        assert!(program.ends_with("/sh"), "{program}");
        assert_eq!(arguments, "'-c' 'echo a b'");
        assert!(entry("sh", "Utility;").is_none());
        assert!(entry("sh steam://rungameid/5", "Game;").is_none());
    }
}
