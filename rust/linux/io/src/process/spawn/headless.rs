//! A private gamescope for one app. The compositor stays in the app's job, so stopping a
//! launch ends its display, game and launchers together, even across a disconnect.
use super::{Job, Lifetime, Process};
use crate::process::{
    CommandCancellation, command_arguments, command_target, find_program,
    gamescope::{Reservation, Stage},
    inspect::windows_start,
    words,
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_media_policy::framegen::Rate;
use butterpollo_session::{library::Launch, state::App};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const GPU: &str = "Check Vulkan, GPU render-node access and visibility of /dev/dri/card*.";
const PIPEWIRE: &str =
    "Check that PipeWire is running in this login and Gamescope supports PipeWire.";

/// How long an X display that gamescope has not named yet is waited for once its video is there. The
/// curtain before a game's first window hangs on it.
const LATE: Duration = Duration::from_secs(1);

fn x11_deadline(now: Instant, deadline: Instant) -> Instant {
    (now + LATE).min(deadline)
}

/// The PipeWire node, the Wayland and the X display.
type Endpoints = (u32, String, Option<String>);

/// Read only gamescope's startup messages. Bound malformed lines as well as total startup
/// output, then drain the pipe for the compositor's lifetime without logging game output.
/// `found` hears of the PipeWire node and the Wayland display as soon as both are there, without the X
/// display where that is not named yet, and then once more with it. Gamescope's versions differ in the
/// order.
fn endpoints(output: &mut impl Read, mut found: impl FnMut(Endpoints)) -> Result<(), &'static str> {
    let mut told = false;
    let (mut node, mut display, mut x11) = (None, None, None);
    let mut remedy = None;
    for line in BufReader::new(output.take(256 * 1024))
        .split(b'\n')
        .map_while(Result::ok)
    {
        let Ok(line) = std::str::from_utf8(&line) else {
            continue;
        };
        // Never forward stderr. A launcher may include account names or its arguments.
        let lower = line.to_ascii_lowercase();
        if ["failed", "error", "not found", "denied", "no such file"]
            .iter()
            .any(|message| lower.contains(message))
        {
            if lower.contains("pipewire") {
                remedy = Some(PIPEWIRE);
            } else if lower.contains("drm")
                || lower.contains("vulkan")
                || lower.contains("/dev/dri")
            {
                remedy = Some(GPU);
            } else if lower.contains("xwayland") {
                remedy = Some("Check that Xwayland is installed and can start in this login.");
            }
        }
        if let Some((_, id)) = line.split_once("stream available on node ID: ") {
            node = id
                .trim()
                .parse()
                .ok()
                .filter(|n| !matches!(*n, 0 | u32::MAX));
        }
        if let Some((_, tail)) = line.split_once("Running compositor on wayland display '")
            && let Some((name, _)) = tail.split_once('\'')
            && !name.is_empty()
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            display = Some(name.to_string());
        }
        if let Some((_, number)) = line.split_once("Starting Xwayland on :") {
            x11 = number.trim().parse::<u32>().ok().map(|n| format!(":{n}"));
        }
        if let (Some(node), Some(display)) = (node, &display)
            && (!told || x11.is_some())
        {
            found((node, display.clone(), x11.clone()));
            told = true;
            if x11.is_some() {
                return Ok(());
            }
        }
    }
    if told {
        return Ok(());
    }
    Err(remedy.unwrap_or(if display.is_some() { PIPEWIRE } else { GPU }))
}

/// How the store client starts that brings the game.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Steam {
    /// Its controller interface tells gamescope which window to show. Gamescope's `-e` waits for
    /// that word, and since 3.16 shows nothing without it.
    Controller,
    /// The desktop client, which a library game starts, never gives it. Gamescope takes the newest
    /// window itself then, so Steam's own questions before a game are seen as well.
    Desktop,
}
impl Steam {
    fn of(arguments: &[String]) -> Self {
        let controller = arguments.iter().any(|argument| {
            ["-gamepadui", "-tenfoot", "-bigpicture"]
                .iter()
                .any(|interface| argument.eq_ignore_ascii_case(interface))
        });
        if controller {
            Self::Controller
        } else {
            Self::Desktop
        }
    }
}

