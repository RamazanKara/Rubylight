//! Rubylight's virtual gamepad driver when it is gone or doesn't start: Home, the tray and the
//! log say so, and a person sets it up again with one click.
//!
//! The service sets up a missing driver by itself, once a day (rust/service/src/driver_watch.rs).
//! This is for when that didn't help, and for a driver that is there and doesn't run. The host
//! only looks: nothing is set up without the click, and then by setup's own
//! `--repair-drivers --now`, which refuses while something streams.

use crate::state::Shared;
use butterpollo_session::session::Warnings;
use butterpollo_win_io::input::GamepadDriver;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

/// Gone or not running. The console offers to set it up again.
pub const BROKEN: &str = "gamepad_driver_broken";
/// Switched off, or Windows must restart: setup can't help with either.
pub const WAITS: &str = "gamepad_driver_waits";
/// The PC-wide controller type is an Xbox one that this Windows can't show to games.
pub const XBOX_UNSEEN: &str = "gamepad_xbox_unseen";
/// The same with a gamepad driver too old for the type that games see.
pub const XBOX_UNSEEN_SETUP: &str = "gamepad_xbox_unseen_setup";
/// How long it has to be so before anybody is told, and how often the host looks again. The
/// service waits as long before it sets up a missing driver.
const AGAIN: Duration = Duration::from_secs(60);

const REPAIR_NONE: u8 = 0;
const REPAIR_GAMEPAD: u8 = 1;
const REPAIR_DISPLAY: u8 = 2;

#[derive(Default)]
pub struct Driver {
    /// A thread looks every [`AGAIN`] until the driver works.
    watching: AtomicBool,
    /// Single lock for both driver repairs (`REPAIR_NONE`, `REPAIR_GAMEPAD`, `REPAIR_DISPLAY`).
    repair_lock: AtomicU8,
    last: Mutex<Option<Repair>>,
    display_last: Mutex<Option<Repair>>,
}

/// How a repair somebody asked for ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Repair {
    /// Unix time in milliseconds.
    at: u64,
    /// Windows must restart to finish.
    restart: bool,
    /// Why it failed.
    error: Option<String>,
}

/// Clears its flag on the way out, also after a panic.
struct Running(Shared, fn(&Driver) -> &AtomicBool);
impl Running {
    /// None: it runs already.
    fn start(h: &Shared, flag: fn(&Driver) -> &AtomicBool) -> Option<Self> {
        (!flag(&h.gamepad_driver).swap(true, Ordering::AcqRel)).then(|| Self(h.clone(), flag))
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.1(&self.0.gamepad_driver).store(false, Ordering::Release);
    }
}

/// Single-lock guard shared by virtual gamepad and virtual display repairs so both can never race
/// onto setup's lock at the same time. Clears on drop, including on panic.
struct RepairGuard(Shared);
impl RepairGuard {
    fn start(h: &Shared, kind: u8) -> Result<Self, String> {
        match h.gamepad_driver.repair_lock.compare_exchange(
            REPAIR_NONE,
            kind,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(Self(h.clone())),
            Err(REPAIR_DISPLAY) => {
                Err("The virtual display driver is already being set up.".into())
            }
            Err(_) => Err("The gamepad driver is already being set up.".into()),
        }
    }
}
impl Drop for RepairGuard {
    fn drop(&mut self) {
        self.0
            .gamepad_driver
            .repair_lock
            .store(REPAIR_NONE, Ordering::Release);
    }
}

/// Looks at the driver, and follows it for as long as it doesn't work. Costs a moment while it
/// does. Only for the installed host whose settings need this driver.
pub fn look(h: &Shared) {
    use butterpollo_win_io::input::{PrivatePads, xbox_driver_missing};
    tell_xbox(h, xbox_driver_missing, PrivatePads::lately);
    if !concerns(h) {
        clear(&h.warnings);
        return;
    }
    if butterpollo_win_io::input::gamepad_driver() == GamepadDriver::Works {
        works(&h.directory, &h.warnings);
        return;
    }
    let Some(watching) = Running::start(h, |driver| &driver.watching) else {
        return;
    };
    let h = h.clone();
    let started = std::thread::Builder::new()
        .name("gamepad-driver".into())
        .spawn(move || {
            let _watching = watching;
            follow(
                &h.directory,
                &h.warnings,
                butterpollo_win_io::input::gamepad_driver,
                || why(&h),
                || {
                    std::thread::sleep(AGAIN);
                    !h.stop.load(Ordering::Acquire) && concerns(&h)
                },
            );
        });
    if let Err(error) = started {
        tracing::warn!(%error, "the virtual gamepad driver can't be watched");
    }
}

