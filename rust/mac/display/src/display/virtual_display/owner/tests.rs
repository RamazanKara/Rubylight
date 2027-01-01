//! Drive lease decisions through a fake WindowServer with explicit time and sleep.

use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const INITIAL: Timing = (2560, 1440, 120_000);
const SMALLER: Timing = (1920, 1080, 60_000);

struct Fake {
    now: Cell<Instant>,
    awake: Cell<bool>,
    unknown: Cell<bool>,
    holds: Rc<Cell<usize>>,
    native: RefCell<Vec<OnlineDisplay>>,
    modes: RefCell<BTreeMap<u32, Timing>>,
    dots: RefCell<BTreeMap<u32, u32>>,
    hdr: RefCell<BTreeMap<u32, bool>>,
    /// A macOS whose virtual displays have no HDR.
    only_sdr: Cell<bool>,
    /// A macOS that takes the setting and stays in SDR.
    ignores_hdr: Cell<bool>,
    refuses_hdr: Cell<bool>,
    /// The display that loses its HDR with the next mode.
    drops_hdr: Cell<Option<u32>>,
    /// A macOS that doesn't say whether a display has HDR.
    silent: Cell<bool>,
    /// What the menu bar app tells instead, and from when on.
    told: Cell<Option<(Instant, bool)>>,
    next_id: Cell<u32>,
    linger: Cell<bool>,
    refused_mode: Cell<Option<Timing>>,
    /// As on macOS, a mode with a broken rate shows its whole one and is in no list.
    whole_rates: Cell<bool>,
    /// macOS lists no mode to pick.
    unlisted: Cell<bool>,
    lost_apply: Cell<Option<Timing>>,
    stuck: Cell<Option<u32>>,
    /// What macOS shows whatever is applied, until a mode is picked.
    remembered: Cell<Option<Timing>>,
    picked: RefCell<Vec<Timing>>,
    /// As macOS does with small ones: the size comes on, at one pixel a point, and it takes no other.
    only_plain: Cell<Option<Size>>,
    /// A helper that hangs and takes long to end.
    pick_hangs: Cell<bool>,
    released: RefCell<Vec<u32>>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            now: Cell::new(Instant::now()),
            awake: Cell::new(true),
            unknown: Cell::default(),
            holds: Rc::default(),
            native: RefCell::default(),
            modes: RefCell::default(),
            dots: RefCell::default(),
            hdr: RefCell::default(),
            only_sdr: Cell::default(),
            ignores_hdr: Cell::default(),
            refuses_hdr: Cell::default(),
            drops_hdr: Cell::default(),
            silent: Cell::default(),
            told: Cell::default(),
            next_id: Cell::new(200),
            linger: Cell::new(false),
            whole_rates: Cell::default(),
            unlisted: Cell::default(),
            refused_mode: Cell::default(),
            lost_apply: Cell::default(),
            stuck: Cell::default(),
            remembered: Cell::default(),
            picked: RefCell::default(),
            only_plain: Cell::default(),
            pick_hangs: Cell::default(),
            released: RefCell::default(),
        }
    }
}

struct Hold(Rc<Cell<usize>>);

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl Fake {
    fn density(&self, mode: Timing, dense: bool) -> u32 {
        let plain = self.only_plain.get() == Some((mode.0, mode.1));
        density(mode, dense && !plain)
    }

    fn unplug(&self, id: u32) {
        self.native.borrow_mut().retain(|d| d.id != id);
        self.modes.borrow_mut().remove(&id);
    }
}

impl Platform for Fake {
    type Display = u32;
    type Hold = Hold;

    fn hold(&self) -> Result<Hold> {
        self.holds.set(self.holds.get() + 1);
        Ok(Hold(self.holds.clone()))
    }

    fn awake(&self) -> Result<bool> {
        ensure!(!self.unknown.get(), "power state unavailable");
        Ok(self.awake.get())
    }

    fn can_relaunch(&self) -> bool {
        self.awake().unwrap_or(false)
    }

    fn online(&self) -> Result<Vec<OnlineDisplay>> {
        Ok(self.native.borrow().clone())
    }

    fn create(&self, serial: u32) -> Result<(u32, u32)> {
        assert!(self.awake.get() && self.holds.get() > 0);
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        self.native.borrow_mut().push(OnlineDisplay {
            id,
            vendor: VENDOR,
            serial,
        });
        Ok((id, id))
    }

    fn offers_hdr(&self) -> bool {
        !self.only_sdr.get()
    }

    fn has_hdr(&self, id: u32) -> Option<bool> {
        let known = self.hdr.borrow().get(&id).copied();
        known.filter(|_| !self.silent.get())
    }

    fn beyond_white(&self, _: u32) -> Option<bool> {
        let (from, beyond) = self.told.get()?;
        (self.now() >= from).then_some(beyond)
    }