/// A desktop URI handler would start the game on the user's display. Start the actual
/// launcher inside gamescope instead, and refuse a handoff to an existing store client.
fn game(line: &str, action: Option<&Launch>) -> Result<(PathBuf, Vec<String>, Option<Steam>)> {
    let line = windows_start(line).unwrap_or(line);
    let target = command_target(line);
    let uri = target.contains("://") || target.starts_with("lutris:");
    let (program, args) = if let Some(action) = action {
        crate::library::command(action, true)?
    } else if uri {
        let (program, mut args) = crate::library::command(
            &Launch::Uri {
                uri: target.to_owned(),
            },
            true,
        )?;
        args.extend(words(command_arguments(line)));
        (program, args)
    } else {
        ("/bin/sh".into(), vec!["-c".to_owned(), line.to_owned()])
    };
    let raw = (action.is_none() && !uri).then(|| words(command_arguments(line)));
    let (binary, arguments) = raw.as_ref().map_or((program.as_path(), &args), |words| {
        (Path::new(target), words)
    });
    let direct = crate::library::target(binary, arguments).context("Missing game command")?;
    ensure!(
        !direct.ends_with(".desktop")
            && !matches!(direct, "gio" | "xdg-open" | "kioclient" | "gtk-launch"),
        "Gamescope needs a direct game command"
    );
    let store = crate::library::store(binary, arguments);
    if let Some(name) = store {
        ensure!(
            !crate::process::session_processes()?
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(name)
                    || name == "steam" && p.name == "steamwebhelper"),
            "Close {name} on the desktop before starting it in gamescope"
        );
    }
    let steam = (store == Some("steam")).then(|| Steam::of(arguments));
    Ok((program, args, steam))
}

impl Process {
    pub fn gamescope_reservation(&self) -> Option<&Reservation> {
        self.gamescope.as_ref()
    }

    pub fn is_gamescope(&self) -> bool {
        self.gamescope.is_some()
    }

    pub fn gamescope(
        app: &App,
        action: Option<&Launch>,
        directory: Option<&Path>,
        environment: &BTreeMap<String, String>,
        cancel: Option<&CommandCancellation>,
    ) -> Result<Self> {
        let reservation = Reservation::pending(app.id())?;
        let (sink, pipewire) = crate::audio_route::game_sink(&reservation)?;
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute() && dir.is_dir())
            .context("Gamescope needs XDG_RUNTIME_DIR")?;
        ensure!(
            crate::runtime_dir()? == runtime.join("rubylight")
                && environment
                    .get("XDG_RUNTIME_DIR")
                    .is_none_or(|dir| Path::new(dir) == runtime),
            "Gamescope needs this login's private XDG_RUNTIME_DIR"
        );
        let gamescope = find_program("gamescope").context("Install gamescope to start this app")?;
        let value = |key| {
            environment
                .get(key)
                .context("Missing gamescope display mode")
        };
        let width: u32 = value("SUNSHINE_CLIENT_WIDTH")?.parse()?;
        let height: u32 = value("SUNSHINE_CLIENT_HEIGHT")?.parse()?;
        let fps = Rate::parse(value("SUNSHINE_CLIENT_FPS")?)?.0.div_ceil(1000);
        ensure!(
            (1..=16384).contains(&width) && (1..=16384).contains(&height) && fps > 0,
            "Invalid gamescope display mode"
        );
        let mode = (width, height, fps);
        // A second vblank gives low-rate games another chance to finish before capture.
        let refresh = if fps <= 60 { fps * 2 } else { fps };
        let (width, height, fps) = (width.to_string(), height.to_string(), fps.to_string());
        let job = Job::gamescope()?;
        let (program, args, steam) = game(&app.cmd, action)?;
        let mut command = Command::new(gamescope);
        command
            .args(["--backend", "headless", "--expose-wayland"])
            .args(["-W", &width, "-H", &height, "-w", &width, "-h", &height])
            .args(["-r", &refresh.to_string(), "--framerate-limit", &fps]);
        match steam {
            Some(Steam::Controller) => {
                command.arg("-e");
            }
            // As gamescope does for `-e`: Steam opens a game's web links in the stream, where a
            // browser would open them on the desktop.
            Some(Steam::Desktop) => {
                command.env("SRT_URLOPEN_PREFER_STEAM", "1");
            }
            None => {}
        }
        // The game cannot supply messages on the compositor's discovery pipe. Pass every
        // argument literally, including ROM names and imported commands.
        command.args(["--", "/bin/sh", "-c", "exec \"$@\" 2>&1", "rubylight"]);
        // Scope the output to the game, leaving gamescope's video node and the desktop alone.
        command
            .arg("/usr/bin/env")
            .arg(format!("PULSE_SINK={sink}"))
            .arg(format!("PIPEWIRE_NODE={sink}"));
        command.arg(program).args(args);
        for key in ["DXVK_FRAME_RATE", "VKD3D_FRAME_RATE"] {
            if !environment.contains_key(key) && std::env::var_os(key).is_none() {
                command.env(key, &fps);
            }
        }
        let (mut child, (_, _, output)) = Self::start(
            command,
            directory,
            environment,
            Lifetime::Gamescope(job),
            Stdio::null,
        )?;
        let mut output = output.context("Missing gamescope startup pipe")?;
        let (send, receive) = mpsc::sync_channel(2);
        std::thread::Builder::new()
            .name("gamescope-log".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                let found = |found| {
                    let _ = send.send(Ok(found));
                };
                if let Err(remedy) = endpoints(&mut output, found) {
                    let _ = send.send(Err(remedy));
                }
                let _ = std::io::copy(&mut output, &mut std::io::sink());
            })?;
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut early: Option<(Endpoints, Instant)> = None;
        let (node, display, x11) = loop {
            let now = Instant::now();
            if let Some((found, _)) = early.take_if(|(_, until)| now >= *until) {
                break found;
            }
            ensure!(
                !cancel.is_some_and(CommandCancellation::requested),
                "Gamescope launch cancelled"
            );
            ensure!(
                now < deadline,
                "Gamescope did not start in time. {PIPEWIRE}"
            );
            match receive.recv_timeout(Duration::from_millis(50)) {
                Ok(Ok(found)) if found.2.is_some() => break found,
                Ok(Ok(found)) => early = Some((found, x11_deadline(Instant::now(), deadline))),
                Ok(Err(remedy)) => bail!("Gamescope did not expose a private stream. {remedy}"),
                Err(mpsc::RecvTimeoutError::Timeout) if child.exit_code()?.is_none() => continue,
                _ => bail!("Gamescope exited before the game started. {GPU}"),
            }
        };
        let stage = x11.map(|display| Stage {
            display,
            steam: steam == Some(Steam::Controller),
        });
        if stage.is_none() {
            tracing::warn!("Gamescope named no X display: a stream waits for the first window");
        }
        reservation.publish(
            child.handle.try_clone()?,
            pipewire.game_video(node, child.pid)?,
            runtime.join(format!("{display}-ei")),
            mode,
            stage,
        )?;
        child.gamescope = Some(reservation);
        Ok(child)
    }
}

