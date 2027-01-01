//! Whether programs can use a device that usbip-win2 plugged in: its hub has the device a moment
//! before Windows has read and started it, and a game that looks for a wheel once would miss it.

use super::unseen_pads::{children, id};
use butterpollo_win_pnp::devnode_status;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;

/// Drivers that only take a device apart: programs open what is below it.
const TAKES_APART: [&str; 2] = ["hidusb", "usbccgp"];

/// A device, or a part of one, as Windows has it now.
struct Node {
    started: bool,
    /// Windows gave up on it, as on a part without a driver: nothing more comes.
    failed: bool,
    apart: bool,
    parts: Vec<Node>,
}
impl Node {
    fn of(node: u32) -> Self {
        let (status, problem) = devnode_status(node).unwrap_or_default();
        Self {
            started: status.contains(DN_STARTED),
            // A device that is new to this PC is not configured until its driver was looked for.
            failed: ![CM_PROB(0), CM_PROB_NOT_CONFIGURED].contains(&problem),
            apart: service(node).is_some_and(|s| TAKES_APART.contains(&s.as_str())),
            parts: children(node).into_iter().map(Self::of).collect(),
        }
    }

    fn settled(&self) -> bool {
        let whole = self.started && !(self.apart && self.parts.is_empty());
        self.failed || whole && self.parts.iter().all(Self::settled)
    }
}

/// Whether Windows is done with every device of this model on usbip-win2's hub. True as well when
/// it does not say which hubs there are.
pub(super) fn started(vid: u16, pid: u16) -> bool {
    let Ok(drivers) = crate::usbip_doctor::vhci_nodes() else {
        return true;
    };
    let model = format!(r"USB\VID_{vid:04X}&PID_{pid:04X}\");
    let devices: Vec<Node> = (drivers.into_iter())
        .flat_map(children)
        .flat_map(children)
        .filter(|&node| id(node).is_some_and(|id| id.to_ascii_uppercase().starts_with(&model)))
        .map(Node::of)
        .collect();
    !devices.is_empty() && devices.iter().all(Node::settled)
}

/// The name of the driver that runs `node`, in small letters.
fn service(node: u32) -> Option<String> {
    let mut name = [0u16; 256];
    let mut bytes = size_of_val(&name) as u32;
    // SAFETY: `name` is writable for `bytes`, and `node` came from Windows.
    let read = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            node,
            CM_DRP_SERVICE,
            None,
            Some(name.as_mut_ptr().cast()),
            &mut bytes,
            0,
        )
    };
    let end = name.iter().position(|unit| *unit == 0)?;
    (read == CR_SUCCESS).then(|| String::from_utf16_lossy(&name[..end]).to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(started: bool, apart: bool, parts: Vec<Node>) -> Node {
        Node {
            started,
            failed: false,
            apart,
            parts,
        }
    }

    #[test]
    fn a_device_is_there_once_programs_can_open_all_of_it() {
        let wheel = |parts| node(true, true, parts);
        assert!(!node(false, false, vec![]).settled(), "no driver yet");
        assert!(!wheel(vec![]).settled(), "nothing to open yet");
        assert!(!wheel(vec![node(false, false, vec![])]).settled());
        assert!(wheel(vec![node(true, false, vec![])]).settled());
        assert!(node(true, false, vec![]).settled(), "a serial adapter");
        let half = || vec![node(true, false, vec![]), wheel(vec![])];
        assert!(!wheel(half()).settled(), "one part is still on its way");
    }

    #[test]
    fn a_part_without_a_driver_keeps_nobody_waiting() {
        let mut firmware = node(false, false, vec![]);
        firmware.failed = true;
        assert!(node(true, true, vec![node(true, false, vec![]), firmware]).settled());
    }
}
