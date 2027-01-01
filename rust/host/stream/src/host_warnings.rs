//! The host's own warnings in the console (`/api/metadata`), each until the user
//! dismisses it there. One-time notices, such as the settings an upgrade replaced,
//! are saved, so a host restarted before anyone opened the console still shows
//! them; a dismissed warning stays hidden until its text changes.
use crate::state::encoder_starts::{CODEC_LEFT_OUT, FOCUS_LEFT_OUT};
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::framegen::Policy;
use butterpollo_session::session::{Warning, Warnings};
use butterpollo_win_io::tray::{PAGE_HOME, PAGE_UPDATES};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, sync::Mutex};

const FILE: &str = "host-warnings.json";
/// Raised by the Windows Firewall check at start.
pub const FIREWALL: &str = "firewall_blocked";
/// The same where a rule of Windows Firewall is all that is in the way and this host may change it:
/// the console offers to.
pub const FIREWALL_RULES: &str = "firewall_rules";
/// A rule of Windows Firewall for less than the whole host blocks part of what streams need.
/// Somebody made it, so it is good to know and theirs to change.
pub const FIREWALL_PART: &str = "firewall_part";
/// The guest page's port could not be opened.
pub const GUEST_PORT: &str = "guest_port";
/// Rubylight's native protocol v1 UDP port (`base - 5`) could not be opened.
pub const NATIVE_PORT: &str = "native_port";
/// An app's cover is on a network or device path, which the host no longer opens.
pub const NETWORK_COVER: &str = "network_cover";
/// An earlier host crashed, and no start before this one had seen it.
pub const CRASHED: &str = "host_crashed";
/// Graphics card on Automatic streams on a GPU Windows does not list first.
pub const AUTOMATIC_GPU: &str = "automatic_gpu";

/// Nothing on this PC can hold games on the virtual display to the stream's rate.
pub const GAMES_UNCAPPED: &str = "games_uncapped";

/// Rubylight's Gamescope package is older than Rubylight.
pub const GAMESCOPE_OLDER: &str = "gamescope_older";

#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    /// One-time notices by code, shown again at every start until dismissed.
    #[serde(default)]
    notices: BTreeMap<String, String>,
    /// The text of each dismissed warning by code.
    #[serde(default)]
    dismissed: BTreeMap<String, String>,
}

/// Held across each load, change and save of the file, so concurrent dismisses
/// and notices do not lose one another's change.
static FILE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    modified: Option<std::time::SystemTime>,
    len: u64,
}

struct CachedSaved {
    path: std::path::PathBuf,
    stamp: Option<FileStamp>,
    saved: Saved,
}

static SAVED_CACHE: Mutex<Option<CachedSaved>> = Mutex::new(None);

fn file_stamp(path: &Path) -> Option<std::io::Result<Option<FileStamp>>> {
    match std::fs::metadata(path) {
        Ok(meta) => Some(Ok(Some(FileStamp {
            modified: meta.modified().ok(),
            len: meta.len(),
        }))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Ok(None)),
        Err(error) => Some(Err(error)),
    }
}

fn cache_store(
    cache: &Mutex<Option<CachedSaved>>,
    path: &Path,
    saved: &Saved,
    stamp: Option<FileStamp>,
) {
    *cache.lock().unwrap() = Some(CachedSaved {
        path: path.to_path_buf(),
        stamp,
        saved: saved.clone(),
    });
}

/// The stamp the file has now, for a save that just wrote it.
fn written_stamp(path: &Path) -> Option<FileStamp> {
    file_stamp(path).and_then(Result::ok).flatten()
}

/// Cached view of `warnings.json` for read-only metadata polling, re-reading only when the file
/// path, size, or modification timestamp changes.
fn load_cached(directory: &Path) -> Result<Saved> {
    load_with_cache(directory, &SAVED_CACHE)
}

fn load_with_cache(directory: &Path, cache: &Mutex<Option<CachedSaved>>) -> Result<Saved> {
    let path = directory.join(FILE);
    let read_stamp = || match file_stamp(&path) {
        Some(Ok(stamp)) => Ok(stamp),
        Some(Err(error)) => Err(error).with_context(|| format!("{}", path.display())),
        None => Ok(None),
    };
    let stamp = read_stamp()?;
    if let Some(cached) = cache.lock().unwrap().as_ref()
        && cached.path == path
        && cached.stamp == stamp
    {
        return Ok(cached.saved.clone());
    }
    let _file = FILE_LOCK.lock().unwrap();
    let stamp = read_stamp()?;
    if let Some(cached) = cache.lock().unwrap().as_ref()
        && cached.path == path
        && cached.stamp == stamp
    {
        return Ok(cached.saved.clone());
    }
    // Stamp what the file was before the read (as the credentials reload
    // does), not what it is after: a write landing mid-read then differs
    // from the stamp and is re-read next time instead of being skipped.
    // A failed load is cached under the same stamp, so polling a file
    // that cannot be read does not re-read and re-error every call.
    match load(directory) {
        Ok(saved) => {
            cache_store(cache, &path, &saved, stamp);
            Ok(saved)
        }
        Err(error) => {
            cache_store(cache, &path, &Saved::default(), stamp);
            Err(error)
        }
    }
}

/// The saved notices and dismissals. A file that is not valid JSON counts as
/// empty, so it is replaced by the next save instead of blocking every dismiss.
fn load(directory: &Path) -> Result<Saved> {
    let path = directory.join(FILE);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            tracing::warn!(path = %path.display(), %error, "the host's saved warnings are damaged; starting from none");
            Saved::default()
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Saved::default()),
        Err(error) => Err(error).with_context(|| format!("{}", path.display())),
    }
}