    fn apply(&self, id: &u32, mode: Timing, look: Look) -> Result<()> {
        ensure!(
            self.refused_mode.get() != Some(mode),
            "fake refused the mode"
        );
        ensure!(!look.hdr || !self.refuses_hdr.get(), "fake refused HDR");
        if self.lost_apply.get() != Some(mode) && self.stuck.get() != Some(*id) {
            let mut shown = self.remembered.get().unwrap_or(mode);
            if self.whole_rates.get() {
                shown.2 = (shown.2 + 500) / 1000 * 1000;
            }
            self.modes.borrow_mut().insert(*id, shown);
            self.dots
                .borrow_mut()
                .insert(*id, self.density(mode, look.dense));
            let dropped = self.drops_hdr.get() == Some(*id);
            self.hdr
                .borrow_mut()
                .insert(*id, look.hdr && !self.ignores_hdr.get() && !dropped);
        }
        Ok(())
    }

    fn pick(&self, id: u32, mode: Timing, dense: bool, until: Instant) -> Result<()> {
        assert!(self.now() < until);
        self.picked.borrow_mut().push(mode);
        if self.pick_hangs.get() {
            self.now.set(until + Duration::from_millis(500));
            anyhow::bail!("fake helper hangs");
        }
        ensure!(!self.unlisted.get(), "fake lists no mode");
        ensure!(
            self.density(mode, dense) == density(mode, dense),
            "fake takes no such density"
        );
        ensure!(self.stuck.get() != Some(id), "stuck on the previous mode");
        ensure!(self.lost_apply.get() != Some(mode), "fake lists no mode");
        self.modes.borrow_mut().insert(id, mode);
        self.dots.borrow_mut().insert(id, density(mode, dense));
        Ok(())
    }

    fn visible(&self, id: u32) -> bool {
        self.native.borrow().iter().any(|display| display.id == id)
    }

    fn shown(&self, id: u32) -> Option<Timing> {
        self.modes.borrow().get(&id).copied()
    }

    fn dots(&self, id: u32) -> Option<u32> {
        self.dots.borrow().get(&id).copied()
    }

    fn release(&self, id: u32) {
        assert!(self.awake.get() && self.holds.get() > 0);
        self.released.borrow_mut().push(id);
        if !self.linger.get() {
            self.unplug(id);
        }
    }

    fn now(&self) -> Instant {
        self.now.get()
    }

    fn pause(&self, duration: Duration) {
        self.now.set(self.now() + duration);
    }
}

fn acquired(owner: &mut Owner<Fake>, key: Identity) -> View {
    owner
        .acquire(key, INITIAL, false, &VirtualOptions::default())
        .unwrap()
        .0
}

#[test]
fn joins_use_one_display_and_can_only_raise_its_refresh_while_shared() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("client");
    let first = acquired(&mut owner, key);
    let join = VirtualOptions {
        joins: true,
        ..VirtualOptions::default()
    };
    let (second, attached) = owner.acquire(key, SMALLER, false, &join).unwrap();
    assert!(attached);
    assert_eq!(
        (second.id, second.mode, second.users),
        (first.id, INITIAL, 2)
    );
    assert!(
        owner
            .acquire(key, SMALLER, false, &VirtualOptions::default())
            .is_err()
    );
    assert!(owner.reshape(key, (1920, 1080), false).is_err());
    assert_eq!(owner.rate(key, 60_000, true).unwrap(), 120_000);
    assert_eq!(owner.rate(key, 144_000, false).unwrap(), 144_000);
    assert_eq!(owner.view()[&key].id, first.id);
    owner.release(key, None);
    assert!(owner.platform.released.borrow().is_empty());
    assert_eq!(owner.rate(key, 60_000, true).unwrap(), 60_000);
    owner.release(key, None);
    assert_eq!(owner.platform.released.borrow().as_slice(), &[first.id]);
    assert_eq!(owner.platform.holds.get(), 1);
    owner.maintain();
    assert!(owner.settled());
    assert_eq!(owner.platform.holds.get(), 0);
}

#[test]
fn mode_changes_wait_for_coregraphics_and_keep_the_same_output() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("client");
    let first = acquired(&mut owner, key);
    owner.platform.lost_apply.set(Some(SMALLER));
    let started = owner.platform.now();
    assert!(owner.change(key, SMALLER).is_err());
    assert_eq!(owner.platform.now() - started, CHANGE);
    assert_eq!(owner.platform.shown(first.id), Some(INITIAL));
    assert_eq!(owner.view()[&key].mode, INITIAL);
    owner.platform.lost_apply.set(None);
    let changed = owner.change(key, SMALLER).unwrap();
    assert_eq!(
        (changed.id, changed.generation, changed.mode),
        (first.id, first.generation, SMALLER)
    );
    assert_eq!(owner.platform.shown(first.id), Some(SMALLER));
}