/// Says that games can't see the PC-wide controller type somebody chose, where `missing` is
/// Windows' driver for it. Automatic takes another by itself, and a stream says it of a type
/// chosen for a device or a game. The console offers the type games see with one click, so the
/// gamepad driver must have it (`offered`).
fn tell_xbox(h: &Shared, missing: impl FnOnce() -> bool, offered: impl FnOnce() -> bool) {
    use butterpollo_input_policy::{input_policy::gamepad_profile, xinput_players::is_xbox};
    let chosen = {
        let config = h.config.read().unwrap();
        config.boolean("controller", true)
            && is_xbox(gamepad_profile(config.get("gamepad", "auto")))
    };
    let now = (chosen && missing()).then(|| {
        if offered() {
            (
                XBOX_UNSEEN,
                "The virtual controller type is an Xbox One or Xbox Series controller, but this Windows has no driver for them, so games can't see it. Windows Server comes without that driver.",
            )
        } else {
            (
                XBOX_UNSEEN_SETUP,
                "The virtual controller type is an Xbox One or Xbox Series controller, but this Windows has no driver for them, so games can't see it. The installed gamepad driver is too old for the type that needs no such driver. Run Rubylight setup again, then choose Automatic.",
            )
        }
    });
    for code in [XBOX_UNSEEN, XBOX_UNSEEN_SETUP] {
        match now {
            Some((now, text)) if now == code => h.warnings.set(code, text),
            _ => crate::host_warnings::withdraw(&h.directory, &h.warnings, code),
        }
    }
}

/// [`look`] beside a launch, which doesn't wait for it.
pub fn look_beside(h: &Shared) {
    let h = h.clone();
    std::thread::spawn(move || look(&h));
}

/// Whether this host's controllers need the driver, and nobody left it out at install.
fn concerns(h: &Shared) -> bool {
    if !butterpollo_win_io::service::is_installed_host(&h.directory) {
        return false;
    }
    let config = h.config.read().unwrap();
    needed(
        config.boolean("controller", true),
        config.get("gamepad", "auto"),
    ) && !left_out(&h.directory)
}
fn needed(controllers: bool, pad: &str) -> bool {
    use butterpollo_input_policy::input_policy::{
        USBIP_DUALSENSE, USBIP_SWITCH2, VIGEM_DS4, VIGEM_X360, gamepad_profile,
    };
    // These come from ViGEmBus and usbip-win2, whatever happens to this driver.
    let others = [VIGEM_X360, VIGEM_DS4, USBIP_DUALSENSE, USBIP_SWITCH2];
    controllers && !others.contains(&gamepad_profile(pad))
}
/// Setup's record of a driver somebody left out (rust/setup/src/install/driver_repair.rs).
fn left_out(directory: &Path) -> bool {
    butterpollo_session::state::load_json(&directory.join("driver-repair.json"), Value::Null)
        .is_ok_and(|record| record["gamepad"]["declined"] == true)
}

/// Setup's record of the virtual display driver left out with `--no-display-driver`.
fn display_left_out(directory: &Path) -> bool {
    butterpollo_session::state::load_json(&directory.join("driver-repair.json"), Value::Null)
        .is_ok_and(|record| record["declined"] == true)
}

/// Why the last repair failed, else what setup noted when it installed the driver.
fn why(h: &Shared) -> Option<String> {
    let last = h.gamepad_driver.last.lock().unwrap().clone();
    last.and_then(|repair| repair.error)
        .or_else(butterpollo_win_io::input::gamepad_driver_problem)
}

/// Tells of a driver that still doesn't work at the second look, and follows it until it does.
/// `again` waits for the next look, false once the host stops.
fn follow(
    directory: &Path,
    warnings: &Warnings,
    mut read: impl FnMut() -> GamepadDriver,
    why: impl Fn() -> Option<String>,
    mut again: impl FnMut() -> bool,
) {
    let mut seen = None;
    loop {
        let now = read();
        match now {
            GamepadDriver::Works => {
                works(directory, warnings);
                return;
            }
            // Nothing to follow, or no news.
            GamepadDriver::Unknown if seen.is_none() => return,
            GamepadDriver::Unknown => {}
            _ if seen.is_some() => tell(warnings, now, why().as_deref()),
            _ => {}
        }
        if now != GamepadDriver::Unknown {
            seen = Some(now);
        }
        if !again() {
            return;
        }
    }
}

