//! Wake-on-LAN address discovery, and keeping the Mac and its screen awake for a stream. No
//! hardware wake settings are changed.
use crate::net;
use anyhow::{Result, bail};
use butterpollo_session::wake::{Adapter, ApplyReport, FixPlan, Medium, NicReport, SystemFacts};
use objc2_core_foundation::CFString;
use rubylight_mac_display::awake::{self, Hold};
use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

pub fn default_route_source() -> Result<Option<IpAddr>> {
    // A connected UDP socket performs route selection without transmitting.
    Ok(net::source(([8, 8, 8, 8], 9).into())
        .or_else(|| net::source(([0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888], 9).into())))
}
pub fn adapters() -> Result<Vec<Adapter>> {
    let primary = default_route_source()?;
    Ok(net::interfaces()?
        .into_iter()
        .map(|item| {
            let medium = if !item.hardware {
                Medium::Other
            } else if item.wireless() {
                Medium::Wifi
            } else {
                Medium::Wired
            };
            let ipv4 = item
                .addresses
                .iter()
                .filter_map(|&(ip, prefix)| match ip {
                    IpAddr::V4(ip) => Some((ip, prefix)),
                    _ => None,
                })
                .collect();
            let addresses: Vec<_> = item.addresses.into_iter().map(|(ip, _)| ip).collect();
            let metric = if primary.is_some_and(|ip| addresses.contains(&ip)) {
                0
            } else {
                u32::MAX
            };
            Adapter {
                index: item.index,
                guid: item.name.to_ascii_uppercase(),
                name: item.name,
                mac: item.mac,
                hardware: item.hardware,
                connector: item.hardware,
                medium,
                connected: item.connected,
                metric,
                ipv4,
                addresses,
                ..Default::default()
            }
        })
        .collect())
}
pub fn armed(_adapter: &Adapter) -> Option<bool> {
    None
}
pub fn remember_armed(_armed: impl IntoIterator<Item = (String, bool)>) {}
pub fn on_battery() -> bool {
    // SAFETY: IOKit returns -2.0 for external power and -1.0 while estimating.
    unsafe { IOPSGetTimeRemainingEstimate() != -2.0 }
}
pub const READ_TIMEOUT: Duration = Duration::from_secs(60);
pub const APPLY_TIMEOUT: Duration = Duration::from_secs(180);
pub const SETTINGS_TIMEOUT: Duration =
    Duration::from_secs(READ_TIMEOUT.as_secs() + APPLY_TIMEOUT.as_secs() + 20);
pub fn read_nics() -> Result<NicReport> {
    use butterpollo_session::wake::NicSettings;
    let output = std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "live"])
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "macOS did not report its network wake setting"
    );
    let enabled = network_wake(&String::from_utf8_lossy(&output.stdout));
    // womp is the active power profile's policy. It cannot certify any individual
    // adapter, switch or access point. Only a disabled policy rules out wake.
    Ok(NicReport {
        adapters: adapters()?
            .into_iter()
            .filter(Adapter::physical)
            .map(|adapter| {
                let mut settings = NicSettings {
                    guid: adapter.guid,
                    name: adapter.name,
                    wake_enable: enabled.filter(|on| !on),
                    ..Default::default()
                };
                if let Some(on) = enabled {
                    settings
                        .keywords
                        .insert("*WAKEONMAGICPACKET".into(), u8::from(on).to_string());
                }
                settings
            })
            .collect(),
    })
}

fn network_wake(settings: &str) -> Option<bool> {
    settings.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        match (words.next()?, words.next()?) {
            ("womp", "0") => Some(false),
            ("womp", "1") => Some(true),
            _ => None,
        }
    })
}

