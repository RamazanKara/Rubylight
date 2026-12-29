//! The pads are the driver's own model (`rubylight-vgamepad-proto`), so every request here gets
//! the answer the driver gives.

use super::*;
use rubylight_vgamepad_proto::xinput::{
    host::{Feedback, IOCTL_FEEDBACK, IOCTL_PLUG, IOCTL_SUBMIT, Submit},
    pad::{Answer, MAX_REPLY, Opener, Request, Side, XinputPad},
};
use std::{cell::RefCell, rc::Rc};

const HOST: usize = 1;
const GAME: u32 = 7;

struct Device {
    path: String,
    /// `None` for a controller that is not Rubylight's.
    pad: Option<XinputPad>,
}

#[derive(Default)]
struct Pc {
    devices: Vec<Device>,
    handles: usize,
    lists: u32,
    /// Paths that were opened, each time.
    opened: Vec<String>,
}

#[derive(Clone)]
struct World {
    session: u32,
    pc: Rc<RefCell<Pc>>,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn request(pad: &mut XinputPad, handle: usize, code: u32, input: &[u8], room: usize) -> Vec<u8> {
    let mut reply = [0; MAX_REPLY];
    let request = Request {
        handle,
        process: if handle == HOST { 1 } else { GAME },
        code,
        input,
        output_len: room,
    };
    match pad.request(request, &mut reply) {
        Answer::Done(len) => reply[..len].to_vec(),
        Answer::Plugged | Answer::Changed => Vec::new(),
        other => panic!("{other:?}"),
    }
}

impl World {
    fn new(session: u32) -> Self {
        Self {
            session,
            pc: Rc::default(),
        }
    }

    /// The host plugs a pad in: `light` is its player light, `session` who may read it.
    fn plug(&self, name: &str, light: u8, session: Option<u32>) -> String {
        let mut pad = XinputPad::new();
        pad.open(Opener {
            handle: HOST,
            process: 1,
            side: Side::Host,
            privileged: true,
            session: Some(1),
        })
        .unwrap();
        let identity = PadIdentity {
            player: light,
            session,
        };
        request(&mut pad, HOST, IOCTL_PLUG, &identity.to_bytes(), 0);
        let path =
            format!(r"\\?\SWD#RubylightXInput#{name}#{{ec87f1e3-c13b-4100-b5f7-8b84d54260cb}}");
        self.pc.borrow_mut().devices.push(Device {
            path: path.clone(),
            pad: Some(pad),
        });
        path
    }

    fn controller(&self, path: &str) {
        self.pc.borrow_mut().devices.push(Device {
            path: path.to_owned(),
            pad: None,
        });
    }

    fn host<T>(&self, path: &str, ask: impl FnOnce(&mut XinputPad) -> T) -> T {
        let mut pc = self.pc.borrow_mut();
        let device = pc.devices.iter_mut().find(|device| device.path == path);
        ask(device.unwrap().pad.as_mut().unwrap())
    }

    fn submit(&self, path: &str, state: PadState) {
        let submit = Submit {
            state,
            battery: Battery::default(),
        };
        self.host(path, |pad| {
            request(pad, HOST, IOCTL_SUBMIT, &submit.to_bytes(), 0)
        });
    }

    fn motors(&self, path: &str) -> [u8; 2] {
        let reply = self.host(path, |pad| {
            request(pad, HOST, IOCTL_FEEDBACK, &[], Feedback::LEN)
        });
        let feedback = Feedback::from_bytes(&reply).unwrap();
        [feedback.large_motor, feedback.small_motor]
    }

    /// The host takes the pad away.
    fn unplug(&self, path: &str) {
        (self.pc.borrow_mut().devices).retain(|device| device.path != path);
    }
}

struct Open {
    world: World,
    path: String,
    handle: usize,
}

impl Pad for Open {
    fn ask(&self, code: u32, input: &[u8], reply: &mut [u8]) -> Option<usize> {
        let mut pc = self.world.pc.borrow_mut();
        let device = pc.devices.iter_mut().find(|d| d.path == self.path)?;
        let mut answer = [0; MAX_REPLY];
        let request = Request {
            handle: self.handle,
            process: GAME,
            code,
            input,
            output_len: reply.len(),
        };
        match device.pad.as_mut()?.request(request, &mut answer) {
            Answer::Done(len) => {
                reply[..len].copy_from_slice(&answer[..len]);
                Some(len)
            }
            _ => None,
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let mut pc = self.world.pc.borrow_mut();
        if let Some(device) = pc.devices.iter_mut().find(|d| d.path == self.path) {
            device.pad.as_mut().unwrap().close(self.handle);
        }
    }
}

impl Bus for World {
    type Pad = Open;

