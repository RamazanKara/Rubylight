//! The display link against a compositor of a few lines that speaks the wire protocol.
use super::*;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
};

#[test]
fn silent_registry_does_not_block_the_next_reader() {
    static SLOT: crate::discovery::Discovery<Link> = crate::discovery::Discovery::new();
    let (client, mut compositor) = UnixStream::pair().unwrap();
    compositor
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let until = || Instant::now() + Duration::from_millis(30);
    let result = SLOT.get(
        until(),
        |_| true,
        move || discover(Connection::from_socket(client)?),
    );
    assert!(result.is_err());
    // The real Wayland registry request is on the wire. Leave it unanswered.
    compositor.read_exact(&mut [0; 8]).unwrap();
    let start = Instant::now();
    assert!(
        SLOT.get(until(), |_| true, || panic!("duplicate registry"))
            .is_err()
    );
    assert!(start.elapsed() < Duration::from_secs(1));
    drop(compositor);
}

const HEAD: u32 = 0xff00_0000;
fn words(all: &[i32]) -> Vec<u8> {
    all.iter().flat_map(|word| word.to_ne_bytes()).collect()
}
fn text(text: &str) -> Vec<u8> {
    let mut all = words(&[text.len() as i32 + 1]);
    all.extend_from_slice(text.as_bytes());
    all.resize(all.len() + 4 - text.len() % 4, 0);
    all
}
/// How the compositor tells of a layout it took.
#[derive(Clone, Copy, PartialEq)]
enum Says {
    /// Everything, closed by `Done`, as the protocol has it.
    Done,
    /// The change without the `Done`.
    NoDone,
    /// One change after the other, without an end.
    NoEnd,
    /// Nothing at all until it is asked for a frame; then only its outputs change.
    Hyprland,
    /// Nothing, as it draws no frame.
    Still,
    /// That it leaves.
    Leaves,
}
struct Compositor {
    socket: UnixStream,
    manager: u32,
    configuration: u32,
    serial: i32,
    x: i32,
    /// The displays of the configuration, on or off.
    told: Vec<(u32, bool)>,
    outputs: Arc<crate::Shared>,
    frames: mpsc::Receiver<()>,
    /// Each configuration of a Hyprland.
    asked: mpsc::Sender<Vec<(u32, bool)>>,
}
impl Compositor {
    fn send(&mut self, object: u32, event: u32, body: &[u8]) {
        let mut all = object.to_ne_bytes().to_vec();
        all.extend_from_slice(&(((body.len() as u32 + 8) << 16) | event).to_ne_bytes());
        all.extend_from_slice(body);
        let _ = self.socket.write_all(&all);
    }
    fn done(&mut self) {
        self.serial += 1;
        self.send(self.manager, 1, &words(&[self.serial]));
    }
    fn place(&mut self, head: u32) {
        self.send(head, 4, &words(&[1]));
        self.send(head, 6, &words(&[self.x, 0]));
    }
    fn run(mut self, says: Says) {
        let mut head = [0; 8];
        while self.socket.read_exact(&mut head).is_ok() {
            let word = |at: usize| u32::from_ne_bytes(head[at..at + 4].try_into().unwrap());
            let (object, request, size) = (word(0), word(4) & 0xffff, word(4) >> 16);
            let mut body = vec![0; size as usize - 8];
            self.socket.read_exact(&mut body).unwrap();
            let arg = |at: usize| u32::from_ne_bytes(body[at..at + 4].try_into().unwrap());
            match (object, request) {
                // The registry, with one global.
                (1, 1) => {
                    let global = [words(&[1]), text("zwlr_output_manager_v1"), words(&[4])];
                    self.send(arg(0), 0, &global.concat());
                }
                (1, 0) => {
                    self.send(arg(0), 0, &words(&[0]));
                    self.send(1, 1, &arg(0).to_ne_bytes());
                }
                (2, 0) => {
                    self.manager = arg(body.len() - 4);
                    for (head, name) in [(HEAD, "HEADLESS-2"), (HEAD + 1, "DP-1")] {
                        self.send(self.manager, 0, &head.to_ne_bytes());
                        self.send(head, 0, &text(name));
                        self.place(head);
                    }
                    self.done();
                }
                (object, 0) if object == self.manager => {
                    assert_eq!(arg(4), self.serial as u32);
                    self.configuration = arg(0);
                    self.told.clear();
                }
                // enable_head and disable_head
                (object, 0) if object == self.configuration => self.told.push((arg(4), true)),
                (object, 1) if object == self.configuration => self.told.push((arg(0), false)),
                (object, 2) if object == self.configuration => {
                    self.x += 100;
                    if matches!(says, Says::Hyprland | Says::Still) {
                        let _ = self.asked.send(self.told.clone());
                    }
                    if says == Says::Still {
                        continue;
                    }
                    if says == Says::Leaves {
                        self.send(self.manager, 2, &[]);
                        continue;
                    }
                    if says == Says::Hyprland {
                        // The frames asked for before came too early.
                        while self.frames.try_recv().is_ok() {}
                        self.frames.recv_timeout(Duration::from_secs(2)).unwrap();
                        self.send(object, 0, &[]);
                        std::thread::sleep(Duration::from_millis(10));
                        if let Some((_, on)) = self.told.iter().find(|(head, _)| *head == HEAD) {
                            let shown = on.then(|| output("HEADLESS-2", self.x));
                            self.outputs.publish(shown.into_iter().collect());
                        }
                        continue;
                    }
                    assert_eq!(self.told, [(HEAD, true), (HEAD + 1, true)]);
                    self.place(HEAD);
                    if says == Says::Done {
                        self.done();
                    }
                    self.send(object, 0, &[]);
                    for _ in 0..if says == Says::NoEnd { 400 } else { 0 } {
                        std::thread::sleep(Duration::from_millis(5));
                        self.place(HEAD);
                    }
                }
                _ => {}
            }
        }
    }
}
type Told = mpsc::Receiver<Vec<(u32, bool)>>;
fn desktop(says: Says) -> (Arc<Link>, Arc<crate::Shared>, mpsc::Sender<()>, Told) {
    let (client, socket) = UnixStream::pair().unwrap();
    let outputs = Arc::new(crate::Shared::default());
    outputs.publish(vec![output("HEADLESS-2", 0)]);
    let (draw, frames) = mpsc::channel();
    let (asked, told) = mpsc::channel();
    let compositor = Compositor {
        socket,
        manager: 0,
        configuration: 0,
        serial: 0,
        x: 0,
        told: vec![],
        outputs: outputs.clone(),
        frames,
        asked,
    };
    std::thread::spawn(move || compositor.run(says));
    let link = discover(Connection::from_socket(client).unwrap()).unwrap();
    (link, outputs, draw, told)
}
fn output(name: &str, x: i32) -> Output {
    Output {
        name: name.into(),
        rect: crate::RECT {
            left: x,
            top: 0,
            right: x + 1280,
            bottom: 800,
        },
        mode: (1280, 800),
        refresh_mhz: 90_000,
        scale: 1,
        ..Default::default()
    }
}
fn to(x: i32) -> impl Fn(&[Head]) -> Result<Vec<Change>> {
    move |heads| {
        assert_eq!(heads[0].position.0, x - 100, "planned on an old layout");
        Ok(vec![Change {
            position: Some((x, 0)),
            ..Change::of("HEADLESS-2")
        }])
    }
}