/// Whether it said anything until now.
fn clear(warnings: &Warnings) -> bool {
    let told = (warnings.snapshot().iter())
        .any(|warning| [BROKEN, WAITS].contains(&warning.code.as_str()));
    warnings.clear(BROKEN);
    warnings.clear(WAITS);
    told
}
/// Whoever dismissed the notice hears of it again when the driver breaks another time.
fn works(directory: &Path, warnings: &Warnings) {
    if clear(warnings) {
        tracing::info!("the virtual gamepad driver works again");
    }
    for code in [BROKEN, WAITS] {
        crate::host_warnings::withdraw(directory, warnings, code);
    }
}
/// Says it on Home, which also writes it into the log, once until it changes.
fn tell(warnings: &Warnings, state: GamepadDriver, why: Option<&str>) {
    if let Some((code, message)) = warning(state, why) {
        warnings.clear(if code == BROKEN { WAITS } else { BROKEN });
        warnings.set(code, message);
    }
}

fn warning(state: GamepadDriver, why: Option<&str>) -> Option<(&'static str, String)> {
    let message = match state {
        GamepadDriver::Works | GamepadDriver::Unknown => return None,
        GamepadDriver::Off => {
            return Some((
                WAITS,
                "Rubylight Virtual Gamepad is switched off in Windows, so controllers don't work in games. Enable it in Device Manager under System devices.".into(),
            ));
        }
        GamepadDriver::NeedsRestart => {
            return Some((
                WAITS,
                "Controllers don't work in games until Windows has restarted: it has to finish setting up the virtual gamepad driver.".into(),
            ));
        }
        GamepadDriver::Missing => match why {
            Some(why) => format!(
                "The virtual gamepad driver is missing on this PC, so controllers don't work in games. Setup said: {why}"
            ),
            None => "The virtual gamepad driver is missing on this PC, so controllers don't work in games.".into(),
        },
        GamepadDriver::Broken(code) => match why {
            Some(why) => format!(
                "Windows can't start the virtual gamepad driver (code {code}), so controllers don't work in games. Setup said: {why}"
            ),
            None => format!(
                "Windows can't start the virtual gamepad driver (code {code}), so controllers don't work in games."
            ),
        },
    };
    Some((BROKEN, message))
}

/// Which native controller transport this PC will use under the current settings.
/// Never switches existing `usbip-win2` or VHF DualSense hosts silently: `rubylight_vhid` is
/// reported only when `usbip-win2` is absent, `rubylight_vhid` is present, and the player
/// explicitly opted in (`native_hid_pads = true`).
pub fn controller_path(
    configured: &str,
    usbip_available: bool,
    vhid_available: bool,
    native_hid_opted_in: bool,
) -> &'static str {
    use butterpollo_input_policy::input_policy::{
        USBIP_DUALSENSE, USBIP_SWITCH2, VIGEM_DS4, VIGEM_X360, XINPUT_X360, gamepad_profile,
    };
    match gamepad_profile(configured) {
        USBIP_DUALSENSE | USBIP_SWITCH2 => "usbip-win2",
        VIGEM_X360 | VIGEM_DS4 => "vigem",
        XINPUT_X360 => "xinput",
        0 => {
            if usbip_available {
                "usbip-win2"
            } else if vhid_available && native_hid_opted_in {
                "rubylight_vhid"
            } else {
                "vhf"
            }
        }
        _ => "vhf",
    }
}

/// The driver's state and the last repair, for the console.
pub fn status(h: &Shared) -> Value {
    let (configured, native_hid_opted_in) = {
        let config = h.config.read().unwrap();
        (
            config.get("gamepad", "auto").to_owned(),
            butterpollo_input_policy::input_policy::NATIVE_HID_PADS_ENABLED
                && config.boolean("native_hid_pads", false),
        )
    };
    let usbip_available = butterpollo_win_io::input::usbip_available();
    let native_hid_driver = butterpollo_win_io::input::vhid_driver_present();
    json!({
        "status": true,
        "repairing": h.gamepad_driver.repair_lock.load(Ordering::Acquire) == REPAIR_GAMEPAD,
        "works": butterpollo_win_io::input::gamepad_driver() == GamepadDriver::Works,
        "last": *h.gamepad_driver.last.lock().unwrap(),
        "usbip_available": usbip_available,
        "native_hid_driver": native_hid_driver,
        "native_hid_pads": native_hid_opted_in,
        "controller_path": controller_path(
            &configured,
            usbip_available,
            native_hid_driver,
            native_hid_opted_in,
        ),
    })
}