/// Raises the saved one-time notices again.
pub fn restore(directory: &Path, warnings: &Warnings) {
    match load(directory) {
        Ok(saved) => {
            for (code, message) in &saved.notices {
                warnings.set(code, message);
            }
        }
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "the host's saved warnings could not be read")
        }
    }
}

fn write_saved(directory: &Path, saved: &Saved) -> Result<()> {
    let path = directory.join(FILE);
    butterpollo_session::state::write_json(&path, saved)?;
    cache_store(&SAVED_CACHE, &path, saved, written_stamp(&path));
    Ok(())
}

/// Raises a one-time notice and saves it until the console dismisses it. A notice
/// that cannot be saved still shows until the host stops.
pub fn notice(directory: &Path, warnings: &Warnings, code: &str, message: &str) {
    warnings.set(code, message);
    let _file = FILE_LOCK.lock().unwrap();
    let saved = load(directory).and_then(|mut saved| {
        saved.notices.insert(code.into(), message.into());
        saved.dismissed.remove(code);
        write_saved(directory, &saved)
    });
    if let Err(error) = saved {
        tracing::warn!(code, error = %format!("{error:#}"), "the host warning could not be saved; it shows until the host stops");
    }
}

/// Says that an earlier host crashed, and in whose module, until the console dismisses it.
/// Older than a week, Troubleshoot has no report for it any more and it says nothing.
pub fn crashed(
    directory: &Path,
    warnings: &Warnings,
    crash: &butterpollo_win_io::crash::Crashed,
    now_ms: u64,
) {
    if now_ms.saturating_sub(crash.stamp) > crate::maintenance::REPORTED_FOR.as_millis() as u64 {
        return;
    }
    let module = crash
        .place
        .as_ref()
        .filter(|place| !place.own)
        .and_then(|place| place.module.as_deref());
    let message = match module {
        Some(module) => format!(
            "Rubylight crashed in {module} and was started again. If this comes back, download the support bundle under Help and report it."
        ),
        None => "Rubylight crashed and was started again. If this comes back, download the support bundle under Help and report it.".into(),
    };
    notice(directory, warnings, CRASHED, &message);
}

/// Says which apps' covers are on a network or device path, which the host does not open
/// ([`butterpollo_session::network_path`]): they show the default cover until the image is copied
/// to this PC. Cleared when no app has one.
pub fn network_covers(warnings: &Warnings, apps: &[butterpollo_session::state::App]) {
    let names = butterpollo_session::catalog::network_covers(apps);
    if names.is_empty() {
        warnings.clear(NETWORK_COVER);
        return;
    }
    let shown = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    let more = match names.len() {
        0..=3 => String::new(),
        n => format!(" and {} more", n - 3),
    };
    let message = format!(
        r"The cover of {shown}{more} is on a network path (\\server\share) or a device path, which the host does not open: it would sign in to that computer with this PC's account. The app shows the default cover; copy the image to this PC and choose it again in the app's settings."
    );
    tracing::warn!(apps = names.len(), "{message}");
    warnings.set(NETWORK_COVER, message);
}

/// Says which GPU Graphics card on Automatic streams on while Windows lists
/// another first ([`butterpollo_win_graphics::capture::automatic_switch`]),
/// where streams rendered before; gone as soon as `config` chooses a GPU. A
/// plain warning: dismissed, it stays hidden until it names another GPU.
pub fn automatic_gpu(warnings: &Warnings, config: &butterpollo_config::config::Config) {
    show_automatic_gpu(
        warnings,
        config,
        butterpollo_win_graphics::capture::automatic_switch(),
    );
}

fn show_automatic_gpu(
    warnings: &Warnings,
    config: &butterpollo_config::config::Config,
    switched: Option<String>,
) {
    let chosen =
        !config.get("adapter_name", "").is_empty() || !config.get("adapter_pnp_id", "").is_empty();
    match switched.filter(|_| !chosen) {
        Some(gpu) => warnings.set(
            AUTOMATIC_GPU,
            format!(
                "Graphics card is on Automatic, so Rubylight streams from {gpu} rather than the GPU Windows lists first, unless the streamed display is connected to another AMD, NVIDIA or Intel GPU. To stream on another GPU, choose it under Graphics card in Settings."
            ),
        ),
        None => warnings.clear(AUTOMATIC_GPU),
    }
}

/// Says that games on the virtual display run faster than the stream, where neither RTSS nor the
/// graphics driver can hold them ([`Policy::uncapped`]), and takes it back once a stream has a
/// limiter. A plain warning: dismissed once, it never shows again.
pub fn games_uncapped(warnings: &Warnings, policy: &Policy) {
    // On Linux Rubylight brings its own limiter, and the Troubleshoot page says if it is gone.
    if policy.uncapped && cfg!(windows) {
        warnings.set(
            GAMES_UNCAPPED,
            "This PC has no frame limiter Rubylight can use, so games on the virtual display may draw more pictures than the stream shows. That can make motion less even. Install RivaTuner Statistics Server (RTSS), or set a frame limit in the game.",
        );
    } else if policy.enabled {
        warnings.clear(GAMES_UNCAPPED);
    }
}

