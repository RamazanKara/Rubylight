//! Whether games can see a pad that the gamepad driver made: asked of Plug and Play a few seconds
//! after the plug, on a thread of its own, since Windows may still be busy with the device. Which
//! pad stands in and what the stream says are in `butterpollo_input_policy::unseen_pads`.

use super::{XUSB, device_interfaces, gamepad_backend::VHF_INTERFACE};
use butterpollo_input_policy::{
    input_policy::{VIGEM_DS4, VIGEM_X360, XINPUT_X360},
    unseen_pads::{Unseen, instead_text, unseen_text},
    xinput_players::is_xbox,
};
use butterpollo_session::session::Warnings;
use butterpollo_win_pnp::devnode_status;
use rubylight_vgamepad_proto::protocol::INSTANCE_ID_PREFIX;
use std::{
    collections::{BTreeMap, BTreeSet},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{Win32::Devices::DeviceAndDriverInstallation::*, core::PCWSTR};

/// How long Windows gets to finish a new pad's device before the stream says that games can't see
/// it. It takes well under a second, except for the first pad of its kind on a PC. Each further
/// look waits twice as long as the one before.
const PATIENCE: Duration = Duration::from_secs(10);
/// How often a pad that games can't see is looked at. What was said then stays until it is plugged
/// anew.
const LOOKS: u32 = 5;

/// Whether this Windows lacks the driver that makes Xbox One and Series pads visible to games,
/// `xinputhid`, as Windows Server does. Windows 10 and 11 list its package whether or not a pad
/// was ever connected.
pub fn xbox_driver_missing() -> bool {
    std::env::var_os("SystemRoot").is_some_and(|windows| {
        let inf = std::path::Path::new(&windows).join("INF");
        // A folder that can't be read says nothing about the driver.
        inf.join("hidvhf.inf").exists() && !inf.join("xinputhid.inf").exists()
    })
}

/// What is known of a stream's pads that games can't see.
pub(super) struct Sight {
    /// Whether this Windows lacks its driver for Xbox pads.
    pub(super) no_xbox_driver: bool,
    /// Whether the gamepad driver has the XInput pad: an older one doesn't.
    pub(super) has_xinput: bool,
    /// How a pad is looked at; tests answer instead.
    pub(super) look: fn(u16, bool) -> Option<Unseen>,
    watches: BTreeMap<u16, Watch>,
    /// Controllers with a pad games can't see.
    unseen: BTreeMap<u16, Unseen>,
    /// Controllers Automatic gave the XInput pad in place of an Xbox one.
    instead: BTreeSet<u16>,
    /// Why games didn't see the pad that the player's press replaced with the XInput one. True
    /// again once they take that back.
    replaced: BTreeMap<u16, Unseen>,
}

/// A plugged pad whose device is looked at until games can see it.
struct Watch {
    slot: u16,
    profile: u16,
    due: Instant,
    looks: u32,
    looking: Option<JoinHandle<Option<Unseen>>>,
}

impl Sight {
    pub(super) fn new(has_xinput: bool) -> Self {
        Self {
            // Tests say it themselves: a Windows Server that runs them lacks it.
            no_xbox_driver: !cfg!(test) && xbox_driver_missing(),
            has_xinput,
            look,
            watches: BTreeMap::new(),
            unseen: BTreeMap::new(),
            instead: BTreeSet::new(),
            replaced: BTreeMap::new(),
        }
    }
    /// Why games can't see controller `id`'s Xbox pad, or didn't before it was replaced.
    pub(super) fn why(&self, id: u16) -> Option<Unseen> {
        let why = self.unseen.get(&id).or_else(|| self.replaced.get(&id));
        why.copied().filter(|why| why.wants_xbox_driver())
    }
    /// Controller `id`'s pad was plugged. `instead`: Automatic took it because no game would see
    /// an Xbox one. `was`: [`Self::why`] before the plug.
    pub(super) fn plugged(
        &mut self,
        id: u16,
        (slot, profile): (u16, u16),
        instead: bool,
        was: Option<Unseen>,
        now: Instant,
        warnings: &Warnings,
    ) {
        self.forget(id);
        if instead {
            self.instead.insert(id);
        }
        if let Some(was) = was {
            if is_xbox(profile) {
                // As before, until a look says otherwise.
                self.unseen.insert(id, was);
            } else if profile == XINPUT_X360 {
                self.replaced.insert(id, was);
            }
        }
        if self.no_xbox_driver && is_xbox(profile) {
            // Nothing to wait for.
            self.unseen.insert(id, Unseen::NoXboxDriver);
        } else if !matches!(profile, XINPUT_X360 | VIGEM_X360 | VIGEM_DS4) {
            let watch = Watch {
                slot,
                profile,
                due: now + PATIENCE,
                looks: 0,
                looking: None,
            };
            self.watches.insert(id, watch);
        }
        self.tell(warnings);
    }
    /// Controller `id`'s pad was made again, as after a sleep.
    pub(super) fn replugged(&mut self, id: u16, pad: (u16, u16), warnings: &Warnings) {
        let (instead, was) = (self.instead.contains(&id), self.why(id));
        self.plugged(id, pad, instead, was, Instant::now(), warnings);
    }
    /// Controller `id`'s pad is gone.
    pub(super) fn gone(&mut self, id: u16, warnings: &Warnings) {
        if self.forget(id) {
            self.tell(warnings);
        }
    }
    fn forget(&mut self, id: u16) -> bool {
        self.watches.remove(&id);
        self.replaced.remove(&id);
        // Both, whatever the first says.
        self.unseen.remove(&id).is_some() | self.instead.remove(&id)
    }
    /// Says which controllers games can't see, and which got another pad for that.
    pub(super) fn tell(&self, warnings: &Warnings) {
        for (code, text) in [
            (
                "input_xbox_unseen",
                unseen_text(&self.unseen, true, self.has_xinput),
            ),
            (
                "input_pad_unseen",
                unseen_text(&self.unseen, false, self.has_xinput),
            ),
            ("input_xbox_stand_in", instead_text(&self.instead)),
        ] {
            match text {
                Some(text) => warnings.set(code, text),
                None => warnings.clear(code),
            }
        }
    }
    /// Looks at the pads whose time has come: [`LOOKS`] times at most, and not again at one that
    /// games can see.
    pub(super) fn poll(&mut self, now: Instant, warnings: &Warnings) {
        let (look, unseen) = (self.look, &mut self.unseen);
        let mut changed = false;
        self.watches.retain(|&id, watch| {
            if let Some(looking) = watch.looking.take_if(|looking| looking.is_finished()) {
                let Some(why) = looking.join().ok().flatten() else {
                    changed |= unseen.remove(&id).is_some();
                    return false;
                };
                if unseen.insert(id, why) != Some(why) {
                    changed = true;
                    tracing::warn!(
                        controller = id,
                        slot = watch.slot,
                        ?why,
                        "games can't see this virtual controller"
                    );
                }
                watch.due = now + PATIENCE * 2u32.pow(watch.looks);
                return watch.looks < LOOKS;
            } else if watch.looking.is_none() && now >= watch.due {
                let (slot, xbox) = (watch.slot, is_xbox(watch.profile));
                watch.looks += 1;
                watch.looking = std::thread::Builder::new()
                    .name("pad-seen".into())
                    .spawn(move || look(slot, xbox))
                    .ok();
            }
            true
        });
        if changed {
            self.tell(warnings);
        }
    }
    #[cfg(test)]
    pub(super) fn looked(&self) -> bool {
        let mut looking = self.watches.values().filter_map(|w| w.looking.as_ref());
        looking.all(|looking| looking.is_finished())
    }
}

/// Why games can't see the pad in the driver's `slot`. None: they can, or Windows can't say.
pub(super) fn look(slot: u16, xbox: bool) -> Option<Unseen> {
    // An earlier install may have left a device that is gone or disabled: its pads are nobody's.
    let drivers = butterpollo_win_pnp::device_access::running_ids(&VHF_INTERFACE).ok()?;
    let roots: Vec<u32> = drivers.iter().filter_map(|id| locate(id)).collect();
    if roots.is_empty() {
        return None;
    }
    let name = format!("&{INSTANCE_ID_PREFIX}{slot}").to_ascii_uppercase();
    let pad = roots
        .into_iter()
        .flat_map(children)
        .find(|&node| id(node).is_some_and(|id| id.to_ascii_uppercase().ends_with(&name)));
    let shown = pad.map(|pad| Shown {
        problem: problem(pad),
        devices: children(pad).into_iter().map(Device::of).collect(),
    });
    judge(shown.as_ref(), xbox)
}

/// A pad's own node, which carries HID, and its children, each a device programs open.
struct Shown {
    problem: Option<u32>,
    devices: Vec<Device>,
}
struct Device {
    problem: Option<u32>,
    /// Whether XInput sees it, when Windows can say.
    xusb: Option<bool>,
}
impl Device {
    fn of(node: u32) -> Self {
        let xusb = || {
            let instance: Vec<u16> = id(node)?.encode_utf16().chain([0]).collect();
            Some(!device_interfaces(&XUSB, Some(&instance))?.is_empty())
        };
        Self {
            problem: problem(node),
            xusb: xusb(),
        }
    }
}

fn judge(pad: Option<&Shown>, xbox: bool) -> Option<Unseen> {
    let Some(pad) = pad else {
        return Some(Unseen::NotListed);
    };
    if let Some(code) = pad.problem {
        return Some(Unseen::Problem(code));
    }
    let Some(first) = pad.devices.first() else {
        return Some(Unseen::NotListed);
    };
    let mut running = (pad.devices.iter())
        .filter(|device| device.problem.is_none())
        .peekable();
    if running.peek().is_none() {
        return first.problem.map(Unseen::Problem);
    }
    // One device XInput sees is enough, and one Windows can't tell of may be it.
    (xbox && running.all(|device| device.xusb == Some(false))).then_some(Unseen::NotXbox)
}

fn locate(instance: &str) -> Option<u32> {
    let instance: Vec<u16> = instance.encode_utf16().chain([0]).collect();
    let mut node = 0;
    // SAFETY: `instance` is terminated and `node` receives the answer.
    let found = unsafe {
        CM_Locate_DevNodeW(
            &mut node,
            PCWSTR(instance.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    };
    (found == CR_SUCCESS).then_some(node)
}

pub(super) fn children(parent: u32) -> Vec<u32> {
    let mut found = Vec::new();
    let mut node = 0;
    // SAFETY: `node` receives the answer, and each node came from Windows.
    unsafe {
        let mut next = CM_Get_Child(&mut node, parent, 0);
        // The driver has 16 pads and three other devices.
        while next == CR_SUCCESS && found.len() < 64 {
            found.push(node);
            let last = node;
            next = CM_Get_Sibling(&mut node, last, 0);
        }
    }
    found
}

pub(super) fn id(node: u32) -> Option<String> {
    let mut id = [0u16; 201];
    // SAFETY: the buffer is writable for its length, which holds the longest instance ID.
    let read = unsafe { CM_Get_Device_IDW(node, &mut id, 0) };
    let end = id.iter().position(|unit| *unit == 0)?;
    (read == CR_SUCCESS).then(|| String::from_utf16_lossy(&id[..end]))
}

/// The number Device Manager shows for a device that doesn't run.
fn problem(node: u32) -> Option<u32> {
    let (_, problem) = devnode_status(node).ok()?;
    (problem.0 != 0).then_some(problem.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_input_policy::input_policy::{VHF_DS4, VHF_XBOX_SERIES};

    /// Polls at `now` until the looks that start there have answered.
    fn answered(sight: &mut Sight, now: Instant, warnings: &Warnings) -> Vec<String> {
        sight.poll(now, warnings);
        while !sight.looked() {
            std::thread::yield_now();
        }
        sight.poll(now, warnings);
        let mut told: Vec<_> = warnings.snapshot().into_iter().map(|w| w.code).collect();
        told.sort();
        told
    }

    #[test]
    fn a_pad_windows_never_shows_is_told_after_its_time_and_until_it_appears() {
        fn unseen(slot: u16, xbox: bool) -> Option<Unseen> {
            assert_eq!(slot == 3, xbox, "each pad by its own slot");
            Some(if xbox {
                Unseen::NotXbox
            } else {
                Unseen::Problem(28)
            })
        }
        let (start, warnings) = (Instant::now(), Warnings::default());
        let mut sight = Sight::new(true);
        (sight.no_xbox_driver, sight.look) = (false, unseen);
        sight.plugged(0, (3, VHF_XBOX_SERIES), false, None, start, &warnings);
        sight.plugged(1, (5, VHF_DS4), false, None, start, &warnings);
        assert!(answered(&mut sight, start + PATIENCE / 2, &warnings).is_empty());
        let told = answered(&mut sight, start + PATIENCE, &warnings);
        assert_eq!(told, ["input_pad_unseen", "input_xbox_unseen"]);
        // Late, but there: nothing is said any more, and nobody looks again.
        sight.look = |_, _| None;
        assert!(answered(&mut sight, start + PATIENCE * 3, &warnings).is_empty());
        assert!(sight.watches.is_empty());
    }

    #[test]
    fn a_pad_that_left_is_not_told() {
        let (now, warnings) = (Instant::now(), Warnings::default());
        let mut sight = Sight::new(true);
        sight.no_xbox_driver = true;
        sight.plugged(0, (0, VHF_XBOX_SERIES), false, None, now, &warnings);
        sight.plugged(1, (1, XINPUT_X360), true, None, now, &warnings);
        assert_eq!(
            warnings.snapshot().len(),
            2,
            "at once: there is nothing to wait for"
        );
        // A stream that takes the pads over starts with no warnings.
        let next = Warnings::default();
        sight.tell(&next);
        assert_eq!(next.snapshot().len(), 2);
        sight.gone(0, &next);
        sight.gone(1, &next);
        assert!(next.snapshot().is_empty());
    }

    #[test]
    fn an_unseen_pad_is_looked_at_five_times_ever_less_often() {
        let (start, warnings) = (Instant::now(), Warnings::default());
        let mut sight = Sight::new(true);
        sight.no_xbox_driver = false;
        sight.look = |_, _| Some(Unseen::NotXbox);
        sight.plugged(0, (0, VHF_XBOX_SERIES), false, None, start, &warnings);
        let mut looked = Vec::new();
        for seconds in 0..1000 {
            let now = start + Duration::from_secs(seconds);
            sight.poll(now, &warnings);
            if sight.watches.values().any(|watch| watch.looking.is_some()) {
                looked.push(seconds);
                assert_eq!(answered(&mut sight, now, &warnings), ["input_xbox_unseen"]);
            }
        }
        assert_eq!(looked, [10, 30, 70, 150, 310]);
        assert!(sight.watches.is_empty());
        assert_eq!(warnings.snapshot().len(), 1, "still true");
        // Plugged anew, it is looked at again.
        sight.replugged(0, (0, VHF_XBOX_SERIES), &warnings);
        assert_eq!(sight.watches.len(), 1);
    }

    #[test]
    fn taking_the_press_back_says_at_once_what_was_wrong() {
        let (start, warnings) = (Instant::now(), Warnings::default());
        let mut sight = Sight::new(true);
        sight.no_xbox_driver = false;
        sight.look = |_, _| Some(Unseen::NotXbox);
        sight.plugged(0, (0, VHF_XBOX_SERIES), false, None, start, &warnings);
        answered(&mut sight, start + PATIENCE, &warnings);
        for (profile, told) in [(XINPUT_X360, 0), (VHF_XBOX_SERIES, 1)] {
            let was = sight.why(0);
            assert_eq!(was, Some(Unseen::NotXbox));
            sight.gone(0, &warnings);
            sight.plugged(0, (0, profile), false, was, start, &warnings);
            assert_eq!(warnings.snapshot().len(), told);
        }
        // The next controller with this number starts without it.
        sight.gone(0, &warnings);
        assert_eq!(sight.why(0), None);
    }

    #[test]
    fn one_device_xinput_sees_is_enough() {
        let device = |problem, xusb| Device { problem, xusb };
        let judged = |problem, devices, xbox| judge(Some(&Shown { problem, devices }), xbox);
        let (dead, plain, xusb) = (Some(10), Some(false), Some(true));
        let two = || vec![device(None, plain), device(None, xusb)];
        assert_eq!(judged(None, two(), true), None);
        let unknown = vec![device(None, plain), device(None, None)];
        assert_eq!(judged(None, unknown, true), None, "Windows can't say");
        let none = || vec![device(dead, xusb), device(None, plain)];
        assert_eq!(judged(None, none(), true), Some(Unseen::NotXbox));
        assert_eq!(judged(None, none(), false), None, "no Xbox pad");
        let stopped = vec![device(dead, plain)];
        assert_eq!(judged(None, stopped, true), Some(Unseen::Problem(10)));
        assert_eq!(judged(Some(28), two(), true), Some(Unseen::Problem(28)));
        assert_eq!(judged(None, vec![], true), Some(Unseen::NotListed));
        assert_eq!(judge(None, true), Some(Unseen::NotListed));
    }

    #[test]
    fn windows_10_and_11_have_the_driver() {
        let kind = crate::steam::registry_string(
            windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "InstallationType",
        );
        if kind.as_deref() == Some("Client") {
            assert!(!xbox_driver_missing());
        }
    }
}