/// Has setup set the driver up again, because somebody asked. Returns at once; [`status`] says how
/// it went.
pub fn repair(h: &Shared) -> Result<(), String> {
    if !butterpollo_win_io::service::is_installed_host(&h.directory) {
        return Err("Only the installed Rubylight can set up its drivers.".into());
    }
    if left_out(&h.directory) {
        return Err(
            "The virtual gamepad driver was left out when Rubylight was installed. Run the Rubylight installer to include it."
                .into(),
        );
    }
    let setup = std::env::current_exe()
        .ok()
        .and_then(|host| Some(host.parent()?.join("uninstall.exe")))
        .filter(|setup| setup.is_file())
        .ok_or("Rubylight's setup is missing in its folder. Run the Rubylight installer again.")?;
    repair_with(
        h,
        move || run_setup(&setup),
        butterpollo_win_io::input::gamepad_driver,
    )
}

fn repair_with(
    h: &Shared,
    setup: impl FnOnce() -> Repair + Send + 'static,
    read: impl Fn() -> GamepadDriver + Send + 'static,
) -> Result<(), String> {
    // Setup asks the host once more before it touches the driver.
    if let Err(busy) = crate::power_action::idle_or_busy(h) {
        let busy = busy.message();
        return Err(format!(
            "{busy} The driver can be set up once nothing runs."
        ));
    }
    let running = RepairGuard::start(h, REPAIR_GAMEPAD)?;
    let h = h.clone();
    std::thread::spawn(move || {
        let _running = running;
        tracing::info!("setting up the virtual gamepad driver again, as asked on the console");
        let mut done = setup();
        let state = read();
        let broken = matches!(state, GamepadDriver::Missing | GamepadDriver::Broken(_));
        if broken && done.error.is_none() && !done.restart {
            done.error = Some("Windows still doesn't start the driver.".into());
        }
        match &done.error {
            Some(error) => tracing::warn!(%error, "the virtual gamepad driver was not set up"),
            None => tracing::info!(
                restart = done.restart,
                "the virtual gamepad driver was set up"
            ),
        }
        let why = done.error.clone();
        let ok = done.error.is_none() && !done.restart;
        *h.gamepad_driver.last.lock().unwrap() = Some(done);
        // Somebody is waiting for it: no second look first.
        if state == GamepadDriver::Works {
            works(&h.directory, &h.warnings);
            if ok {
                crate::host_warnings::withdraw(
                    &h.directory,
                    &h.warnings,
                    crate::updater::GAMEPAD_DRIVER,
                );
            }
        } else {
            tell(&h.warnings, state, why.as_deref());
        }
        h.wake_maintenance();
        look(&h);
    });
    Ok(())
}

/// The virtual display driver's repair state, for Home's "Repair".
pub fn display_status(h: &Shared) -> Value {
    json!({
        "status": true,
        "repairing": h.gamepad_driver.repair_lock.load(Ordering::Acquire) == REPAIR_DISPLAY,
        "works": butterpollo_win_display::display::virtual_display_status()["ready"]
            .as_bool()
            .unwrap_or(false),
        "last": *h.gamepad_driver.display_last.lock().unwrap(),
    })
}

/// Has setup set the virtual display driver up again, because somebody asked.
pub fn repair_display(h: &Shared) -> Result<(), String> {
    if !butterpollo_win_io::service::is_installed_host(&h.directory) {
        return Err("Only the installed Rubylight can set up its drivers.".into());
    }
    if display_left_out(&h.directory) {
        return Err(
            "The virtual display driver was left out when Rubylight was installed. Run the Rubylight installer to include it."
                .into(),
        );
    }
    let setup = std::env::current_exe()
        .ok()
        .and_then(|host| Some(host.parent()?.join("uninstall.exe")))
        .filter(|setup| setup.is_file())
        .ok_or("Rubylight's setup is missing in its folder. Run the Rubylight installer again.")?;
    repair_display_with(
        h,
        move || run_display_setup(&setup),
        || {
            butterpollo_win_display::display::virtual_display_status()["ready"]
                .as_bool()
                .unwrap_or(false)
        },
    )
}