/// The current warnings without those the console dismissed at this text.
pub fn visible(directory: &Path, warnings: &Warnings) -> Vec<Warning> {
    let dismissed = load_cached(directory)
        .map(|saved| saved.dismissed)
        .unwrap_or_default();
    let mut entries = warnings.snapshot();
    if cfg!(target_os = "macos") {
        entries.retain(|warning| {
            !matches!(
                warning.code.as_str(),
                FIREWALL
                    | FIREWALL_RULES
                    | AUTOMATIC_GPU
                    | GAMES_UNCAPPED
                    | crate::updater::DISPLAY_DRIVER
                    | crate::updater::GAMEPAD_DRIVER
            )
        });
    }
    if let Some(message) = crate::dsu::runtime_warning()
        && !entries.iter().any(|w| w.code == crate::dsu::WARNING)
    {
        entries.push(Warning {
            code: crate::dsu::WARNING.into(),
            message,
        });
    }
    // The same driver once: this one says what is wrong now and has the button.
    if entries
        .iter()
        .any(|w| w.code == crate::gamepad_driver::BROKEN)
    {
        entries.retain(|w| w.code != crate::updater::GAMEPAD_DRIVER);
    }
    entries
        .into_iter()
        .filter(|warning| dismissed.get(&warning.code) != Some(&warning.message))
        .collect()
}

/// Warnings that report a change Rubylight made or what the graphics card can do. The console
/// lists them as good to know (`NOTES` in `host-readiness.ts`); with nothing broken, the tray
/// stays "Ready".
const FOR_INFORMATION: [&str; 13] = [
    CRASHED,
    FOCUS_LEFT_OUT,
    CODEC_LEFT_OUT,
    "settings_retired",
    "nvidia_limiter_retired",
    "display_layout_learned",
    "codec_support",
    "pyrowave_check",
    AUTOMATIC_GPU,
    GAMES_UNCAPPED,
    NETWORK_COVER,
    FIREWALL_PART,
    GAMESCOPE_OLDER,
];

/// What the tray says instead of "Ready", and the console page that helps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub text: String,
    pub page: &'static str,
}

/// What needs a look on this PC, from the warnings the console shows. It reads what the host
/// already found and checks nothing itself.
pub fn problem(directory: &Path, warnings: &Warnings) -> Option<Problem> {
    let mut found = visible(directory, warnings);
    found.retain(|warning| !FOR_INFORMATION.contains(&warning.code.as_str()));
    let [only] = found.as_slice() else {
        return (!found.is_empty()).then(|| Problem {
            text: format!("{} things need a look", found.len()),
            page: PAGE_HOME,
        });
    };
    // As the console titles them (`host-readiness.ts`).
    let title = match only.code.as_str() {
        FIREWALL if cfg!(windows) => "Windows Firewall blocks Rubylight",
        FIREWALL => "a firewall blocks Rubylight",
        crate::updater::UPDATE_FAILED => "the automatic update failed",
        FIREWALL_RULES => "Windows Firewall blocks Rubylight",
        crate::updater::DISPLAY_DRIVER => {
            "the virtual display driver is not set up for this version"
        }
        crate::updater::GAMEPAD_DRIVER => {
            "the virtual gamepad driver is not set up for this version"
        }
        crate::updater::RESTART_WINDOWS => "Restart Windows to finish setup",
        crate::gamepad_driver::BROKEN | crate::gamepad_driver::WAITS => {
            "the virtual gamepad driver doesn't work"
        }
        #[cfg(windows)]
        crate::gamepad_driver::XBOX_UNSEEN | crate::gamepad_driver::XBOX_UNSEEN_SETUP => {
            "games can't see the controller type"
        }
        "video_encoder" => "the video encoder can't start",
        "webrtc_server" => "browser streaming can't start",
        GUEST_PORT => "guest links don't work",
        NATIVE_PORT => "Nightjar's own connection can't start",
        "service_restart_limit" => "Rubylight had stopped",
        _ => "",
    };
    Some(Problem {
        text: if title.is_empty() {
            "Something needs a look".into()
        } else {
            format!("Needs a look: {title}")
        },
        page: if matches!(
            only.code.as_str(),
            crate::updater::UPDATE_FAILED | crate::updater::RESTART_WINDOWS
        ) {
            PAGE_UPDATES
        } else {
            PAGE_HOME
        },
    })
}

/// Hides the current warning `code`, and forgets it if it was a one-time notice. What is left
/// out after a driver crash stays told: hidden, nothing would say why a codec is missing, and
/// its "Try again" would be gone.
pub fn dismiss(directory: &Path, warnings: &Warnings, code: &str) -> Result<()> {
    ensure!(
        !code.starts_with("encoder_crash_"),
        "this warning goes away with Try again or a new graphics driver"
    );
    let current = warnings
        .snapshot()
        .into_iter()
        .find(|w| w.code == code)
        .or_else(|| {
            (code == crate::dsu::WARNING)
                .then(crate::dsu::runtime_warning)
                .flatten()
                .map(|message| Warning {
                    code: crate::dsu::WARNING.into(),
                    message,
                })
        });
    let Some(current) = current else {
        anyhow::bail!("there is no host warning {code:?} to dismiss");
    };
    let _file = FILE_LOCK.lock().unwrap();
    let mut saved = load(directory)?;
    if saved.notices.remove(code).is_some() {
        warnings.clear(code);
    } else {
        saved.dismissed.insert(current.code, current.message);
    }
    write_saved(directory, &saved)
}

