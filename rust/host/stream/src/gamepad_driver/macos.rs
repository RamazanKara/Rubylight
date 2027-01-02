//! Controllers on macOS need the separately installed app MacUSBIP. The host never installs it:
//! it says what is missing, and removes at its start what an earlier host left attached.
use crate::state::Shared;
use serde_json::{Value, json};

pub const BROKEN: &str = "gamepad_driver_broken";
pub const WAITS: &str = "gamepad_driver_waits";

fn problem(h: &Shared) -> Option<String> {
    let pad = {
        let config = h.config.read().unwrap();
        if !config.boolean("controller", true) {
            return None;
        }
        config.get("gamepad", "auto").to_owned()
    };
    butterpollo_win_io::input::check_controller(&pad)
        .err()
        .map(|e| e.to_string())
}

pub fn look(h: &Shared) {
    // A host that crashed with controllers attached left their helpers running.
    butterpollo_win_io::input::clean_up_after_earlier_hosts();
    // The setup reminder belongs to the installed host. Private profiles
    // can still ask for the exact controller status through the console.
    if !butterpollo_win_io::service::is_installed_host(&h.directory) {
        return;
    }
    match problem(h) {
        Some(message) => h.warnings.set(WAITS, &message),
        None => h.warnings.clear(WAITS),
    }
}

pub fn status(h: &Shared) -> Value {
    let reason = problem(h);
    let usbip_available = butterpollo_win_io::input::UsbipDriver::find().is_some();
    json!({
        "status": true,
        "works": reason.is_none(),
        "repairing": false,
        "last": null,
        "problem": reason,
        "usbip_available": usbip_available,
        "native_hid_driver": false,
        "controller_path": "macos",
    })
}

pub fn repair(h: &Shared) -> Result<(), String> {
    Err(problem(h).unwrap_or_else(|| "No controller setup is required.".into()))
}

pub fn display_status(_h: &Shared) -> Value {
    json!({"status": true, "works": false, "repairing": false, "last": null})
}

pub fn repair_display(_h: &Shared) -> Result<(), String> {
    Err("Display driver repair is only available on Windows.".into())
}