#[test]
fn a_display_macos_brings_back_at_another_size_gets_the_wanted_one() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("client");
    acquired(&mut owner, key);
    assert!(
        owner.platform.picked.borrow().is_empty(),
        "nothing to correct"
    );
    owner.release(key, None);
    owner.maintain();
    owner.platform.remembered.set(Some(INITIAL));
    let (view, _) = owner
        .acquire(key, SMALLER, false, &VirtualOptions::default())
        .unwrap();
    assert_eq!(owner.platform.shown(view.id), Some(SMALLER));
    let faster = (1920, 1080, 120_000);
    owner.change(key, faster).unwrap();
    assert_eq!(owner.platform.shown(view.id), Some(faster));
    assert_eq!(*owner.platform.picked.borrow(), [SMALLER, faster]);
    owner.platform.awake.set(false);
    assert!(owner.change(key, SMALLER).is_err());
    assert_eq!(owner.platform.picked.borrow().len(), 2);
}

#[test]
fn a_helper_that_hangs_leaves_the_caller_its_answer() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("client");
    acquired(&mut owner, key);
    owner.platform.remembered.set(Some((1280, 720, 60_000)));
    owner.platform.pick_hangs.set(true);
    let started = owner.platform.now();
    assert!(owner.change(key, SMALLER).is_err());
    let changing = owner.platform.now() - started;
    assert_eq!(owner.platform.picked.borrow().len(), 2, "and back");
    // Creating one may also wait for the last one's removal, for the screen and for the display.
    let most = DISAPPEAR + APPEAR + changing / 2 + APPEAR;
    assert!(changing.max(most) < super::super::COMMAND_BUDGET);
}

#[test]
fn a_failed_first_mode_retires_the_new_display_before_retrying() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("client");
    owner.platform.refused_mode.set(Some(INITIAL));
    assert!(
        owner
            .acquire(key, INITIAL, false, &VirtualOptions::default())
            .is_err()
    );
    assert!(owner.view().is_empty());
    assert_eq!(owner.platform.released.borrow().len(), 1);
    owner.platform.refused_mode.set(None);
    let next = acquired(&mut owner, key);
    assert!(!owner.platform.released.borrow().contains(&next.id));
    assert_eq!(owner.platform.holds.get(), 1);
}

#[test]
fn retirement_waits_for_wake_and_for_the_online_list_before_dropping_the_hold() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("client");
    let first = acquired(&mut owner, key);
    owner.platform.awake.set(false);
    owner.stop();
    owner.platform.pause(Duration::from_secs(5));
    owner.maintain();
    assert!(!owner.settled());
    assert!(owner.platform.released.borrow().is_empty());
    assert_eq!(owner.platform.holds.get(), 1);
    assert!(
        owner
            .acquire(key, INITIAL, false, &VirtualOptions::default())
            .is_err()
    );
    owner.platform.awake.set(true);
    owner.platform.linger.set(true);
    owner.maintain();
    assert_eq!(owner.platform.released.borrow().as_slice(), &[first.id]);
    assert_eq!(owner.platform.holds.get(), 1);
    owner.platform.unplug(first.id);
    owner.maintain();
    assert!(owner.stopped());
    assert_eq!(owner.platform.holds.get(), 0);
}

#[test]
fn a_delayed_unplug_releases_the_assertion_after_its_budget() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("client");
    let first = acquired(&mut owner, key);
    owner.platform.linger.set(true);
    owner.release(key, None);
    owner.platform.pause(DISAPPEAR);
    owner.maintain();
    assert_eq!(owner.platform.holds.get(), 0);
    assert!(!owner.settled());
    // The device is not locked out meanwhile: its next display takes another serial.
    let second = acquired(&mut owner, key);
    assert_ne!(second.serial, first.serial);
    owner.platform.unplug(first.id);
    owner.maintain();
    assert!(owner.settled());
}

#[test]
fn a_crash_leftover_only_reserves_its_serial_and_a_lost_live_display_gets_a_generation() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("client");
    let mut serials = serial_pool(key);
    let stale_serial = serials.next().unwrap();
    owner.platform.native.borrow_mut().push(OnlineDisplay {
        id: 10,
        vendor: VENDOR,
        serial: stale_serial,
    });
    let physical_serial = serials.next().unwrap();
    owner.platform.native.borrow_mut().push(OnlineDisplay {
        id: 11,
        vendor: 0x1234,
        serial: physical_serial,
    });
    let first = acquired(&mut owner, key);
    assert_eq!(first.serial, physical_serial);
    owner.platform.unplug(first.id);
    let recovered = owner.feed(key).unwrap();
    assert_ne!(first.id, recovered.id);
    assert_eq!(recovered.generation, first.generation + 1);
    assert_eq!(recovered.mode, INITIAL);
    assert_eq!(owner.view().keys().copied().collect::<Vec<_>>(), [key]);
    assert!(
        owner
            .platform
            .online()
            .unwrap()
            .iter()
            .any(|display| display.id == 10)
    );
}