fn repair_display_with(
    h: &Shared,
    setup: impl FnOnce() -> Repair + Send + 'static,
    ready: impl Fn() -> bool + Send + 'static,
) -> Result<(), String> {
    if let Err(busy) = crate::power_action::idle_or_busy(h) {
        let busy = busy.message();
        return Err(format!(
            "{busy} The driver can be set up once nothing runs."
        ));
    }
    let running = RepairGuard::start(h, REPAIR_DISPLAY)?;
    let h = h.clone();
    std::thread::spawn(move || {
        let _running = running;
        tracing::info!("setting up the virtual display driver again, as asked on the console");
        let mut done = setup();
        if done.error.is_none() && !done.restart && !ready() {
            done.error = Some("Windows still doesn't start the driver.".into());
        }
        match &done.error {
            Some(error) => tracing::warn!(%error, "the virtual display driver was not set up"),
            None => tracing::info!(
                restart = done.restart,
                "the virtual display driver was set up"
            ),
        }
        let ok = done.error.is_none() && !done.restart;
        *h.gamepad_driver.display_last.lock().unwrap() = Some(done);
        if ok {
            crate::host_warnings::withdraw(
                &h.directory,
                &h.warnings,
                crate::updater::DISPLAY_DRIVER,
            );
        }
        h.wake_maintenance();
    });
    Ok(())
}

/// `uninstall.exe` is setup itself. It has no window here: the console shows how it went.
fn run_setup(setup: &Path) -> Repair {
    run_driver_setup(setup, "gamepad", &[SETUP_FAILED])
}

fn run_display_setup(setup: &Path) -> Repair {
    run_driver_setup(
        setup,
        "display",
        &[DISPLAY_SETUP_FAILED, VIRTUAL_DISPLAY_SETUP_FAILED],
    )
}

fn run_driver_setup(setup: &Path, driver: &str, prefixes: &[&str]) -> Repair {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let output = Command::new(setup)
        // Setup outlives a host that ends meanwhile.
        .creation_flags(0x0100_0000 | 0x0800_0000)
        .args([
            "--repair-drivers",
            "--driver",
            driver,
            "--now",
            "--quiet",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(output) => ended_with(output.status.code(), &output.stdout, prefixes),
        Err(error) => failed(format!("Setup could not start ({error}).")),
    }
}
/// How setup starts and ends what it says of a driver that failed (rust/setup/src/install/drivers.rs).
const SETUP_FAILED: &str = "The virtual gamepad driver could not be set up: ";
const DISPLAY_SETUP_FAILED: &str = "The Rubylight display driver could not be set up: ";
const VIRTUAL_DISPLAY_SETUP_FAILED: &str = "The virtual display driver could not be set up: ";
const SETUP_ADVICE: &str = "The Rubylight service tries again within a day";
/// What setup's exit code and its answer mean.
#[cfg(test)]
fn ended(code: Option<i32>, said: &[u8]) -> Repair {
    ended_with(code, said, &[SETUP_FAILED])
}
fn ended_with(code: Option<i32>, said: &[u8], prefixes: &[&str]) -> Repair {
    /// ERROR_SUCCESS_REBOOT_REQUIRED
    const RESTART: i32 = 3010;
    let said = String::from_utf8_lossy(said);
    // Only the reason: that the driver failed and how to try again, the console says itself.
    let said = said.trim();
    let said = prefixes
        .iter()
        .find_map(|prefix| said.strip_prefix(prefix))
        .unwrap_or(said);
    let said = said.split(SETUP_ADVICE).next().unwrap_or(said).trim();
    match code {
        Some(0 | RESTART) => Repair {
            at: now(),
            restart: code == Some(RESTART),
            error: None,
        },
        _ if !said.is_empty() => failed(said.to_owned()),
        code => failed(format!(
            "Setup ended with exit code {}.",
            code.unwrap_or(-1)
        )),
    }
}
fn failed(error: String) -> Repair {
    Repair {
        at: now(),
        restart: false,
        error: Some(error),
    }
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests;
