//! Whether a PlayStation controller's speaker belongs to a controller that is plugged into this
//! PC. The host attaches controllers of its own over USB/IP, the virtual DualSense and forwarded
//! ones, and those leave with the stream.

use super::workstation::adapter::{guid, parent, text};
use std::time::{Duration, SystemTime};
use windows::{
    Win32::Devices::{
        DeviceAndDriverInstallation::{
            CM_Get_DevNode_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
        },
        Properties::{
            DEVPKEY_Device_ContainerId, DEVPKEY_Device_InstanceId, DEVPKEY_Device_LastArrivalDate,
            DEVPROP_TYPE_FILETIME, DEVPROPTYPE,
        },
    },
    core::PCWSTR,
};

/// Windows can make a device the default when it arrives, within moments. Later only the user does.
const SETTLED: Duration = Duration::from_secs(10);
/// More devices than any one hangs on, so a walk always ends.
const DEEPEST: usize = 32;
/// 1970 in the 100 ns steps since 1601 that Windows counts.
const UNIX_EPOCH_STEPS: u64 = 116_444_736_000_000_000;

/// Whether the speaker `endpoint` is on a controller that was plugged into this PC well before
/// `moment`, so that Windows did not make it the default on its own then. False when Windows
/// cannot say.
pub(super) fn plugged_in_before(endpoint: &str, moment: SystemTime) -> bool {
    line(endpoint).is_some_and(|line| line.plugged_in_before(moment))
}

/// Software-only drivers and USB/IP devices lack a physical bus ancestor.
pub(super) fn physical(endpoint: &str) -> bool {
    line(endpoint).is_some_and(|line| line.real_port())
}

/// A dedicated device container can survive a new endpoint ID. The
/// computer itself groups unrelated onboard outputs and is ambiguous.
pub(super) fn container(endpoint: &str) -> Option<String> {
    let key = &DEVPKEY_Device_ContainerId;
    let node = locate(Some(&format!(r"SWD\MMDEVAPI\{endpoint}")))?;
    let id = guid(node, key)?;
    (id != windows::core::GUID::zeroed() && id != guid(locate(None)?, key)?)
        .then(|| format!("{id:?}"))
}

/// What a speaker hangs on, up to the computer.
#[derive(Default)]
struct Line {
    /// When each device arrived, where Windows says so.
    arrivals: Vec<SystemTime>,
    /// Their instance IDs.
    devices: Vec<String>,
}

impl Line {
    fn real_port(&self) -> bool {
        // The USB controller of a real port is a device of the board. One that is only a driver,
        // such as usbip-win2's, hangs on the computer itself.
        self.devices.iter().any(|id| {
            id.split_once('\\').is_some_and(|(bus, _)| {
                ["PCI", "ACPI", "ACPI_HAL"]
                    .iter()
                    .any(|board| bus.eq_ignore_ascii_case(board))
            })
        })
    }

    fn plugged_in_before(&self, moment: SystemTime) -> bool {
        self.real_port()
            && self.arrivals.iter().max().is_some_and(|last| {
                moment
                    .duration_since(*last)
                    .is_ok_and(|since| since >= SETTLED)
            })
    }
}

fn line(endpoint: &str) -> Option<Line> {
    let computer = locate(None)?;
    let mut device = locate(Some(&format!(r"SWD\MMDEVAPI\{endpoint}")))?;
    let mut line = Line::default();
    for _ in 0..DEEPEST {
        line.arrivals.extend(arrived(device));
        line.devices
            .extend(text(device, &DEVPKEY_Device_InstanceId));
        device = parent(device)?;
        if device == computer {
            return Some(line);
        }
    }
    None
}