    fn session(&self) -> Option<u32> {
        Some(self.session)
    }

    fn paths(&self) -> Option<Vec<Vec<u16>>> {
        let mut pc = self.pc.borrow_mut();
        pc.lists += 1;
        Some(pc.devices.iter().map(|device| wide(&device.path)).collect())
    }

    fn open(&self, path: &[u16]) -> Option<Open> {
        let path = String::from_utf16(path).unwrap();
        let mut pc = self.pc.borrow_mut();
        pc.opened.push(path.clone());
        pc.handles += 1;
        let handle = HOST + pc.handles;
        let device = pc.devices.iter_mut().find(|d| d.path == path)?;
        let pad = device.pad.as_mut().expect("a controller that is not ours");
        pad.open(Opener {
            handle,
            process: GAME,
            side: Side::Reader,
            privileged: false,
            session: Some(self.session),
        })
        .ok()?;
        Some(Open {
            world: self.clone(),
            path,
            handle,
        })
    }
}

fn pressed(buttons: u16) -> PadState {
    PadState {
        buttons,
        left_trigger: 9,
        right_trigger: 200,
        left_x: -32768,
        left_y: 32767,
        right_x: 1,
        right_y: -2,
    }
}

#[test]
fn the_sessions_own_pad_is_player_one_whatever_else_is_at_the_pc() {
    let world = World::new(3);
    let controller = r"\\?\HID#VID_045E&PID_028E&IG_00#7&1#{ec87f1e3-c13b-4100-b5f7-8b84d54260cb}";
    world.controller(controller);
    let stream = world.plug("stream", 0, None);
    let other = world.plug("other-game", 0, Some(2));
    // Its light says player 3: the number still starts at one here.
    let own = world.plug("own", 2, Some(3));
    for (path, buttons) in [(&stream, 0x1000), (&other, 0x2000), (&own, 0x4000)] {
        world.submit(path, pressed(buttons));
    }

    let mut pads = Pads::new(world.clone());
    let now = Instant::now();
    let (packet, state) = pads.state(0, now).unwrap();
    assert_eq!(state, pressed(0x4000));
    assert_ne!(packet, 0);
    for player in 1..SLOTS {
        assert_eq!(pads.state(player, now), Err(DEVICE_NOT_CONNECTED));
    }
    assert_eq!(pads.state(SLOTS, now), Err(BAD_ARGUMENTS));
    assert_eq!(pads.connected(u32::MAX, now), Err(BAD_ARGUMENTS));

    // The controller was never opened, and the driver refused the other game's pad.
    let opened = || world.pc.borrow().opened.clone();
    assert_eq!(opened(), [stream.clone(), other.clone(), own]);
    assert_eq!(world.pc.borrow().lists, 1);

    // A game asks for its empty players all the time. A pad that is not the session's was
    // asked whose it is once, and is left alone while it stays.
    for look in 1..5 {
        let later = now + LOOK_EVERY * look;
        assert_eq!(pads.state(1, later), Err(DEVICE_NOT_CONNECTED));
    }
    assert_eq!(world.pc.borrow().lists, 5);
    assert_eq!(opened().len(), 3);

    // Its name can come back as another pad between two looks, so it is asked again in time.
    assert_eq!(pads.state(1, now + FORGET_EVERY), Err(DEVICE_NOT_CONNECTED));
    assert_eq!(opened()[3..], [stream, other.clone()]);

    // One that was seen to leave is new when its name returns, here as a pad of this session.
    world.unplug(&other);
    let later = now + FORGET_EVERY + LOOK_EVERY;
    assert_eq!(pads.state(1, later), Err(DEVICE_NOT_CONNECTED));
    let second = world.plug("other-game", 1, Some(3));
    world.submit(&second, pressed(0x0100));
    assert_eq!(
        pads.state(1, later + LOOK_EVERY).unwrap().1,
        pressed(0x0100)
    );
    assert_eq!(opened()[5..], [second]);
}

#[test]
fn every_request_is_one_the_driver_answers() {
    let world = World::new(3);
    let own = world.plug("own", 0, Some(3));
    let mut pads = Pads::new(world.clone());
    let now = Instant::now();

    let (first, at_rest) = pads.state(0, now).unwrap();
    assert_eq!(at_rest, PadState::default());
    world.submit(&own, pressed(wire::GUIDE | 0x0001));
    let (second, state) = pads.state(0, now).unwrap();
    assert_eq!(state, pressed(wire::GUIDE | 0x0001));
    assert_ne!(first, second);
    assert_eq!(pads.state(0, now).unwrap().0, second);

    pads.rumble(0, 0xFFFF, 0x80FF, now).unwrap();
    assert_eq!(world.motors(&own), [255, 128]);

    let capabilities = pads.capabilities(0, now).unwrap();
    assert_eq!(
        capabilities,
        Capabilities {
            kind: 1,
            subtype: 1,
            flags: 0x000C,
            pad: PadState {
                buttons: 0xF7FF,
                left_trigger: 255,
                right_trigger: 255,
                left_x: -64,
                left_y: -64,
                right_x: -64,
                right_y: -64,
            },
            motors: [255, 255],
            vendor: 0x045E,
            product: 0x028E,
            revision: 0x0110,
        }
    );

    assert_eq!(pads.battery(0, false, now), Ok(Battery::default()));
    let headset = pads.battery(0, true, now).unwrap();
    assert_eq!(headset.kind, Battery::DISCONNECTED);
    assert_eq!(pads.rumble(1, 1, 1, now), Err(DEVICE_NOT_CONNECTED));
}

#[test]
fn a_pad_keeps_its_number_and_a_new_one_takes_the_lowest_that_is_free() {
    let world = World::new(3);
    let first = world.plug("a", 0, Some(3));
    let second = world.plug("b", 1, Some(3));
    world.submit(&second, pressed(2));
    let mut pads = Pads::new(world.clone());
    let start = Instant::now();
    assert_eq!(pads.state(0, start).unwrap().1, PadState::default());
    assert_eq!(pads.state(1, start).unwrap().1, pressed(2));

    world.unplug(&first);
    assert_eq!(pads.state(0, start), Err(DEVICE_NOT_CONNECTED));
    assert_eq!(pads.state(1, start).unwrap().1, pressed(2));

    // A game asks every frame: the devices are listed once a second at most.
    let third = world.plug("c", 3, Some(3));
    world.submit(&third, pressed(4));
    let lists = world.pc.borrow().lists;
    let soon = start + LOOK_EVERY - Duration::from_millis(1);
    for _ in 0..100 {
        assert_eq!(pads.state(0, soon), Err(DEVICE_NOT_CONNECTED));
    }
    assert_eq!(world.pc.borrow().lists, lists);
    assert_eq!(pads.state(0, start + LOOK_EVERY).unwrap().1, pressed(4));
    assert_eq!(pads.state(1, start + LOOK_EVERY).unwrap().1, pressed(2));
    assert_eq!(pads.state(2, start + LOOK_EVERY), Err(DEVICE_NOT_CONNECTED));

    // With every pad there, nothing is listed at all.
    let lists = world.pc.borrow().lists;
    for player in [0, 1, 0, 1] {
        pads.state(player, start + LOOK_EVERY * 9).unwrap();
    }
    assert_eq!(world.pc.borrow().lists, lists);
}

#[test]
fn a_game_in_the_background_reads_a_pad_at_rest_and_its_motors_stand_still() {
    let world = World::new(3);
    let own = world.plug("own", 0, Some(3));
    world.submit(&own, pressed(0x8000));
    let mut pads = Pads::new(world.clone());
    let now = Instant::now();
    pads.rumble(0, 0x4000, 0x2000, now).unwrap();
    assert_eq!(world.motors(&own), [0x40, 0x20]);

    pads.enable(false);
    assert_eq!(world.motors(&own), [0, 0]);
    let (packet, state) = pads.state(0, now).unwrap();
    assert_eq!(state, PadState::default());
    pads.rumble(0, 0xFF00, 0, now).unwrap();
    assert_eq!(world.motors(&own), [0, 0]);

    pads.enable(true);
    assert_eq!(world.motors(&own), [0xFF, 0]);
    assert_eq!(pads.state(0, now).unwrap(), (packet, pressed(0x8000)));
}

#[test]
fn only_the_drivers_own_devices_count_as_rubylights() {
    for (path, ours) in [
        (r"\\?\swd#rubylightxinput#0#{ec87f1e3}", true),
        (r"\\?\SWD#RUBYLIGHTXINPUT#3", true),
        (r"\\?\swd#rubylightxinput", false),
        (r"\\?\swd#rubylightxinputs#0", false),
        (r"\\?\hid#vid_045e&pid_028e&ig_00#1", false),
        (r"\\?\swd#rubylightxinpuŧ#0", false),
        ("", false),
    ] {
        assert_eq!(is_rubylight_pad(&wide(path)), ours, "{path}");
    }
}