#[test]
fn a_foldable_resize_excludes_joins_and_retiming_until_it_releases_the_reservation() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("foldable");
    let sizes = [(2560, 1440), (1920, 1080)];
    let options = VirtualOptions {
        screens: Some(sizes),
        ..VirtualOptions::default()
    };
    let (initial, _) = owner.acquire(key, INITIAL, false, &options).unwrap();
    assert!(owner.reserve(key, sizes).unwrap());
    assert!(owner.acquire(key, INITIAL, false, &options).is_err());
    assert!(owner.reshape(key, sizes[1], false).is_err());
    assert_eq!(owner.rate(key, 144_000, false).unwrap(), 120_000);
    owner.reshape(key, sizes[1], true).unwrap();
    assert_eq!(owner.view()[&key].mode, (1920, 1080, 120_000));
    owner.unreserve(key);
    assert_eq!(owner.rate(key, SMALLER.2, true).unwrap(), SMALLER.2);
    assert_eq!(owner.view()[&key].id, initial.id);
}

#[test]
fn creating_a_display_does_not_wake_an_asleep_screen() {
    let mut owner = Owner::new(Fake::default());
    owner.platform.awake.set(false);
    let started = owner.platform.now();
    let result = owner.acquire(
        identity("client"),
        INITIAL,
        false,
        &VirtualOptions::default(),
    );
    assert!(result.is_err());
    assert_eq!(owner.platform.now() - started, APPEAR);
    assert!(!owner.platform.awake.get());
    assert_eq!(owner.platform.holds.get(), 0);
    assert!(owner.platform.online().unwrap().is_empty());
}

#[test]
fn deferred_removal_never_keeps_a_power_assertion_indefinitely() {
    for gone in [true, false] {
        let mut owner = Owner::new(Fake::default());
        let key = identity("client");
        let first = acquired(&mut owner, key);
        owner.platform.awake.set(false);
        owner.release(key, None);
        owner.platform.unknown.set(true);
        for _ in 0..3 {
            owner.platform.pause(RETIRE_HOLD);
            owner.maintain();
            assert_eq!(owner.platform.holds.get(), 0);
            assert!(owner.platform.released.borrow().is_empty());
        }
        if gone {
            owner.platform.unplug(first.id);
        } else {
            owner.platform.unknown.set(false);
            owner.platform.awake.set(true);
        }
        owner.maintain();
        assert_eq!(owner.platform.released.borrow().len(), usize::from(!gone));
        owner.maintain();
        assert!(owner.settled());
        assert_eq!(owner.platform.holds.get(), 0);
    }
}

fn stream_options(device: &str) -> VirtualOptions {
    VirtualOptions {
        relaunch_client: Some(device.into()),
        ..Default::default()
    }
}

#[test]
fn the_same_device_can_resize_the_panel_in_place_and_cancel_again() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("shared");
    let options = stream_options("phone");
    let first = owner.acquire(key, INITIAL, false, &options).unwrap().0;
    owner.release(key, None);
    assert!(owner.view().is_empty());
    assert_eq!(owner.platform.holds.get(), 0);
    assert!(!owner.settled());
    owner.platform.pause(Duration::from_millis(10));
    let (next, joined) = owner.acquire(key, SMALLER, false, &options).unwrap();
    assert!(!joined);
    assert_eq!((next.id, next.mode, next.users), (first.id, SMALLER, 1));
    assert_eq!(owner.platform.shown(first.id), Some(SMALLER));
    assert_eq!(owner.platform.holds.get(), 1);
    // Launch cancelled before the receiver attached. Nobody claims this panel again.
    owner.release(key, None);
    owner.platform.pause(Duration::from_secs(1));
    owner.maintain();
    owner.maintain();
    assert!(owner.settled());
    assert_eq!(owner.platform.holds.get(), 0);
    assert_eq!(*owner.platform.released.borrow(), [first.id]);
}