#[test]
fn a_done_that_never_comes_does_not_end_a_launch() {
    for says in [Says::Done, Says::NoDone] {
        let (link, ..) = desktop(says);
        for x in [100, 200, 300] {
            apply_on(&link, None, &to(x)).unwrap();
        }
    }
}
#[test]
fn a_layout_that_never_rests_is_given_up() {
    let (link, ..) = desktop(Says::NoEnd);
    apply_on(&link, None, &to(100)).unwrap();
    let start = Instant::now();
    let error = apply_on(&link, None, &to(200)).unwrap_err();
    assert!(error.to_string().contains("kept changing"), "{error:#}");
    assert!(start.elapsed() < Duration::from_secs(2));
}
/// An idle Hyprland answers only once it draws. The protocol has DP-1 on all the time, which is
/// off: the configuration must not switch it on again.
#[test]
fn hyprland_draws_and_its_outputs_tell_the_layout() {
    let (link, outputs, draw, told) = desktop(Says::Hyprland);
    let hyprland = Hyprland {
        outputs: &outputs,
        draw: &|| Ok(draw.send(())?),
        mirrors: &|| Ok(vec![]),
        patience: APPLY,
    };
    for x in [100, 200, 300] {
        let start = Instant::now();
        let plan = |heads: &[Head]| {
            assert!(heads[0].enabled && !heads[1].enabled);
            to(x)(heads)
        };
        apply_on(&link, Some(hyprland), &plan).unwrap();
        assert!(start.elapsed() < SETTLE, "{:?}", start.elapsed());
        assert_eq!(told.recv_timeout(SETTLE).unwrap(), [(HEAD, true)]);
        assert_eq!(outputs.lock().outputs, [output("HEADLESS-2", x)]);
    }
}
/// Hyprland would still make the change once it draws, long after the launch failed.
#[test]
fn a_change_without_an_answer_is_taken_back() {
    let (link, outputs, _draw, told) = desktop(Says::Still);
    let drawn = std::cell::Cell::new(0);
    let hyprland = Hyprland {
        outputs: &outputs,
        draw: &|| {
            drawn.set(drawn.get() + 1);
            Ok(())
        },
        mirrors: &|| Ok(vec![]),
        patience: FRAME / 2,
    };
    let to = |name: &str, on| Change {
        enabled: Some(on),
        ..Change::of(name)
    };
    let plan = |_: &[Head]| Ok(vec![to("HEADLESS-2", false), to("DP-1", true)]);
    let error = apply_on(&link, Some(hyprland), &plan).unwrap_err();
    assert!(error.to_string().contains("did not answer"), "{error:#}");
    let next = || told.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(next(), [(HEAD, false), (HEAD + 1, true)]);
    assert_eq!(next(), [(HEAD, true)]);
    // For the change, and for what was taken back.
    assert_eq!(drawn.get(), 2);
}
/// The layout from before the stream has to come once Hyprland draws, and a launch that failed must
/// not move the PC's own display then.
#[test]
fn a_move_without_an_answer_is_still_to_come() {
    let (link, outputs, _draw, told) = desktop(Says::Still);
    let hyprland = Hyprland {
        outputs: &outputs,
        draw: &|| Ok(()),
        mirrors: &|| Ok(vec![]),
        patience: Duration::from_millis(10),
    };
    let to = |x| {
        let wanted = Change {
            position: Some((x, 0)),
            ..Change::of("HEADLESS-2")
        };
        move |heads: &[Head]| {
            let open = !wanted.met_by(&heads[0]);
            Ok(open.then(|| wanted.clone()).into_iter().collect())
        }
    };
    let asked = |x| {
        apply_on(&link, Some(hyprland), &to(x)).unwrap_err();
        assert_eq!(told.try_recv().unwrap(), [(HEAD, true)]);
        assert!(told.try_recv().is_err(), "taken back");
    };
    asked(-1920);
    // There still, but it would go.
    asked(0);
    // Asked for again, as it has not come.
    asked(-1920);
}
#[test]
fn a_mirror_goes_off_and_on_with_the_display_it_shows() {
    let change = |on| Change {
        enabled: Some(on),
        ..Change::of("HEADLESS-2")
    };
    let pair = || ("DP-1".to_owned(), "HEADLESS-2".to_owned());
    for says in [Says::Hyprland, Says::Still] {
        let (link, outputs, draw, told) = desktop(says);
        let hyprland = Hyprland {
            outputs: &outputs,
            draw: &|| Ok(draw.send(())?),
            mirrors: &|| Ok(vec![pair()]),
            patience: if says == Says::Still { FRAME } else { APPLY },
        };
        let off = apply_on(&link, Some(hyprland), &|_| Ok(vec![change(false)]));
        assert_eq!(off.is_ok(), says == Says::Hyprland);
        assert_eq!(
            told.recv_timeout(SETTLE).unwrap(),
            [(HEAD, false), (HEAD + 1, false)]
        );
        let next = || told.recv_timeout(SETTLE).unwrap();
        if says == Says::Still {
            assert_eq!(next(), [(HEAD, true), (HEAD + 1, true)]);
            assert!(link.shared.state.lock().unwrap().mirrors.is_empty());
            continue;
        }
        // Nothing mirrors a display that is off.
        let none = Hyprland {
            mirrors: &|| Ok(vec![]),
            ..hyprland
        };
        // The mirror only once there is something to mirror.
        apply_on(&link, Some(none), &|_| Ok(vec![change(true)])).unwrap();
        assert_eq!(next(), [(HEAD, true)]);
        assert_eq!(next(), [(HEAD + 1, true)]);
        assert!(link.shared.state.lock().unwrap().mirrors.is_empty());

        // Hyprland read its configuration again: the display is on, and its mirror is one of its
        // own until the next frame. The layout from before has it off.
        let again = |hyprland| {
            link.shared.state.lock().unwrap().mirrors = vec![pair()];
            outputs.publish(vec![output("HEADLESS-2", 0), output("DP-1", 1280)]);
            let off = Change {
                enabled: Some(false),
                ..Change::of("DP-1")
            };
            apply_on(&link, Some(hyprland), &|_| Ok(vec![off.clone()])).unwrap();
            assert!(link.shared.state.lock().unwrap().mirrors.is_empty());
        };
        again(none);
        assert_eq!(next(), [(HEAD + 1, true)]);
        // Or it mirrors already.
        again(hyprland);
        assert!(told.try_recv().is_err());
    }
}
#[test]
fn a_display_that_is_gone_is_not_waited_for() {
    let (link, outputs, ..) = desktop(Says::Leaves);
    let own = output("HEADLESS-2", 0);
    outputs.publish(vec![own.clone(), output("HEADLESS-3", 1280)]);
    let later = outputs.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        later.publish(vec![own]);
    });
    let start = Instant::now();
    assert_eq!(link.shared.listed(&outputs).1.len(), 1);
    assert!(start.elapsed() < SETTLE / 2, "{:?}", start.elapsed());
    // Nor is a compositor that left.
    let other = link.clone();
    std::thread::spawn(move || apply_on(&other, None, &to(100)));
    let start = Instant::now();
    assert!(link.shared.wait(SETTLE, |_| false).closed);
    assert!(start.elapsed() < OVERDUE, "{:?}", start.elapsed());
}
#[test]
fn a_display_is_what_its_output_has() {
    let mode = |refresh_mhz| Mode {
        width: 1280,
        height: 800,
        refresh_mhz,
    };
    let old = |name: &str, enabled, primary| Head {
        name: name.into(),
        serial: "A".into(),
        enabled,
        primary,
        modes: vec![mode(60_000), mode(89_998)],
        mode: enabled.then(|| mode(60_000)),
        position: (-1920, 0),
        scale: 1.,
        ..Default::default()
    };
    let heads = [old("DP-1", true, true), old("DP-2", false, false)];
    let mut shown = output("DP-2", 0);
    shown.rect.right = 1024;
    shown.transform = 2;
    let now = as_shown(&heads, &[shown]);
    assert!(!now[0].enabled && !now[0].primary && now[0].mode.is_none());
    let wanted = Head {
        enabled: true,
        primary: true,
        mode: Some(mode(89_998)),
        position: (0, 0),
        scale: 1.25,
        transform: 2,
        ..heads[1].clone()
    };
    assert_eq!(now[1], wanted);
}
#[test]
fn a_change_is_done_once_the_outputs_have_it() {
    let scale = |x, scale| Change {
        position: Some((x, 0)),
        scale: Some(scale),
        primary: Some(true),
        ..Change::of("HEADLESS-2")
    };
    let off = Change {
        enabled: Some(false),
        ..Change::of("HEADLESS-2")
    };
    let rate = |refresh_mhz| Change {
        mode: Some(Mode {
            width: 1280,
            height: 800,
            refresh_mhz,
        }),
        ..Change::of("HEADLESS-2")
    };
    let ms = Duration::from_millis;
    let (before, after) = (output("HEADLESS-2", 0), output("HEADLESS-2", 100));
    for (change, then, least) in [
        // There already, and on its way.
        (scale(0, 1.), None, ms(0)),
        (scale(100, 1.), Some(vec![after.clone()]), ms(20)),
        (off.clone(), Some(vec![]), ms(20)),
        // A rounded scale, and the same again.
        (scale(100, 1.3), Some(vec![after.clone()]), QUIET),
        (scale(0, 1.3), None, SAME),
        // A rate less than 1 Hz away.
        (rate(89_910), None, SAME),
    ] {
        let outputs = Arc::new(crate::Shared::default());
        outputs.publish(vec![before.clone()]);
        let start = Instant::now();
        if let Some(then) = then {
            let outputs = outputs.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                outputs.publish(then);
            });
        }
        arrive(
            &outputs,
            std::slice::from_ref(&change),
            vec![before.clone()],
        )
        .unwrap();
        let took = start.elapsed();
        assert!((least..SETTLE).contains(&took), "{change:?}: {took:?}");
    }
    // Another place or rate, or a display that stays on, is no answer.
    for change in [scale(100, 1.3), off, rate(89_000)] {
        let outputs = crate::Shared::default();
        outputs.publish(vec![before.clone()]);
        assert!(arrive(&outputs, &[change], vec![before.clone()]).is_err());
    }
}
