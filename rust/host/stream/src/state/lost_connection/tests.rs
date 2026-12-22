//! When a display waits for a device whose connection was lost, and what ends the wait.

use super::*;
use crate::{
    display_session::{Ready, tests::retained_display},
    state::test_support::Fixture,
};
use butterpollo_session::state::Client;

/// Longer than the ordinary restore delay, shorter than the wait.
const TEN_SECONDS: Duration = Duration::from_secs(10);

struct FakePc {
    locked: Mutex<Option<bool>>,
    slept: Mutex<Option<Duration>>,
    used: Mutex<Option<Arc<AtomicBool>>>,
    sees: Arc<AtomicBool>,
    refuses: AtomicBool,
    /// The watches that run now.
    watches: Arc<()>,
}
struct FakeWatch(Arc<AtomicBool>, #[allow(dead_code)] Arc<()>);
impl Watching for FakeWatch {
    fn sees(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
impl Pc for FakePc {
    fn locked(&self) -> Option<bool> {
        *locked(&self.locked)
    }
    fn slept(&self) -> Option<Duration> {
        *locked(&self.slept)
    }
    fn watch(&self, used: Arc<AtomicBool>) -> Result<Box<dyn Watching>> {
        anyhow::ensure!(!self.refuses.load(Ordering::Acquire), "no raw input");
        *locked(&self.used) = Some(used);
        Ok(Box::new(FakeWatch(self.sees.clone(), self.watches.clone())))
    }
}
impl FakePc {
    fn watching(&self) -> bool {
        Arc::strong_count(&self.watches) > 1
    }
}

struct Setup {
    fixture: Fixture,
    paired: Client,
    pc: Arc<FakePc>,
}
impl Setup {
    fn new(settings: &str) -> Self {
        let fixture = Fixture::new();
        *fixture.host.config.write().unwrap() = Config::parse(settings).unwrap();
        let pc = Arc::new(FakePc {
            locked: Mutex::new(Some(false)),
            slept: Mutex::new(Some(Duration::from_secs(500))),
            used: Mutex::default(),
            sees: Arc::new(AtomicBool::new(true)),
            refuses: AtomicBool::new(false),
            watches: Arc::new(()),
        });
        fixture.host.lost_connections.use_pc(pc.clone());
        let paired = fixture.client(u32::MAX);
        Self {
            fixture,
            paired,
            pc,
        }
    }
    fn launch(&self, device: &str) -> Launch {
        let mut client = self.paired.clone();
        client.uuid = device.into();
        self.fixture.launch(client, Role::Stream)
    }
    /// `device` streams on a display of its own.
    fn streams(&self, device: &str) -> Launch {
        let host = &self.fixture.host;
        let config = host.config.read().unwrap().clone();
        let display = retained_display(host, &config);
        let launch = self.launch(device);
        host.stream_took_display(&launch, &display);
        locked(&host.app_display).insert(device.into(), (display, None));
        launch
    }
    /// `device` streamed, and its connection was lost ten seconds ago.
    fn lost(&self, device: &str) {
        let launch = self.streams(device);
        self.fixture.host.note_lost_connection(&launch);
        self.gone_since(device, TEN_SECONDS);
    }
    fn gone_since(&self, device: &str, ago: Duration) {
        let mut displays = locked(&self.fixture.host.app_display);
        displays.get_mut(device).unwrap().1 = Instant::now().checked_sub(ago);
    }
    fn with_display<R>(&self, device: &str, look: impl FnOnce(&Ready) -> R) -> R {
        look(&locked(&self.fixture.host.app_display)[device].0)
    }
    /// A pass of housekeeping, and the devices whose display is left.
    fn kept(&self) -> Vec<String> {
        self.fixture.host.reap_paused_display();
        locked(&self.fixture.host.app_display)
            .keys()
            .cloned()
            .collect()
    }
}

#[test]
fn a_lost_connection_keeps_the_display_and_leaving_does_not() {
    let setup = Setup::new("");
    setup.lost("phone");
    assert_eq!(setup.kept(), ["phone"]);
    assert!(setup.pc.watching());

    let setup = Setup::new("");
    setup.streams("phone");
    setup.gone_since("phone", TEN_SECONDS);
    assert!(setup.kept().is_empty());
    assert!(!setup.pc.watching());
}

#[test]
fn a_game_in_its_own_windows_session_keeps_no_display() {
    let setup = Setup::new("");
    let mut launch = setup.streams("phone");
    launch.isolated = true;
    setup.fixture.host.note_lost_connection(&launch);
    setup.gone_since("phone", TEN_SECONDS);
    assert!(setup.kept().is_empty());
}

#[test]
fn the_display_goes_when_the_device_has_not_come_back_within_a_minute() {
    let setup = Setup::new("");
    setup.lost("phone");
    let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds));
    setup.with_display("phone", |display| display.loss.mark(ago(58).unwrap()));
    assert_eq!(setup.kept(), ["phone"]);
    setup.with_display("phone", |display| display.loss.mark(ago(60).unwrap()));
    assert!(setup.kept().is_empty());
    // Nobody watches the keyboard and mouse any longer than needed.
    assert!(setup.kept().is_empty());
    assert!(!setup.pc.watching());
}

#[test]
fn a_delay_someone_chose_stays() {
    let setup = Setup::new("dd_config_revert_delay=5000");
    setup.lost("phone");
    assert!(setup.kept().is_empty());

    // The device's or game's own.
    let setup = Setup::new("");
    let launch = setup.streams("phone");
    setup.with_display("phone", |display| {
        display.set_after_stream([("dd_config_revert_delay".into(), "5000".into())].into())
    });
    setup.fixture.host.note_lost_connection(&launch);
    setup.gone_since("phone", TEN_SECONDS);
    assert!(setup.kept().is_empty());
}

#[test]
fn whoever_uses_locks_or_wakes_the_pc_gets_the_monitors_back_at_once() {
    type Change = fn(&FakePc);
    let changes: [(&str, Change); 7] = [
        ("used", |pc| {
            let used = locked(&pc.used).clone().unwrap();
            used.store(true, Ordering::Release);
        }),
        ("blind", |pc| pc.sees.store(false, Ordering::Release)),
        ("locked", |pc| *locked(&pc.locked) = Some(true)),
        ("lock unknown", |pc| *locked(&pc.locked) = None),
        ("slept", |pc| {
            *locked(&pc.slept) = Some(Duration::from_secs(530));
        }),
        ("sleep unknown", |pc| *locked(&pc.slept) = None),
        ("nothing", |_| ()),
    ];
    for (what, change) in changes {
        let setup = Setup::new("");
        setup.lost("phone");
        assert_eq!(setup.kept(), ["phone"], "{what}");
        change(&setup.pc);
        assert_eq!(setup.kept().is_empty(), what != "nothing", "{what}");
    }

    // Without a watch somebody could sit before dark monitors unnoticed.
    let setup = Setup::new("");
    setup.pc.refuses.store(true, Ordering::Release);
    setup.lost("phone");
    assert!(setup.kept().is_empty());
}

/// The control loop hears of the silence only after the PC woke.
#[test]
fn a_connection_that_ended_because_the_pc_slept_was_not_lost() {
    let setup = Setup::new("");
    let launch = setup.streams("phone");
    *locked(&setup.pc.slept) = Some(Duration::from_secs(900));
    setup.fixture.host.note_lost_connection(&launch);
    setup.gone_since("phone", TEN_SECONDS);
    assert!(setup.kept().is_empty());
}

#[test]
fn another_devices_stream_takes_over_and_a_guests_does_not() {
    let setup = Setup::new("");
    setup.lost("phone");
    let mut guest = setup.launch("guest");
    guest.options.insert(
        butterpollo_session::multiclient::LAUNCH_OPTION.into(),
        "1".into(),
    );
    let display = retained_display(&setup.fixture.host, &Config::default());
    setup.fixture.host.stream_took_display(&guest, &display);
    assert_eq!(setup.kept(), ["phone"]);

    setup.streams("tablet");
    assert_eq!(setup.kept(), ["tablet"]);
}

/// Both screens of a device drop out together, and either may be back first.
#[test]
fn a_devices_two_screens_wait_for_each_other() {
    let second = butterpollo_session::state::second_screen_uuid("phone");
    for (first_back, waits) in [(second.as_str(), "phone"), ("phone", second.as_str())] {
        let setup = Setup::new("");
        setup.lost("phone");
        setup.lost(&second);
        let launch = setup.launch(first_back);
        let display = locked(&setup.fixture.host.app_display)[first_back]
            .0
            .clone();
        setup.fixture.host.stream_took_display(&launch, &display);
        assert!(setup.with_display(waits, |display| display.loss.waits()));
        assert_eq!(setup.kept().len(), 2, "{first_back} is back first");
    }
}

/// The session's end takes the display itself, and nothing may be left that reads the mouse.
#[test]
fn a_display_that_went_with_its_session_leaves_no_watch_behind() {
    let setup = Setup::new("");
    setup.lost("phone");
    assert_eq!(setup.kept(), ["phone"]);
    let host = &setup.fixture.host;
    let gone = std::mem::take(&mut *locked(&host.app_display));
    drop(gone);
    assert!(setup.pc.watching());
    assert!(crate::runtime::keeps_house(host) && !crate::runtime::idle(host));
    assert!(setup.kept().is_empty());
    assert!(!setup.pc.watching());
    assert!(!crate::runtime::keeps_house(host) && crate::runtime::idle(host));
}

#[test]
fn the_device_that_came_back_leaves_as_ever() {
    let setup = Setup::new("");
    setup.lost("phone");
    let launch = setup.launch("phone");
    {
        let display = locked(&setup.fixture.host.app_display)["phone"].0.clone();
        setup.fixture.host.stream_took_display(&launch, &display);
        assert_eq!(setup.kept(), ["phone"], "a stream holds it");
    }
    setup.gone_since("phone", TEN_SECONDS);
    assert!(setup.kept().is_empty());
}

#[test]
fn guests_and_monitors_that_drop_out_keep_nothing() {
    for role in [Role::RemoteMonitor, Role::InputOnly] {
        let setup = Setup::new("");
        let mut launch = setup.streams("phone");
        launch.role = role;
        setup.fixture.host.note_lost_connection(&launch);
        assert!(!setup.with_display("phone", |display| display.loss.waits()));
    }
    let setup = Setup::new("");
    let mut launch = setup.streams("phone");
    launch.options.insert(
        butterpollo_session::multiclient::LAUNCH_OPTION.into(),
        "1".into(),
    );
    setup.fixture.host.note_lost_connection(&launch);
    assert!(!setup.with_display("phone", |display| display.loss.waits()));
}

/// The game ending and the host stopping do not wait for the device.
#[test]
fn a_waiting_display_goes_with_the_game_and_with_the_host() {
    let setup = Setup::new("");
    setup.lost("phone");
    assert_eq!(setup.kept(), ["phone"]);
    setup.fixture.host.stop_app(AppStop::Test);
    assert!(setup.kept().is_empty());

    let setup = Setup::new("");
    setup.lost("phone");
    assert_eq!(setup.kept(), ["phone"]);
    assert!(setup.fixture.host.has_displays_to_release());
    setup.fixture.host.release_displays_for_shutdown();
    assert!(!setup.fixture.host.has_displays_to_release());
}
