//! Typed game launches, distinguishing a persistent store from the game's own process.
use anyhow::{Context, Result};
use butterpollo_session::library::Launch;
use std::path::{Path, PathBuf};

/// Store clients can start games outside our job. Their install folder is useful for
/// finding the new game only when it does not also hold the desktop's shared programs.
pub fn game_folder(folder: &str) -> Option<String> {
    let path = Path::new(folder);
    if !path.is_absolute() {
        return None;
    }
    let path = path.canonicalize().ok()?;
    if !path.is_dir()
        || path.parent().is_none_or(|parent| parent == Path::new("/"))
        || std::env::home_dir().is_some_and(|home| home.starts_with(&path))
        || std::env::var_os("PATH")
            .is_some_and(|search| std::env::split_paths(&search).any(|bin| bin.starts_with(&path)))
        || matches!(
            path.to_str()?,
            "/usr/bin" | "/usr/lib" | "/usr/lib64" | "/usr/local/bin"
        )
    {
        return None;
    }
    Some(path.to_str()?.to_owned())
}

pub(crate) fn flatpak(id: &str) -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")));
    if Path::new("/var/lib/flatpak/app").join(id).is_dir()
        || data.is_some_and(|data| data.join("flatpak/app").join(id).is_dir())
    {
        return crate::process::find_program("flatpak");
    }
    None
}

/// See through common command prefixes without a shell or argument expansion.
pub(crate) fn target<'a>(program: &'a Path, args: &'a [String]) -> Option<&'a str> {
    let mut command = program.to_str()?;
    let mut rest = args.iter();
    loop {
        let name = command.rsplit('/').next()?;
        if !matches!(
            name,
            "env" | "exec" | "gamemoderun" | "mangohud" | "prime-run" | "--"
        ) && !command
            .split_once('=')
            .is_some_and(|(key, _)| !key.contains('/'))
        {
            return Some(name);
        }
        command = rest.next()?;
    }
}

/// A persistent store can start a game outside the process that received the command.
/// A Bottles CLI invocation belongs to its one game.
pub(crate) fn store(program: &Path, args: &[String]) -> Option<&'static str> {
    match target(program, args)? {
        "steam" | "steam-runtime" | "steam-native" => Some("steam"),
        "heroic" => Some("heroic"),
        "lutris" => Some("lutris"),
        "bottles" => Some("bottles"),
        "flatpak" if !args.iter().any(|arg| arg == "--command=bottles-cli") => {
            args.iter().find_map(|arg| match arg.as_str() {
                "com.valvesoftware.Steam" => Some("steam"),
                "com.heroicgameslauncher.hgl" => Some("heroic"),
                "net.lutris.Lutris" => Some("lutris"),
                "com.usebottles.bottles" => Some("bottles"),
                _ => None,
            })
        }
        _ => None,
    }
}

pub fn shared(action: &Launch) -> bool {
    match action {
        Launch::Uri { .. } => true,
        Launch::Program { program, arguments } => {
            store(Path::new(program), &crate::process::words(arguments)).is_some()
        }
    }
}

pub(crate) fn command(action: &Launch, contained: bool) -> Result<(PathBuf, Vec<String>)> {
    Ok(match action {
        Launch::Uri { uri } => {
            let scheme = uri.split_once(':').context("Invalid launcher URI")?.0;
            let package = match scheme {
                "steam" => "com.valvesoftware.Steam",
                "heroic" => "com.heroicgameslauncher.hgl",
                "lutris" => "net.lutris.Lutris",
                "bottles" => "com.usebottles.bottles",
                "itch" => "io.itch.itch",
                _ => anyhow::bail!("The {scheme} launcher is unavailable on Linux."),
            };
            // The launcher itself where it is installed: a desktop without a handler for its
            // addresses would open a browser.
            let mut arguments = vec![];
            let program = if let Some(native) = crate::process::find_program(scheme) {
                native
            } else if let Some(flatpak) = flatpak(package) {
                arguments.extend(["run".to_owned(), package.to_owned()]);
                flatpak
            } else if !contained && let Some(open) = crate::process::find_program("xdg-open") {
                return Ok((open, vec![uri.clone()]));
            } else {
                anyhow::bail!(
                    "The {scheme} launcher is unavailable. Install or repair the launcher."
                );
            };
            if crate::steam::is_game(uri) && (contained || !crate::steam::is_running()) {
                arguments.push("-silent".to_owned());
            } else if scheme == "heroic" {
                arguments.push("--no-gui".to_owned());
            }
            if contained && uri == butterpollo_session::steam_big_picture::OPEN_URI {
                arguments.push("-gamepadui".to_owned());
            } else {
                arguments.push(uri.clone());
            }
            (program, arguments)
        }
        Launch::Program { program, arguments } => {
            (PathBuf::from(program), crate::process::words(arguments))
        }
    })
}

pub fn launch(
    action: &Launch,
    directory: Option<&Path>,
    elevated: bool,
    environment: &std::collections::BTreeMap<String, String>,
) -> Result<Option<crate::process::Process>> {
    use crate::process::{Process, Target};
    let (program, arguments) = command(action, false)?;
    if matches!(action, Launch::Uri { .. }) || store(&program, &arguments).is_some() {
        // A store may already serve other games. Track its new game, never the launcher.
        Process::launch(&program, &arguments, directory, elevated, environment)?;
        return Ok(None);
    }
    // An emulator and hundreds of unrelated apps may live in the same /usr/bin. Own only
    // this invocation and its children, never everything in the program's directory.
    let arguments: Vec<_> = arguments.into_iter().map(Into::into).collect();
    Process::spawn(
        &program,
        &arguments,
        directory,
        Target::User { elevated },
        environment,
        false,
    )
    .map(Some)
}