#[test]
fn waiting_for_x11_never_costs_a_ready_stream_its_start() {
    let now = Instant::now();
    let deadline = now + Duration::from_secs(15);
    assert_eq!(x11_deadline(now, deadline), now + LATE);
    let late = now + Duration::from_millis(14_500);
    assert_eq!(x11_deadline(late, deadline), deadline);
}

#[test]
fn gamescope_requires_both_endpoints_on_a_local_display() {
    let read = |log: &str| {
        let mut all = Vec::new();
        endpoints(&mut log.as_bytes(), |found| all.push(found)).map(|()| all)
    };
    let video = "stream available on node ID: 44\n";
    let wayland = "Running compositor on wayland display 'gamescope-0'\n";
    let x11 = "[xwayland/server.c:108] Starting Xwayland on :2\n";
    let with = |x11: Option<&str>| (44, "gamescope-0".to_owned(), x11.map(str::to_owned));
    // Whichever comes last, the X display is heard of, and the video never waits for it here.
    for log in [
        [wayland, x11, video],
        [x11, wayland, video],
        [x11, video, wayland],
        [video, x11, wayland],
    ] {
        assert_eq!(read(&log.concat()), Ok(vec![with(Some(":2"))]), "{log:?}");
    }
    for log in [[video, wayland, x11], [wayland, video, x11]] {
        let late = [&log[..2], &["a game's line\n"], &log[2..]]
            .concat()
            .concat();
        assert_eq!(
            read(&late),
            Ok(vec![with(None), with(Some(":2"))]),
            "{log:?}"
        );
    }
    assert_eq!(
        read(&[video, wayland, "more\n"].concat()),
        Ok(vec![with(None)])
    );
    assert_eq!(
        read(&["Running compositor on wayland display '../desk'\n", video].concat()),
        Err(GPU)
    );
    assert_eq!(read("PipeWire error: private argument\n"), Err(PIPEWIRE));
}

#[test]
fn only_steams_controller_interface_names_the_window() {
    let of = |line: &str| Steam::of(&words(line));
    for line in [
        "-gamepadui",
        "run com.valvesoftware.Steam -GamepadUI -steamos3",
        "-tenfoot",
    ] {
        assert_eq!(of(line), Steam::Controller, "{line}");
    }
    // A library game, with or without a Steam window, and Steam's desktop client.
    for line in [
        "-silent steam://rungameid/1174180",
        "-applaunch 1174180 -windowed",
        "steam://open/bigpicture",
        "",
    ] {
        assert_eq!(of(line), Steam::Desktop, "{line}");
    }
}