#[test]
fn active_profile_wake_distinguishes_off_from_unknown() {
    assert_eq!(network_wake("Currently in use:\n womp 1\n"), Some(true));
    assert_eq!(network_wake(" womp   0"), Some(false));
    assert_eq!(network_wake(" sleep 1\n womp unknown"), None);
}
pub fn apply_nics(_plan: &FixPlan) -> Result<ApplyReport> {
    bail!("Change Wake for network access in System Settings on the Mac")
}
/// Only the wake-settings helper uses this entry point. Keep the
/// unsupported operation in-process instead of launching another host.
pub fn output_within(
    _command: &mut std::process::Command,
    _input: &[u8],
    _timeout: Duration,
) -> Result<(std::process::ExitStatus, String, String)> {
    bail!("Change Wake for network access in System Settings on the Mac")
}
pub fn system_facts() -> Result<SystemFacts> {
    Ok(SystemFacts {
        s3: crate::power::sleep_states()?.s3,
        ..Default::default()
    })
}
pub fn execution_state() -> Result<u32> {
    bail!("Power request inspection isn't available on macOS yet")
}
pub fn slept_ms() -> Result<u64> {
    Ok(crate::power::slept_ms())
}
/// Seconds since the last keyboard or mouse input, a stream's included.
pub fn idle_seconds() -> Result<u32> {
    Ok(since_last_input()?.as_secs() as u32)
}
/// Whether somebody holds a mouse button at the Mac, or used its mouse or keyboard in the last
/// few seconds. A stream's own input is not theirs, but a button it holds counts as well.
pub(crate) fn person_at_the_mac() -> bool {
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGMouseButton};
    let held = [
        CGMouseButton::Left,
        CGMouseButton::Right,
        CGMouseButton::Center,
    ]
    .iter()
    .any(|&button| CGEventSource::button_state(CGEventSourceStateID::CombinedSessionState, button));
    let last_input = since_last_input()
        .ok()
        .and_then(|ago| std::time::Instant::now().checked_sub(ago));
    butterpollo_input_policy::local_use::recent(last_input) || held
}
fn since_last_input() -> Result<Duration> {
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
    /// `kCGAnyInputEventType`, which the bindings leave out.
    const ANY_INPUT: CGEventType = CGEventType(u32::MAX);
    let seconds = CGEventSource::seconds_since_last_event_type(
        CGEventSourceStateID::CombinedSessionState,
        ANY_INPUT,
    );
    anyhow::ensure!(
        seconds.is_finite() && seconds >= 0.0,
        "macOS did not say when the Mac was last used"
    );
    Ok(Duration::from_secs_f64(seconds.min(604_800.0)))
}
pub const IDLE_FAILED: u32 = 0x8000_0000;
pub const IDLE_READ: u32 = 0x4000_0000;
pub fn idle_exit_code() -> u32 {
    idle_seconds().map_or(IDLE_FAILED | 1, |seconds| IDLE_READ | seconds)
}
pub fn suspend() -> Result<()> {
    crate::power::suspend()
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSGetTimeRemainingEstimate() -> f64;
    fn IOPMAssertionCreateWithName(
        kind: &CFString,
        level: u32,
        name: &CFString,
        id: &mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}
struct SystemAwake(u32);
impl Drop for SystemAwake {
    fn drop(&mut self) {
        // SAFETY: this value owns the assertion, which IOKit gave out.
        unsafe { IOPMAssertionRelease(self.0) };
    }
}
enum Held {
    System { _hold: SystemAwake },
    Display { _hold: Hold },
}
/// Keeps the Mac, or its screen too, from sleeping by itself until it is dropped.
pub struct PowerRequest {
    _held: Held,
}
impl PowerRequest {
    pub fn system_required(reason: &str) -> Result<Self> {
        const ON: u32 = 255;
        let kind = CFString::from_static_str("PreventUserIdleSystemSleep");
        let mut id = 0;
        // SAFETY: the strings and the out-pointer live through the call.
        let result =
            unsafe { IOPMAssertionCreateWithName(&kind, ON, &CFString::from_str(reason), &mut id) };
        anyhow::ensure!(result == 0, "macOS would not stay awake ({result:#x})");
        Ok(Self {
            _held: Held::System {
                _hold: SystemAwake(id),
            },
        })
    }
    /// Turns the screen's output on too: macOS draws nothing while it is off.
    pub fn display_required(_reason: &str) -> Result<Self> {
        Ok(Self {
            _held: Held::Display {
                _hold: Hold::new()?,
            },
        })
    }
}
pub const WAKE_IDLE_SECONDS: u32 = 60;
pub fn should_wake(idle_seconds: u32) -> bool {
    idle_seconds >= WAKE_IDLE_SECONDS
}
/// How long the screen's output may take to come on.
const WAKE_WAIT: Duration = Duration::from_secs(4);
/// Turns the screen's output on and waits until displays can be made and captured.
pub fn wake_console(reason: &str) -> Result<()> {
    if !awake::state().asleep {
        return Ok(());
    }
    tracing::info!(reason, "waking the screen");
    let started = Instant::now();
    // Its wake counts as somebody using the Mac, so the screen stays on past this hold.
    let _hold = Hold::new()?;
    while awake::state().asleep {
        anyhow::ensure!(started.elapsed() < WAKE_WAIT, "the Mac's screen stayed off");
        std::thread::sleep(Duration::from_millis(20));
    }
    tracing::info!(
        ms = started.elapsed().as_millis() as u64,
        "the screen is on"
    );
    Ok(())
}
/// Whether the Mac's screen is off.
pub fn screens_off() -> bool {
    awake::state().asleep
}
/// How often it went off. Only Windows' co-op streams ask.
pub fn screens_went_off() -> u64 {
    0
}
/// Windows varies its later attempts; here every attempt is the same.
pub fn wake_console_attempt(reason: &str, _attempt: usize) -> Result<()> {
    wake_console(reason)
}
/// The idle time says nothing here: a Mac's screen may be off right after its last input.
pub fn wake_console_if_idle(reason: &str) -> bool {
    if !awake::state().asleep {
        return false;
    }
    wake_console(reason)
        .inspect_err(|error| {
            tracing::warn!(error = %format!("{error:#}"), "the screen could not be woken");
        })
        .is_ok()
}