#[test]
fn a_restart_ahead_of_the_last_release_has_the_display_to_itself() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("shared");
    let options = stream_options("phone");
    let first = owner.acquire(key, INITIAL, false, &options).unwrap().0;
    let slower = (INITIAL.0, INITIAL.1, 60_000);
    // The last stream's release is still queued behind this.
    let (next, attached) = owner.acquire(key, slower, false, &options).unwrap();
    assert!(!attached);
    assert_eq!((next.id, next.mode), (first.id, slower));
    assert_eq!(owner.platform.shown(first.id), Some(slower));
    owner.release(key, None);
    assert_eq!(owner.view()[&key].users, 1);
    // And the next restart still finds the panel.
    owner.release(key, None);
    let (again, attached) = owner.acquire(key, SMALLER, false, &options).unwrap();
    assert!(!attached);
    assert_eq!(again.id, first.id);
    // Another device only joins, and never slows the display down.
    let tablet = stream_options("tablet");
    let (_, attached) = owner.acquire(key, SMALLER, false, &tablet).unwrap();
    assert!(attached);
    let (_, attached) = owner
        .acquire(key, (SMALLER.0, SMALLER.1, 30_000), false, &options)
        .unwrap();
    assert!(attached);
    assert_eq!(owner.view()[&key].mode, SMALLER);
}

#[test]
fn another_identity_or_device_and_a_stale_mode_never_claim_the_panel() {
    for case in ["identity", "device", "mode", "serial", "expired", "gone"] {
        let mut owner = Owner::new(Fake::default());
        let mut key = identity("shared");
        let mut options = stream_options("phone");
        let first = owner.acquire(key, INITIAL, false, &options).unwrap().0;
        owner.release(key, None);
        match case {
            "identity" => key = identity("different"),
            "device" => options = stream_options("tablet"),
            "mode" => {
                owner.platform.modes.borrow_mut().insert(first.id, SMALLER);
            }
            "serial" => owner.platform.native.borrow_mut()[0].serial ^= 1,
            "expired" => owner.platform.pause(Duration::from_secs(1)),
            "gone" => owner.platform.unplug(first.id),
            _ => unreachable!(),
        }
        let began = owner.platform.now();
        let next = owner.acquire(key, INITIAL, false, &options).unwrap().0;
        assert_ne!(next.id, first.id, "{case}");
        assert!(owner.platform.now() - began <= POLL, "{case}");
        owner.stop();
    }
}

#[test]
fn stop_and_sleep_end_the_opportunity_to_reclaim_immediately() {
    for sleep in [false, true] {
        let mut owner = Owner::new(Fake::default());
        let key = identity("shared");
        let first = owner
            .acquire(key, INITIAL, false, &stream_options("phone"))
            .unwrap()
            .0;
        owner.release(key, None);
        if sleep {
            owner.platform.awake.set(false);
            owner.maintain();
            assert!(owner.idle.is_none());
            assert!(owner.platform.released.borrow().is_empty());
            assert_eq!(owner.platform.holds.get(), 0);
            owner.platform.awake.set(true);
        }
        owner.stop();
        assert_eq!(*owner.platform.released.borrow(), [first.id]);
        owner.maintain();
        assert!(owner.stopped());
    }
}

#[test]
fn a_stuck_panel_leaves_time_for_an_ordinary_launch() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("shared");
    let options = stream_options("phone");
    let first = owner.acquire(key, INITIAL, false, &options).unwrap().0;
    owner.release(key, None);
    owner.platform.stuck.set(Some(first.id));
    let began = owner.platform.now();
    let (fresh, joined) = owner.acquire(key, SMALLER, false, &options).unwrap();
    assert!(!joined);
    assert_ne!(fresh.id, first.id);
    assert_eq!(owner.platform.shown(fresh.id), Some(SMALLER));
    assert!(owner.platform.now() - began <= handoff::RESIZE + POLL);
    assert!(handoff::RESIZE + DISAPPEAR + 2 * APPEAR + CHANGE < super::super::COMMAND_BUDGET);
}

/// The rates devices measure on their own screens, and 59.94, with what macOS shows for them.
const MEASURED: [(u32, u32); 8] = [
    (119_988, 120_000),
    (120_028, 120_000),
    (59_940, 60_000),
    (59_951, 60_000),
    (90_000, 90_000),
    (143_998, 144_000),
    (165_003, 165_000),
    (239_760, 240_000),
];

#[test]
fn a_measured_refresh_launches_changes_and_returns_at_the_whole_rate_macos_shows() {
    for (asked, shown) in MEASURED {
        let mut owner = Owner::new(Fake::default());
        owner.platform.whole_rates.set(true);
        let key = identity("client");
        let (first, _) = owner
            .acquire(key, (2560, 1600, asked), false, &VirtualOptions::default())
            .unwrap();
        assert_eq!(first.mode, (2560, 1600, shown), "launch at {asked}");
        // A paused stream comes back, and so does the mode after a new layout.
        owner.repair_mode(key).unwrap();
        assert_eq!(owner.feed(key).unwrap().mode, first.mode);
        // The device measures again while it streams, then turns.
        assert_eq!(owner.rate(key, asked, true).unwrap(), shown);
        assert_eq!(owner.rate(key, asked, false).unwrap(), shown);
        owner.set_mode(key, (1600, 2560, asked)).unwrap();
        owner.reshape(key, (2560, 1600), false).unwrap();
        assert_eq!(owner.view()[&key].mode, first.mode);
        assert_eq!(owner.platform.shown(first.id), Some(first.mode));
        assert!(owner.platform.picked.borrow().is_empty(), "{asked}");
        assert_eq!(owner.view()[&key].id, first.id, "one display throughout");
    }
}