/// Takes back the notice `code` once what it reported is over: it is cleared, and neither
/// comes back at the next start nor stays remembered as dismissed.
pub fn withdraw(directory: &Path, warnings: &Warnings, code: &str) {
    warnings.clear(code);
    let _file = FILE_LOCK.lock().unwrap();
    let saved = load(directory).and_then(|mut saved| {
        let notice = saved.notices.remove(code).is_some();
        if !notice && saved.dismissed.remove(code).is_none() {
            return Ok(());
        }
        write_saved(directory, &saved)
    });
    if let Err(error) = saved {
        tracing::warn!(code, error = %format!("{error:#}"), "the host warning could not be taken back; it may show again at the next start");
    }
}

/// Checks the PC's firewall, and goes on while something is in the way: the tray and the console
/// say so all the time, and the player who has just removed the rule must see that it worked.
/// `check` answers with [`firewall`]'s warnings. `again` waits for the next check, false once the
/// host stops.
pub fn watch_firewall(
    warnings: &Warnings,
    mut check: impl FnMut() -> Result<Vec<(&'static str, String)>>,
    mut again: impl FnMut() -> bool,
) {
    let mut in_the_way = false;
    loop {
        match check() {
            Ok(found) => {
                for code in [FIREWALL, FIREWALL_RULES, FIREWALL_PART] {
                    match found.iter().find(|(raised, _)| *raised == code) {
                        Some((_, warning)) => warnings.set(code, warning),
                        None => warnings.clear(code),
                    }
                }
                if found.is_empty() {
                    if in_the_way {
                        tracing::info!("The firewall no longer blocks the host");
                    }
                    return;
                }
                in_the_way = true;
            }
            Err(error) => {
                tracing::debug!(error = %format!("{error:#}"), "The firewall's rules could not be read");
                if !in_the_way {
                    return;
                }
            }
        }
        if !again() {
            return;
        }
    }
}

/// Lets this host through Windows Firewall, because somebody asked on the console. Names the rules
/// it turned off, in the error too, which says what still blocks the host.
#[cfg(windows)]
pub fn allow_through_firewall(
    directory: &Path,
    warnings: &Warnings,
    base_port: u16,
) -> Result<Vec<String>> {
    let mut off = Vec::new();
    butterpollo_win_io::firewall::allow(&std::env::current_exe()?, base_port, &mut off)
        .map_err(|error| still_blocked(error, &off))?;
    tracing::info!("Windows Firewall lets Rubylight through again, as asked on the console");
    withdraw(directory, warnings, FIREWALL_RULES);
    Ok(off)
}

/// The error of a press that failed after it had turned off the rules `off`.
#[cfg(any(windows, test))]
fn still_blocked(error: anyhow::Error, off: &[String]) -> anyhow::Error {
    if off.is_empty() {
        return error;
    }
    let names = off.join(", ");
    anyhow::anyhow!("{error:#}. Turned off before that: {names}.")
}

/// The warnings for what the firewall check found, with their codes: why no device gets through
/// (`blocked`), whether this host can put all of it right when asked (`allowable`), and rules for
/// less than the whole host (`narrower`). Where no rule of Windows Firewall helps, as on Linux and
/// macOS, each reason names its own remedy.
pub fn firewall(
    blocked: &[String],
    allowable: bool,
    narrower: &[String],
) -> Vec<(&'static str, String)> {
    #[cfg(windows)]
    let by_hand = {
        use butterpollo_win_io::firewall::{BLOCKS_ALL, MANAGED};
        !allowable
            && !blocked
                .iter()
                .any(|reason| [BLOCKS_ALL, MANAGED].contains(&reason.as_str()))
    };
    #[cfg(not(windows))]
    let by_hand = false;
    let code = if allowable { FIREWALL_RULES } else { FIREWALL };
    [
        (code, firewall_text(blocked, by_hand)),
        (FIREWALL_PART, firewall_text(narrower, true)),
    ]
    .into_iter()
    .filter_map(|(code, text)| Some((code, text?)))
    .collect()
}

/// What the console says when Rubylight's native protocol UDP port (`base - 5`) cannot be opened.
/// Returns `None` while native ports are off.
pub fn native_port_taken(port: u16, error: &str, enabled: bool) -> Option<String> {
    enabled.then(|| {
        format!(
            "Nightjar's own connection could not listen on UDP port {port}: {error}. Another program may be using the port; choose another Base port in Settings, Network."
        )
    })
}

/// Records the result of binding the native protocol v1 Play UDP endpoint on `port`.
///
/// On success (when `enabled`), publishes `port` in `bound` and clears any prior warning.
/// On bind failure (when `enabled`), clears `bound` to `0` so forwarding and advertisement omit
/// the endpoint everywhere and sets the `native_port` console warning. While `!enabled`, always
/// clears `bound` and the warning without emitting anything.
pub fn record_native_play_bind(
    warnings: &Warnings,
    bound: &std::sync::atomic::AtomicU16,
    port: u16,
    result: Result<(), &str>,
    enabled: bool,
) {
    use std::sync::atomic::Ordering;
    if !enabled {
        bound.store(0, Ordering::Release);
        warnings.clear(NATIVE_PORT);
        return;
    }
    match result {
        Ok(()) => {
            bound.store(port, Ordering::Release);
            warnings.clear(NATIVE_PORT);
        }
        Err(error) => {
            bound.store(0, Ordering::Release);
            if let Some(message) = native_port_taken(port, error, true) {
                warnings.set(NATIVE_PORT, message);
            }
        }
    }
}

/// `by_hand`: nobody but a person can change it, so it says where.
fn firewall_text(problems: &[String], by_hand: bool) -> Option<String> {
    if problems.is_empty() {
        return None;
    }
    // A single value: the console looks it up as a sentence of its own.
    let found = problems.join("; ");
    Some(if by_hand {
        format!(
            "{found}. Devices on the network may not find or reach this PC. In Windows Defender Firewall, open Advanced settings, Inbound Rules, and allow butterpollo.exe or delete the rule that blocks it."
        )
    } else {
        format!("{found}. Devices on the network may not find or reach this PC.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(std::path::PathBuf);
    impl Temp {
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tempdir() -> Result<Temp> {
        let path =
            std::env::temp_dir().join(format!("rubylight-warnings-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path)?;
        Ok(Temp(path))
    }

    #[test]
    fn what_a_driver_crash_left_out_cannot_be_hidden_with_its_try_again() -> Result<()> {
        let directory = tempdir()?;
        let warnings = Warnings::default();
        for code in [FOCUS_LEFT_OUT, CODEC_LEFT_OUT] {
            warnings.set(code, "left out");
            assert!(dismiss(directory.path(), &warnings, code).is_err());
        }
        assert_eq!(visible(directory.path(), &warnings).len(), 2);
        assert_eq!(problem(directory.path(), &warnings), None);
        #[cfg(target_os = "linux")]
        {
            let code = butterpollo_win_graphics::encoder::interrupted::WARNING;
            warnings.set(code, "hardware stopped");
            assert!(dismiss(directory.path(), &warnings, code).is_err());
            assert!(problem(directory.path(), &warnings).is_some());
        }
        Ok(())
    }

    #[test]
    fn a_crash_is_told_once_with_the_module_unless_it_is_rubylights_own() -> Result<()> {
        use butterpollo_win_io::crash::{CrashPlace, Crashed};
        const DAY: u64 = 24 * 60 * 60 * 1000;
        let now = 1_797_538_503_123;
        let crash = |stamp, module: Option<(&str, bool)>| Crashed {
            stamp,
            place: module.map(|(module, own)| CrashPlace {
                rubylight: None,
                code: Some("0xC0000005".into()),
                module: Some(module.into()),
                module_version: None,
                offset: Some("0xd17".into()),
                own,
            }),
        };
        let said = |crash: Crashed| -> Result<Option<String>> {
            let (directory, warnings) = (tempdir()?, Warnings::default());
            crashed(directory.path(), &warnings, &crash, now);
            // The tray stays "Ready": it is over.
            assert_eq!(problem(directory.path(), &warnings), None);
            let restarted = Warnings::default();
            restore(directory.path(), &restarted);
            let shown = visible(directory.path(), &restarted);
            if !shown.is_empty() {
                dismiss(directory.path(), &restarted, CRASHED)?;
                assert!(visible(directory.path(), &restarted).is_empty());
            }
            Ok(shown.into_iter().next().map(|warning| warning.message))
        };
        let driver = said(crash(now - DAY, Some(("nvwgf2umx.dll", false))))?.unwrap();
        assert!(driver.starts_with("Rubylight crashed in nvwgf2umx.dll and was started again."));
        for own in [Some(("butterpollo.exe", true)), None] {
            let text = said(crash(now - DAY, own))?.unwrap();
            assert!(
                text.starts_with("Rubylight crashed and was started again."),
                "{text}"
            );
        }
        assert_eq!(
            said(crash(now - 8 * DAY, Some(("nvwgf2umx.dll", false))))?,
            None
        );
        Ok(())
    }

    #[test]
    fn a_cover_on_a_network_path_is_a_warning_until_no_app_has_one() {
        let warnings = Warnings::default();
        let mut app = butterpollo_session::state::App::desktop();
        app.name = "Shared Game".into();
        app.extra.insert(
            "image-path".into(),
            serde_json::json!(r"\\nas\covers\game.png"),
        );
        network_covers(&warnings, std::slice::from_ref(&app));
        let shown = warnings.snapshot();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].code, NETWORK_COVER);
        assert!(shown[0].message.contains("Shared Game"));
        assert!(shown[0].message.contains(r"\\server\share"));
        app.extra.insert(
            "image-path".into(),
            serde_json::json!(r"Z:\covers\game.png"),
        );
        network_covers(&warnings, &[app]);
        assert!(warnings.snapshot().is_empty());
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn the_gpu_automatic_picks_over_the_first_listed_shows_until_dismissed() -> Result<()> {
        let directory = tempdir()?;
        let warnings = Warnings::default();
        let automatic = butterpollo_config::config::Config::parse("")?;
        let show = |gpu: &str| show_automatic_gpu(&warnings, &automatic, Some(gpu.into()));
        show("AMD Radeon RX 7900 XT");
        let shown = visible(directory.path(), &warnings);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].code, AUTOMATIC_GPU);
        assert!(shown[0].message.contains("AMD Radeon RX 7900 XT"));
        assert!(shown[0].message.contains("under Graphics card"));
        // Every later stream on that GPU: still the one warning, and once
        // dismissed it stays hidden.
        show("AMD Radeon RX 7900 XT");
        assert_eq!(warnings.snapshot().len(), 1);
        dismiss(directory.path(), &warnings, AUTOMATIC_GPU)?;
        show("AMD Radeon RX 7900 XT");
        assert!(visible(directory.path(), &warnings).is_empty());
        // Another GPU is news.
        show("AMD Radeon RX 9070 XT");
        assert_eq!(visible(directory.path(), &warnings).len(), 1);
        // A GPU chosen under Graphics card ends it at once, before any stream.
        let chosen =
            butterpollo_config::config::Config::parse("adapter_name = AMD Radeon RX 9070 XT\n")?;
        show_automatic_gpu(&warnings, &chosen, Some("AMD Radeon RX 9070 XT".into()));
        assert!(warnings.snapshot().is_empty());
        show("AMD Radeon RX 9070 XT");
        show_automatic_gpu(&warnings, &automatic, None);
        assert!(warnings.snapshot().is_empty());
        Ok(())
    }

    #[test]
    fn a_notice_shows_after_a_restart_until_it_is_dismissed() -> Result<()> {
        let directory = tempdir()?;
        let warnings = Warnings::default();
        notice(
            directory.path(),
            &warnings,
            "settings_retired",
            "Replaced old settings",
        );
        // A restart: a new host with no warnings of its own.
        let restarted = Warnings::default();
        restore(directory.path(), &restarted);
        let shown = visible(directory.path(), &restarted);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].message, "Replaced old settings");
        dismiss(directory.path(), &restarted, "settings_retired")?;
        assert!(visible(directory.path(), &restarted).is_empty());
        let again = Warnings::default();
        restore(directory.path(), &again);
        assert!(visible(directory.path(), &again).is_empty());
        Ok(())
    }

    #[test]
    fn a_failed_automatic_update_is_told_on_every_system() -> Result<()> {
        let directory = tempdir()?;
        let warnings = Warnings::default();
        warnings.set(crate::updater::UPDATE_FAILED, "It could not be installed.");
        assert_eq!(visible(directory.path(), &warnings).len(), 1);
        let shown = problem(directory.path(), &warnings).unwrap();
        assert_eq!(shown.text, "Needs a look: the automatic update failed");
        assert_eq!(shown.page, PAGE_UPDATES);
        Ok(())
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn the_tray_names_what_needs_a_look_and_the_page_that_helps() -> Result<()> {
        let directory = tempdir()?;
        let warnings = Warnings::default();
        let now = || problem(directory.path(), &warnings).map(|found| (found.text, found.page));
        assert_eq!(now(), None);
        // Nothing is broken: the console lists these, the tray stays Ready.
        for code in FOR_INFORMATION {
            warnings.set(code, "for information");
        }
        assert_eq!(now(), None);
        warnings.set(FIREWALL, "A rule blocks it.");
        let firewall = if cfg!(windows) {
            "Needs a look: Windows Firewall blocks Rubylight"
        } else {
            "Needs a look: a firewall blocks Rubylight"
        };
        assert_eq!(now(), Some((firewall.into(), PAGE_HOME)));
        warnings.set(crate::updater::UPDATE_FAILED, "It could not be installed.");
        assert_eq!(now(), Some(("2 things need a look".into(), PAGE_HOME)));
        // Dismissed in the console: the tray drops it too.
        dismiss(directory.path(), &warnings, FIREWALL)?;
        assert_eq!(
            now(),
            Some((
                "Needs a look: the automatic update failed".into(),
                PAGE_UPDATES
            ))
        );
        warnings.clear(crate::updater::UPDATE_FAILED);
        warnings.set(crate::updater::GAMEPAD_DRIVER, "Run setup again.");
        assert_eq!(
            now(),
            Some((
                "Needs a look: the virtual gamepad driver is not set up for this version".into(),
                PAGE_HOME
            ))
        );
        // One notice about one driver: what is wrong now goes before what an update left.
        warnings.set(crate::gamepad_driver::BROKEN, "Windows can't start it.");
        assert_eq!(
            now(),
            Some((
                "Needs a look: the virtual gamepad driver doesn't work".into(),
                PAGE_HOME
            ))
        );
        warnings.clear(crate::gamepad_driver::BROKEN);
        warnings.clear(crate::updater::GAMEPAD_DRIVER);
        warnings.set("microphone", "It is in use.");
        assert_eq!(now(), Some(("Something needs a look".into(), PAGE_HOME)));
        Ok(())
    }

    #[test]
    fn a_dismissed_condition_stays_hidden_until_its_text_changes() -> Result<()> {
        let directory = tempdir()?;
        let warnings = Warnings::default();
        warnings.set("codec_support", "AV1 is missing");
        warnings.set("other", "Something else");
        dismiss(directory.path(), &warnings, "codec_support")?;
        let codes = |w: &Warnings| {
            visible(directory.path(), w)
                .into_iter()
                .map(|w| w.code)
                .collect::<Vec<_>>()
        };
        assert_eq!(codes(&warnings), ["other"]);
        // The condition is checked again (the codec probe sets it each pass).
        warnings.set("codec_support", "AV1 is missing");
        assert_eq!(codes(&warnings), ["other"]);
        warnings.set("codec_support", "AV1 and HEVC are missing");
        assert_eq!(codes(&warnings), ["codec_support", "other"]);
        Ok(())
    }

    #[test]
    fn dismisses_at_the_same_time_all_stick() -> Result<()> {
        let directory = tempdir()?;
        let warnings = Warnings::default();
        let codes: Vec<String> = (0..16).map(|i| format!("code_{i}")).collect();
        for code in &codes {
            warnings.set(code, "shown");
        }
        std::thread::scope(|scope| {
            for code in &codes {
                let (directory, warnings) = (directory.path(), &warnings);
                scope.spawn(move || dismiss(directory, warnings, code).unwrap());
            }
        });
        assert!(visible(directory.path(), &warnings).is_empty());
        Ok(())
    }

    #[test]
    fn a_damaged_file_is_replaced_instead_of_blocking_dismiss() -> Result<()> {
        let directory = tempdir()?;
        std::fs::write(directory.path().join(FILE), b"{\"notices\": [trunc")?;
        let warnings = Warnings::default();
        warnings.set("codec_support", "AV1 is missing");
        assert_eq!(visible(directory.path(), &warnings).len(), 1);
        dismiss(directory.path(), &warnings, "codec_support")?;
        assert!(visible(directory.path(), &warnings).is_empty());
        Ok(())
    }

    #[test]
    fn dismissing_a_warning_that_is_not_shown_fails() {
        let directory = tempdir().unwrap();
        let error =
            dismiss(directory.path(), &Warnings::default(), "settings_retired").unwrap_err();
        assert!(error.to_string().contains("settings_retired"), "{error}");
    }

    /// A block rule as the check names it.
    fn blocks(rule: &str) -> String {
        format!("Windows Firewall rule \"{rule}\" blocks incoming connections to the host")
    }

    #[test]
    fn a_firewall_warning_goes_once_the_rule_is_gone() {
        let warnings = Warnings::default();
        let mut found = vec![
            Ok(Vec::new()),
            Err(anyhow::anyhow!("the rules could not be read")),
            Ok(firewall(&[blocks("butterpollo.exe")], false, &[])),
        ];
        let mut waits = 0;
        watch_firewall(
            &warnings,
            || found.pop().expect("no check after the all-clear"),
            || {
                waits += 1;
                assert_eq!(warnings.snapshot()[0].code, FIREWALL, "still blocked");
                true
            },
        );
        assert_eq!(waits, 2);
        assert!(warnings.snapshot().is_empty());
        // Nothing blocks it at the start: one check, as before.
        watch_firewall(&warnings, || Ok(Vec::new()), || panic!("checked again"));
        // The host stops while it is blocked.
        let blocked = || Ok(firewall(&[blocks("butterpollo.exe")], false, &[]));
        watch_firewall(&warnings, blocked, || false);
        assert_eq!(warnings.snapshot().len(), 1);
    }

    /// The console's button is there exactly where pressing it helps.
    #[test]
    fn the_firewall_warning_offers_to_help_only_where_the_host_can() {
        let rule = [blocks("x")];
        let found = firewall(&rule, true, &[]);
        assert_eq!(found[0].0, FIREWALL_RULES);
        assert!(!found[0].1.contains("Inbound Rules"), "{found:?}");
        // Without administrator rights, or with a rule for every program, a person has to do it.
        let found = firewall(&rule, false, &[]);
        assert_eq!(found[0].0, FIREWALL);
        assert_eq!(found[0].1.contains("Inbound Rules"), cfg!(windows));
        // One warning at a time, whichever it is now.
        let warnings = Warnings::default();
        let codes = || -> Vec<_> {
            let raised = warnings.snapshot().into_iter();
            raised.map(|warning| warning.code).collect()
        };
        warnings.set(FIREWALL, "blocks everything");
        watch_firewall(&warnings, || Ok(firewall(&rule, true, &[])), || false);
        assert_eq!(codes(), [FIREWALL_RULES]);
        watch_firewall(&warnings, || Ok(Vec::new()), || false);
        assert!(codes().is_empty());
    }

    /// Where Windows or the company blocks, no rule made here helps, and the text says what does.
    #[cfg(windows)]
    #[test]
    fn a_firewall_no_rule_opens_sends_nobody_to_the_rules() {
        use butterpollo_win_io::firewall::{BLOCKS_ALL, MANAGED};
        for reason in [BLOCKS_ALL, MANAGED] {
            let found = firewall(&[reason.to_owned()], false, &[]);
            let [(code, warning)] = found.as_slice() else {
                panic!("{found:?}");
            };
            assert_eq!(*code, FIREWALL);
            assert!(warning.starts_with(reason), "{warning}");
            assert!(!warning.contains("Inbound Rules"), "{warning}");
        }
    }

    /// Somebody blocked one port or one network on purpose. That is told once, below the checks:
    /// Home and the tray stay ready.
    #[test]
    fn a_narrower_firewall_rule_is_named_without_an_alarm() -> Result<()> {
        let directory = tempdir()?;
        let warnings = Warnings::default();
        let narrower = [
            "Windows Firewall rule \"No TV\" blocks some connections that streams need".to_owned(),
        ];
        watch_firewall(&warnings, || Ok(firewall(&[], false, &narrower)), || false);
        let raised = visible(directory.path(), &warnings);
        assert_eq!(raised.len(), 1);
        assert_eq!(raised[0].code, FIREWALL_PART);
        assert!(raised[0].message.contains("\"No TV\" blocks some"));
        assert!(raised[0].message.contains("Inbound Rules"));
        assert_eq!(problem(directory.path(), &warnings), None);
        // Whoever made it can hide it.
        dismiss(directory.path(), &warnings, FIREWALL_PART)?;
        assert!(visible(directory.path(), &warnings).is_empty());
        Ok(())
    }

    #[test]
    fn a_failed_press_names_the_rules_it_turned_off_before() {
        let refused = || anyhow::anyhow!("access is denied").context("Windows refused");
        let off = ["butterpollo.exe".to_owned(), "Rubylight".to_owned()];
        assert_eq!(
            still_blocked(refused(), &off).to_string(),
            "Windows refused: access is denied. Turned off before that: butterpollo.exe, Rubylight."
        );
        let nothing = still_blocked(refused(), &[]);
        assert_eq!(format!("{nothing:#}"), "Windows refused: access is denied");
    }

    #[test]
    fn a_firewall_block_rule_becomes_a_warning_with_the_fix() {
        assert_eq!(firewall(&[], false, &[]), []);
        let found = firewall(&[blocks("butterpollo.exe")], false, &[]);
        let warning = &found[0].1;
        assert!(warning.starts_with(
            "Windows Firewall rule \"butterpollo.exe\" blocks incoming connections to the host."
        ));
        assert_eq!(
            warning.contains("Inbound Rules"),
            !cfg!(any(target_os = "linux", target_os = "macos"))
        );
        let none =
            "No Windows Firewall rule allows incoming connections to the host on this network";
        let found = firewall(&[none.to_owned()], false, &[]);
        assert!(found[0].1.starts_with(none), "{found:?}");
    }

    #[test]
    fn visible_uses_cached_dismissals_until_file_changes() -> Result<()> {
        let directory = tempdir()?;
        let warnings = Warnings::default();
        warnings.set("codec_support", "AV1 missing");
        dismiss(directory.path(), &warnings, "codec_support")?;
        assert!(visible(directory.path(), &warnings).is_empty());

        // Rewrite `warnings.json` directly on disk to prove visible() refreshes when the stamp changes.
        std::fs::write(directory.path().join(FILE), b"{}")?;
        assert_eq!(visible(directory.path(), &warnings).len(), 1);
        Ok(())
    }

    #[test]
    fn an_unreadable_warnings_file_is_cached_until_it_changes() -> Result<()> {
        let directory = tempdir()?;
        // Other tests poll their own profiles and can evict the single shared entry.
        let cache = Mutex::new(None);
        // A directory where the file belongs: reading it fails.
        std::fs::create_dir(directory.path().join(FILE))?;
        // The first load reports the failure...
        assert!(load_with_cache(directory.path(), &cache).is_err());
        // ...and the unchanged file's failure is cached: the same stamp
        // answers with the empty fallback instead of re-reading.
        let cached = load_with_cache(directory.path(), &cache)?;
        assert!(cached.notices.is_empty() && cached.dismissed.is_empty());
        // Replacing it with a readable file (a new stamp) is picked up.
        std::fs::remove_dir(directory.path().join(FILE))?;
        std::fs::write(
            directory.path().join(FILE),
            br#"{"dismissed":{"codec_support":"AV1 missing"}}"#,
        )?;
        let loaded = load_with_cache(directory.path(), &cache)?;
        assert_eq!(
            loaded.dismissed.get("codec_support").map(String::as_str),
            Some("AV1 missing")
        );
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn uncapped_games_are_told_once_and_forgotten_with_a_limiter() {
        use butterpollo_media_policy::framegen::Rate;
        let directory = tempdir().unwrap();
        let warnings = Warnings::default();
        let config = butterpollo_config::config::Config::default();
        let stream = |limiter: bool| {
            let policy = Policy::resolve(&config, Rate(60_000), true, "none", false).unwrap();
            games_uncapped(&warnings, &policy.with_provider_available(limiter));
            visible(directory.path(), &warnings).len()
        };
        assert_eq!((stream(true), stream(false), stream(false)), (0, 1, 1));
        // It is about a missing program, not about something broken.
        assert_eq!(problem(directory.path(), &warnings), None);
        dismiss(directory.path(), &warnings, GAMES_UNCAPPED).unwrap();
        assert_eq!(stream(false), 0, "a dismissed one stays away");
        assert_eq!((stream(true), stream(false)), (0, 0));
    }

    #[test]
    fn native_port_taken_warning_is_gated_and_clears_bound_port_on_failure() -> Result<()> {
        use std::sync::atomic::{AtomicU16, Ordering};
        let directory = tempdir()?;
        let warnings = Warnings::default();
        let bound = AtomicU16::new(0);
        assert_eq!(native_port_taken(47984, "in use", false), None);

        // Off: neither Ok nor Err exposes a port or sets a warning.
        record_native_play_bind(&warnings, &bound, 47984, Ok(()), false);
        assert_eq!(bound.load(Ordering::Acquire), 0);
        record_native_play_bind(&warnings, &bound, 47984, Err("in use"), false);
        assert_eq!(bound.load(Ordering::Acquire), 0);
        assert_eq!(problem(directory.path(), &warnings), None);

        for (base, expected_udp) in [(47989u16, 47984u16), (48989, 48984)] {
            let port = butterpollo_config::config::Ports::from_base(base).https;
            assert_eq!(port, expected_udp);
            record_native_play_bind(&warnings, &bound, port, Ok(()), true);
            assert_eq!(bound.load(Ordering::Acquire), expected_udp);
            assert_eq!(problem(directory.path(), &warnings), None);

            // Bind failure clears the bound port so callers omit it everywhere and sets the warning.
            record_native_play_bind(&warnings, &bound, port, Err("address in use"), true);
            assert_eq!(bound.load(Ordering::Acquire), 0);
            let found = problem(directory.path(), &warnings).unwrap();
            assert_eq!(
                found.text,
                "Needs a look: Nightjar's own connection can't start"
            );
            let shown = visible(directory.path(), &warnings);
            assert_eq!(shown.len(), 1);
            assert_eq!(shown[0].code, NATIVE_PORT);
            assert!(shown[0].message.contains(&format!("UDP port {expected_udp}")));
            assert!(shown[0].message.contains("Another program may be using the port"));

            // Recovery clears the warning again.
            record_native_play_bind(&warnings, &bound, port, Ok(()), true);
            assert_eq!(bound.load(Ordering::Acquire), expected_udp);
            assert_eq!(problem(directory.path(), &warnings), None);
        }
        Ok(())
    }
}