/// The present device `id`, or the computer.
fn locate(id: Option<&str>) -> Option<u32> {
    let wide = id.map(crate::text::to_wide);
    let id = wide
        .as_ref()
        .map_or(PCWSTR::null(), |wide| PCWSTR(wide.as_ptr()));
    let mut node = 0;
    // SAFETY: `id` is null, for the root of the local machine, or NUL-terminated and alive through
    // the call; `node` is a valid out parameter.
    (unsafe { CM_Locate_DevNodeW(&mut node, id, CM_LOCATE_DEVNODE_NORMAL) } == CR_SUCCESS)
        .then_some(node)
}

fn arrived(node: u32) -> Option<SystemTime> {
    let mut steps = 0u64;
    let mut kind = DEVPROPTYPE::default();
    let mut len = size_of::<u64>() as u32;
    // SAFETY: a FILETIME is the eight bytes `steps` provides; the size and type Windows reports
    // are checked before the value is used.
    let status = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_LastArrivalDate,
            &mut kind,
            Some((&raw mut steps).cast()),
            &mut len,
            0,
        )
    };
    (status == CR_SUCCESS && kind == DEVPROP_TYPE_FILETIME && len as usize == size_of::<u64>())
        .then(|| unix_time(steps))
        .flatten()
}

fn unix_time(steps: u64) -> Option<SystemTime> {
    let since = steps.checked_sub(UNIX_EPOCH_STEPS)?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_micros(since / 10))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEAKER: &str = r"SWD\MMDEVAPI\{0.0.0.00000000}.{controller}";
    const AUDIO: &str = r"USB\VID_054C&PID_0CE6&MI_00\8&1&0&0000";
    const HUB: &str = r"USB\ROOT_HUB30\5&1&0&0";
    /// The USB controller of a real port, and what it hangs on.
    const PORT: [&str; 4] = [
        r"PCI\VEN_1022&DEV_149C\4&1",
        r"ACPI\PNP0A08\0",
        r"ACPI_HAL\PNP0C08\0",
        r"ROOT\ACPI_HAL\0000",
    ];

    fn line(controller: &[&str], arrivals: &[u64]) -> Line {
        Line {
            arrivals: arrivals.iter().map(|at| at_second(*at)).collect(),
            devices: [SPEAKER, AUDIO, HUB]
                .iter()
                .chain(controller)
                .map(|id| (*id).to_owned())
                .collect(),
        }
    }
    fn at_second(second: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(second)
    }

    #[test]
    fn only_a_controller_on_a_real_port_counts_as_plugged_in() {
        for (controller, plugged_in) in [
            (&PORT[..], true),
            // On a PC with an ARM processor.
            (&[r"ACPI\QCOM0D8B\0", r"ACPI_HAL\PNP0C08\0"][..], true),
            // usbip-win2's controller, which the host attaches its own to.
            (&[r"ROOT\USB\0000"][..], false),
            (&[][..], false),
        ] {
            assert_eq!(
                line(controller, &[100, 200]).plugged_in_before(at_second(1000)),
                plugged_in,
                "{controller:?}"
            );
        }
    }

    #[test]
    fn a_controller_that_just_arrived_may_be_windows_choice() {
        // The port has been there since the PC started, the controller since second 200.
        let controller = line(&PORT, &[200, 5]);
        assert!(!controller.plugged_in_before(at_second(100)));
        assert!(!controller.plugged_in_before(at_second(209)));
        assert!(controller.plugged_in_before(at_second(210)));
        // Windows says for none of them when it arrived.
        assert!(!line(&PORT, &[]).plugged_in_before(at_second(1000)));
    }

    #[test]
    fn windows_time_is_read_from_1601() {
        assert_eq!(unix_time(UNIX_EPOCH_STEPS), Some(SystemTime::UNIX_EPOCH));
        assert_eq!(unix_time(UNIX_EPOCH_STEPS + 30_000_000), Some(at_second(3)));
        assert_eq!(unix_time(0), None);
    }

    #[test]
    fn a_speaker_windows_does_not_know_is_not_plugged_in() {
        assert!(!plugged_in_before("{no-such-speaker}", SystemTime::now()));
    }
}