#[test]
fn a_measured_refresh_reuses_the_display_of_the_stream_before() {
    let mut owner = Owner::new(Fake::default());
    owner.platform.whole_rates.set(true);
    let key = identity("client");
    let options = VirtualOptions {
        relaunch_client: Some("device".into()),
        ..VirtualOptions::default()
    };
    let (first, _) = owner
        .acquire(key, (2560, 1600, 120_000), false, &options)
        .unwrap();
    owner.release(key, None);
    let (next, _) = owner
        .acquire(key, (2560, 1600, 119_988), false, &options)
        .unwrap();
    assert_eq!((next.id, next.mode), (first.id, first.mode));
}

#[test]
fn another_rate_or_size_than_the_whole_one_is_still_refused() {
    for remembered in [
        (2560, 1600, 60_000),
        (2560, 1600, 119_000),
        (2560, 1440, 120_000),
    ] {
        let mut owner = Owner::new(Fake::default());
        owner.platform.whole_rates.set(true);
        owner.platform.remembered.set(Some(remembered));
        owner.platform.unlisted.set(true);
        let error = owner
            .acquire(
                identity("client"),
                (2560, 1600, 119_988),
                false,
                &VirtualOptions::default(),
            )
            .unwrap_err();
        assert!(error.to_string().contains("did not show"), "{error:#}");
    }
}

#[test]
fn a_dense_display_keeps_its_density_until_the_device_asks_for_another() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("tablet");
    let tablet = (2752, 2064, 120_000);
    let options = VirtualOptions {
        dense: true,
        ..stream_options("tablet")
    };
    let first = owner.acquire(key, tablet, false, &options).unwrap().0;
    assert_eq!(owner.platform.dots(first.id), Some(2));
    // Turned, slowed down and laid out again.
    owner.reshape(key, (2064, 2752), false).unwrap();
    owner.rate(key, 60_000, true).unwrap();
    owner.repair_mode(key).unwrap();
    assert_eq!(owner.platform.dots(first.id), Some(2));
    // macOS lost the display: the next one is dense as well.
    owner.platform.unplug(first.id);
    let second = owner.feed(key).unwrap();
    assert_ne!(second.id, first.id);
    assert_eq!(owner.platform.dots(second.id), Some(2));
    // The device starts again without it, before and after its last stream let go.
    let plain = stream_options("tablet");
    let slower = (2064, 2752, 60_000);
    let next = owner.acquire(key, slower, false, &plain).unwrap().0;
    assert_eq!(
        (next.id, owner.platform.dots(next.id)),
        (second.id, Some(1))
    );
    assert!(owner.set_dense(key, true).is_err(), "shared");
    owner.release(key, None);
    owner.set_dense(key, true).unwrap();
    assert_eq!(owner.platform.dots(next.id), Some(2));
    owner.release(key, None);
    let again = owner.acquire(key, slower, false, &plain).unwrap().0;
    assert_eq!(
        (again.id, owner.platform.dots(again.id)),
        (second.id, Some(1))
    );
}

#[test]
fn a_size_macos_keeps_at_one_pixel_a_point_still_streams_and_is_asked_once() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("phone");
    let (small, turned, large) = (
        (1920, 1080, 120_000),
        (1080, 1920, 120_000),
        (2560, 1440, 120_000),
    );
    owner.platform.only_plain.set(Some((1920, 1080)));
    let options = VirtualOptions {
        dense: true,
        ..stream_options("phone")
    };
    let look = |owner: &Owner<Fake>, view: View| {
        let look = owner.view()[&key].look;
        let dots = owner.platform.dots(view.id);
        assert_eq!(dots, Some(density(view.mode, look.dense)), "the truth");
        (look.dense, look.hdr)
    };
    let first = owner.acquire(key, small, true, &options).unwrap().0;
    assert_eq!(look(&owner, first), (false, true), "HDR stays");
    assert_eq!(owner.platform.shown(first.id), Some(small));
    assert_eq!(owner.platform.picked.borrow().len(), 1);
    assert!(owner.platform.released.borrow().is_empty(), "the first one");
    // Nothing waits for it again: a repair, the scale set once more, the device's next start, which
    // gets the same display back, one macOS lost, and a display of its own.
    let asked = owner.platform.now();
    owner.repair_mode(key).unwrap();
    owner.set_dense(key, true).unwrap();
    owner.release(key, None);
    let next = owner.acquire(key, small, true, &options).unwrap().0;
    assert_eq!((next.id, look(&owner, next)), (first.id, (false, true)));
    owner.platform.unplug(next.id);
    let lost = owner.feed(key).unwrap();
    assert!(lost.id != next.id && look(&owner, lost) == (false, true));
    owner.release(key, None);
    let other = owner.acquire(key, small, false, &options).unwrap().0;
    assert!(other.id != lost.id && look(&owner, other) == (false, false));
    assert!(owner.platform.now() - asked < OTHER_MODE);
    assert_eq!(owner.platform.picked.borrow().len(), 1);
    // Other sizes still get it, also on the way there and back.
    owner.reshape(key, (large.0, large.1), false).unwrap();
    owner.set_dense(key, true).unwrap();
    assert!(look(&owner, owner.view()[&key]).0);
    owner.reshape(key, (small.0, small.1), false).unwrap();
    assert!(!look(&owner, owner.view()[&key]).0);
    owner.reshape(key, (turned.0, turned.1), false).unwrap();
    owner.set_dense(key, true).unwrap();
    assert!(look(&owner, owner.view()[&key]).0);
    assert!(owner.platform.now() - asked < OTHER_MODE);
}

#[test]
fn a_wrong_size_or_rate_is_an_error_whatever_the_density() {
    for remembered in [(1280, 720, 60_000), (1920, 1080, 60_000)] {
        for dense in [false, true] {
            let mut owner = Owner::new(Fake::default());
            owner.platform.remembered.set(Some(remembered));
            owner.platform.unlisted.set(true);
            let options = VirtualOptions {
                dense,
                ..VirtualOptions::default()
            };
            let key = identity("phone");
            let wanted = (1920, 1080, 120_000);
            assert!(owner.acquire(key, wanted, false, &options).is_err());
            assert!(owner.view().is_empty());
        }
    }
}

#[test]
fn a_display_has_hdr_exactly_while_its_stream_asks_for_it() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("tablet");
    let options = stream_options("tablet");
    let hdr = |owner: &Owner<Fake>, view: View| {
        assert_eq!(
            owner.view()[&key].look.hdr,
            owner.platform.hdr.borrow()[&view.id]
        );
        view.look.hdr
    };
    let first = owner.acquire(key, INITIAL, true, &options).unwrap().0;
    assert!(hdr(&owner, first));
    // Another size, rate and density, a repair, and a display macOS lost.
    owner.reshape(key, (1440, 2560), false).unwrap();
    owner.rate(key, 60_000, true).unwrap();
    owner.set_dense(key, true).unwrap();
    owner.repair_mode(key).unwrap();
    assert!(owner.platform.hdr.borrow()[&first.id]);
    owner.platform.unplug(first.id);
    let second = owner.feed(key).unwrap();
    assert!(second.id != first.id && hdr(&owner, second));
    // The device starts again without HDR while its last stream won't let go, so the host waited in
    // vain: the same display. Otherwise it gets a new one, for the programs that run already.
    let turned = (1440, 2560, 60_000);
    let next = owner.acquire(key, turned, false, &options).unwrap().0;
    assert!(next.id == second.id && !hdr(&owner, next));
    owner.release(key, None);
    owner.release(key, None);
    let again = owner.acquire(key, turned, true, &options).unwrap().0;
    assert!(again.id != second.id && hdr(&owner, again));
    // One who joins changes nothing, whatever it asks for.
    let join = VirtualOptions {
        joins: true,
        ..VirtualOptions::default()
    };
    assert!(hdr(&owner, owner.view()[&key]));
    let (joined, _) = owner.acquire(key, turned, false, &join).unwrap();
    assert!(hdr(&owner, joined));
    assert!(!owner.set_hdr(key, false).unwrap(), "shared");
    owner.release(key, None);
    assert!(owner.set_hdr(key, false).unwrap());
    assert!(!owner.platform.hdr.borrow()[&again.id]);
}

#[test]
fn a_macos_without_hdr_for_virtual_displays_gives_sdr() {
    let mut owner = Owner::new(Fake::default());
    owner.platform.only_sdr.set(true);
    let key = identity("tablet");
    let view = owner
        .acquire(key, INITIAL, true, &VirtualOptions::default())
        .unwrap()
        .0;
    assert!(!view.look.hdr && !owner.platform.hdr.borrow()[&view.id]);
    assert!(!owner.set_hdr(key, true).unwrap());
    assert!(owner.set_hdr(key, false).unwrap());
    owner.platform.only_sdr.set(false);
    owner.platform.ignores_hdr.set(true);
    assert!(!owner.set_hdr(key, true).unwrap());
    assert!(!owner.view()[&key].look.hdr);
}

#[test]
fn hdr_needs_a_yes_from_macos_or_from_the_menu_bar_app() {
    let late = Duration::from_millis(500);
    for (told, hdr) in [
        (None, false),
        (Some((Duration::ZERO, false)), false),
        (Some((Duration::ZERO, true)), true),
        (Some((late, true)), true),
    ] {
        let mut owner = Owner::new(Fake::default());
        let began = owner.platform.now();
        owner.platform.silent.set(true);
        owner
            .platform
            .told
            .set(told.map(|(after, beyond)| (began + after, beyond)));
        let options = VirtualOptions::default();
        let view = owner.acquire(identity("tablet"), INITIAL, true, &options);
        assert_eq!(view.unwrap().0.look.hdr, hdr, "{told:?}");
        assert!(owner.platform.now() - began <= HDR_TOLD, "{told:?}");
    }
}

#[test]
fn a_display_that_lost_its_hdr_is_not_used_again_for_it() {
    for (mode, silent) in [(SMALLER, false), (INITIAL, false), (INITIAL, true)] {
        let mut owner = Owner::new(Fake::default());
        let key = identity("tablet");
        let options = stream_options("tablet");
        let first = owner.acquire(key, INITIAL, true, &options).unwrap().0;
        owner.release(key, None);
        owner.platform.silent.set(silent);
        let now = owner.platform.now();
        owner.platform.told.set(silent.then_some((now, true)));
        owner.platform.drops_hdr.set(Some(first.id));
        if mode == INITIAL {
            owner.platform.hdr.borrow_mut().insert(first.id, false);
        }
        let next = owner.acquire(key, mode, true, &options).unwrap().0;
        assert!(next.id != first.id && next.look.hdr, "{mode:?} {silent}");
        assert!(owner.platform.hdr.borrow()[&next.id]);
    }
}

#[test]
fn a_start_with_other_hdr_waits_for_the_last_stream_of_its_device_only() {
    let folds = Some([(INITIAL.0, INITIAL.1), (INITIAL.1, INITIAL.0)]);
    for screens in [None, folds] {
        let mut owner = Owner::new(Fake::default());
        let key = identity("shared");
        let options = |device: &str| VirtualOptions {
            device: Some(device.into()),
            screens,
            ..stream_options(device)
        };
        let waits = |owner: &Owner<Fake>, device: &str, hdr| {
            owner.view()[&key].left_with_other_hdr(identity(device), hdr)
        };
        let [phone, tablet] = ["phone", "tablet"].map(|device| Some(identity(device)));
        let first = owner.acquire(key, INITIAL, false, &options("phone"));
        let first = first.unwrap().0;
        assert!(waits(&owner, "phone", true));
        assert!(!waits(&owner, "phone", false), "nothing changes");
        assert!(!waits(&owner, "tablet", true), "it joins");
        // Another device comes, and one of the two leaves: the other counts.
        for (leaves, left, stays) in [(tablet, "tablet", "phone"), (phone, "phone", "tablet")] {
            owner
                .acquire(key, INITIAL, false, &options("tablet"))
                .unwrap();
            assert!(!waits(&owner, stays, true), "another still uses it");
            owner.release(key, leaves);
            assert!(waits(&owner, stays, true) && !waits(&owner, left, true));
        }
        // Let go, as the host waited for: a new display, which every program sees as it is.
        owner.release(key, tablet);
        let next = owner.acquire(key, INITIAL, true, &options("tablet"));
        let next = next.unwrap().0;
        assert!(next.id != first.id && next.look.hdr);
    }
}

#[test]
fn a_lost_display_comes_back_without_hdr_rather_than_not_at_all() {
    let mut owner = Owner::new(Fake::default());
    let key = identity("tablet");
    let options = stream_options("tablet");
    let first = owner.acquire(key, INITIAL, true, &options).unwrap().0;
    owner.platform.hdr.borrow_mut().insert(first.id, false);
    owner.repair_mode(key).unwrap();
    assert!(owner.platform.hdr.borrow()[&first.id], "repaired");
    owner.platform.refuses_hdr.set(true);
    owner.platform.unplug(first.id);
    let second = owner.feed(key).unwrap();
    assert!(second.id != first.id && !second.look.hdr);
}

#[test]
fn a_refused_hdr_mode_still_gives_the_stream_a_display() {
    let mut owner = Owner::new(Fake::default());
    owner.platform.refuses_hdr.set(true);
    let key = identity("tablet");
    let view = owner
        .acquire(key, INITIAL, true, &VirtualOptions::default())
        .unwrap()
        .0;
    assert!(!view.look.hdr);
    assert_eq!(owner.platform.shown(view.id), Some(INITIAL));
    assert_eq!(owner.platform.released.borrow().len(), 1, "the refused one");
}
