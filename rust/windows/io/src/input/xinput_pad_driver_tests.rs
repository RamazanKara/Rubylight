//! The XInput pad with the real driver, read as a game reads it. These tests need Rubylight's
//! gamepad driver on this PC, administrator rights and no other controller, so they run on a PC
//! that is thrown away afterwards (the driver's README has the commands). No automatic check runs
//! them, so somebody has to before a release. They don't show that a pad works without focus:
//! that takes a game with another window in front, by hand.

use super::*;
use crate::{
    input::{XUSB, device_interfaces, pad_owner},
    process::current_session,
};
use anyhow::ensure;
use butterpollo_input_policy::xinput_players::XINPUT_FULL;
use butterpollo_session::workstation::game::controllers::Owner;

/// How long XInput may take to notice that a pad came or went.
const NOTICE: Duration = Duration::from_secs(10);

/// XINPUT_STATE after its packet number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
struct Gamepad {
    buttons: u16,
    triggers: [u8; 2],
    sticks: [i16; 4],
}
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
struct State {
    packet: u32,
    gamepad: Gamepad,
}

/// One of the XInput libraries games load.
struct XInput(libloading::Library);
impl XInput {
    /// `None` when this Windows doesn't have it.
    fn load(name: &str) -> Option<Self> {
        let system = std::env::var("SystemRoot").expect("SystemRoot");
        // SAFETY: an XInput library from System32, whose loading asks nothing of its caller.
        unsafe { libloading::Library::new(format!("{system}\\System32\\{name}")) }
            .ok()
            .map(Self)
    }
    fn read(&self, player: u32) -> Option<Gamepad> {
        type Get = unsafe extern "system" fn(u32, *mut State) -> u32;
        let mut state = State::default();
        // SAFETY: the signature is XInputGetState's, and `State` has XINPUT_STATE's layout.
        let result = unsafe {
            let get: libloading::Symbol<Get> = self.0.get(b"XInputGetState\0").unwrap();
            get(player, &mut state)
        };
        (result == ERROR_SUCCESS.0).then_some(state.gamepad)
    }
    fn vibrate(&self, player: u32, motors: [u16; 2]) -> bool {
        type Set = unsafe extern "system" fn(u32, *const [u16; 2]) -> u32;
        // SAFETY: the signature is XInputSetState's, and two u16 are its XINPUT_VIBRATION.
        let result = unsafe {
            let set: libloading::Symbol<Set> = self.0.get(b"XInputSetState\0").unwrap();
            set(player, &motors)
        };
        result == ERROR_SUCCESS.0
    }
    /// Kind and level, from the one library that has them.
    fn battery(&self, player: u32) -> [u8; 2] {
        type Get = unsafe extern "system" fn(u32, u8, *mut [u8; 2]) -> u32;
        let mut battery = [0; 2];
        // SAFETY: the signature is XInputGetBatteryInformation's; two u8 are its answer.
        let result = unsafe {
            let get: libloading::Symbol<Get> =
                self.0.get(b"XInputGetBatteryInformation\0").unwrap();
            get(player, 0, &mut battery)
        };
        assert_eq!(result, ERROR_SUCCESS.0, "battery of player {player}");
        battery
    }
    fn players(&self) -> Vec<u32> {
        (0..4).filter(|&id| self.read(id).is_some()).collect()
    }
    /// Waits until exactly `count` players are there.
    fn settle(&self, count: usize) -> Result<Vec<u32>> {
        wait_until(Instant::now() + NOTICE, || {
            Some(self.players()).filter(|players| players.len() == count)
        })
        .with_context(|| format!("wanted {count} players, XInput has {:?}", self.players()))
    }
}

/// Waits until the slot's pad has started, as the gamepad thread's polls do.
fn started(pads: &mut Client, slot: u32) -> Result<()> {
    wait_until(Instant::now() + 2 * START_TIMEOUT, || {
        match pads.place(slot) {
            Ok(Place::Ready(_)) => Some(Ok(())),
            Ok(Place::Starting(_)) => None,
            Err(error) => Some(Err(error)),
        }
    })
    .with_context(|| format!("slot {slot} still starts"))?
}

#[test]
#[ignore = "plugs four pads on the installed gamepad driver; for a throw-away PC without controllers"]
fn four_pads_reach_games_through_every_xinput_library() -> Result<()> {
    let main = XInput::load("xinput1_4.dll").context("this Windows has no xinput1_4.dll")?;
    ensure!(main.players().is_empty(), "another controller is connected");
    let mut pads = Client::open(None);
    // The player XInput gave each slot.
    let mut players = Vec::new();
    for slot in 0..4 {
        let asked = Instant::now();
        pads.plug(slot)?;
        started(&mut pads, slot)?;
        let plugged = asked.elapsed();
        let now = main.settle(slot as usize + 1)?;
        println!("pad {slot}: plugged in {plugged:?}, players {now:?}");
        let new: Vec<u32> = now.into_iter().filter(|id| !players.contains(id)).collect();
        players.extend(new);
        ensure!(players.len() == slot as usize + 1, "a player changed place");
    }
    let full = pads.plug(4).expect_err("XInput has four players");
    ensure!(full.to_string() == XINPUT_FULL, "{full:#}");

    for name in ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"] {
        let Some(library) = XInput::load(name) else {
            println!("{name}: not on this Windows");
            continue;
        };
        library.settle(4)?;
        for slot in 0..4u32 {
            let player = players[slot as usize];
            let mut sent: Vec<Gamepad> = (0..16)
                .map(|bit| 1u16 << bit)
                // XInputGetState hides Guide, and one bit belongs to no button.
                .filter(|&bit| bit & BUTTONS & !GUIDE != 0)
                .map(|buttons| Gamepad {
                    buttons,
                    ..Gamepad::default()
                })
                .collect();
            ensure!(sent.len() == 14, "an Xbox 360 pad has 14 buttons for games");
            for end in [i16::MIN, i16::MAX] {
                sent.extend((0..4).map(|axis| {
                    let mut pad = Gamepad::default();
                    pad.sticks[axis] = end;
                    pad
                }));
            }
            sent.push(Gamepad {
                triggers: [255, 0],
                ..Gamepad::default()
            });
            sent.push(Gamepad {
                triggers: [0, 255],
                ..Gamepad::default()
            });
            sent.push(Gamepad::default());
            for pad in sent {
                pads.submit(
                    slot,
                    pad.buttons.into(),
                    pad.triggers[0],
                    pad.triggers[1],
                    &pad.sticks,
                )?;
                wait_until(Instant::now() + Duration::from_secs(1), || {
                    (library.read(player) == Some(pad)).then_some(())
                })
                .with_context(|| {
                    let got = library.read(player);
                    format!("{name}, slot {slot}: sent {pad:?}, read {got:?}")
                })?;
                let others = players.iter().filter(|&&other| other != player);
                for &other in others {
                    let read = library.read(other);
                    ensure!(read == Some(Gamepad::default()), "player {other}: {read:?}");
                }
            }
            for motors in [[u16::MAX, 0], [0, u16::MAX], [0, 0]] {
                ensure!(library.vibrate(player, motors), "{name} refused a rumble");
                let report = wait_until(Instant::now() + Duration::from_secs(1), || {
                    pads.feedback(slot).transpose()
                })
                .with_context(|| format!("{name}, slot {slot}: no rumble {motors:?}"))??;
                let wanted: Vec<u8> = motors.iter().flat_map(|m| m.to_le_bytes()).collect();
                ensure!(report.0 == 4 && report.1[..4] == wanted, "{report:?}");
                for other in (0..4).filter(|&other| other != slot) {
                    ensure!(pads.feedback(other)?.is_none(), "slot {other} rumbled too");
                }
            }
        }
        println!("{name}: buttons, sticks, triggers and rumble of four pads arrive");
    }

    pads.battery(0, 2, 20)?;
    ensure!(
        main.battery(players[0]) == [Battery::NIMH, 1],
        "low battery"
    );
    ensure!(
        main.battery(players[1])[0] == Battery::WIRED,
        "on the cable"
    );

    // What the driver adds to one input: sent, then read back.
    let mut took: Vec<Duration> = (0..2000)
        .map(|turn: u32| {
            let asked = Instant::now();
            let want = (turn % 2 + 1) as u8;
            pads.submit(0, 0, want, 0, &[0; 4])?;
            while main.read(players[0]).map(|pad| pad.triggers[0]) != Some(want) {
                ensure!(asked.elapsed() < Duration::from_secs(1), "an input is lost");
            }
            Ok(asked.elapsed())
        })
        .collect::<Result<_>>()?;
    took.sort();
    println!(
        "sent and read back: median {:?}, 99 of 100 {:?}",
        took[1000], took[1980]
    );

    // The second leaves: the others stay who they were, and its place is free again.
    pads.unplug(1);
    let left = main.settle(3)?;
    ensure!(!left.contains(&players[1]), "the wrong pad left: {left:?}");
    pads.plug(1)?;
    started(&mut pads, 1)?;
    main.settle(4)?;
    pads.submit(1, 0x1000, 0, 0, &[0; 4])?;
    wait_until(Instant::now() + NOTICE, || {
        (main.read(players[1])?.buttons == 0x1000).then_some(())
    })
    .context("the pad that came back is another player")?;

    drop(pads);
    main.settle(0)?;
    Ok(())
}

/// A background game's pad belongs to one Windows session. Its programs read it; programs of any
/// other session find the device but neither its input nor whose it is, even an administrator's.
#[test]
#[ignore = "plugs a pad on the installed gamepad driver; for a throw-away PC without controllers"]
fn a_private_pad_is_read_in_its_own_session_only() -> Result<()> {
    let libraries: Vec<_> = ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"]
        .into_iter()
        .filter_map(|name| Some((name, XInput::load(name)?)))
        .collect();
    ensure!(!libraries.is_empty(), "this Windows has no XInput");
    let nobody = |when: &str| {
        for (name, library) in &libraries {
            let players = library.players();
            ensure!(players.is_empty(), "{name} has players {players:?} {when}");
        }
        Ok(())
    };
    let owners = || -> Vec<Option<Owner>> {
        let paths = device_interfaces(&XUSB, None).unwrap_or_default();
        paths.iter().map(|path| pad_owner(path)).collect()
    };
    nobody("before the test")?;
    let here = current_session()?;
    let held = [0x1000, 0, 0]; // A, and no trigger.

    let mut pads = Client::open(Some(here));
    pads.plug(0)?;
    started(&mut pads, 0)?;
    pads.submit(0, held[0], held[1], held[2], &[0; 4])?;
    for (name, library) in &libraries {
        let player = library.settle(1).with_context(|| name.to_string())?[0];
        wait_until(Instant::now() + NOTICE, || {
            (library.read(player)?.buttons == 0x1000).then_some(())
        })
        .with_context(|| format!("{name} does not read the pad of its own session"))?;
    }
    ensure!(owners() == [Some(Owner::Session(here))], "{:?}", owners());
    drop(pads);
    libraries[0].1.settle(0)?;

    let mut pads = Client::open(Some(here + 1));
    pads.plug(0)?;
    started(&mut pads, 0)?;
    // As long as XInput may take to notice a pad, so that nobody seeing it means something.
    let until = Instant::now() + NOTICE;
    while Instant::now() < until {
        // The host's own side works all the while.
        pads.submit(0, held[0], held[1], held[2], &[0; 4])?;
        nobody("while another session's pad is plugged in")?;
        std::thread::sleep(Duration::from_millis(100));
    }
    ensure!(owners() == [Some(Owner::Hidden)], "{:?}", owners());
    println!("the pad of session {here} is read here, that of another session is not");
    Ok(())
}

/// Holds one pad for `RUBYLIGHT_HOLD_PAD_SECONDS` while something else happens to its driver,
/// such as an update, and brings it back as the host does.
#[test]
#[ignore = "holds a pad on the installed gamepad driver; for a throw-away PC without controllers"]
fn a_held_pad_comes_back_after_its_driver_was_replaced() -> Result<()> {
    let seconds = std::env::var("RUBYLIGHT_HOLD_PAD_SECONDS")
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .unwrap_or(60);
    let xinput = XInput::load("xinput1_4.dll").context("this Windows has no xinput1_4.dll")?;
    ensure!(
        xinput.players().is_empty(),
        "another controller is connected"
    );
    let mut pads = Client::open(None);
    pads.plug(0)?;
    started(&mut pads, 0)?;
    xinput.settle(1)?;
    println!("holding a pad for {seconds} s");
    let until = Instant::now() + Duration::from_secs(seconds);
    let mut lost: Option<Instant> = None;
    let mut losses = 0;
    let mut turn = 0u8;
    while Instant::now() < until {
        turn = turn.wrapping_add(1);
        if let Err(error) = pads.submit(0, 0, turn, 0, &[0; 4]) {
            if lost.is_none() {
                println!("the pad is gone: {error:#}");
                lost = Some(Instant::now());
                losses += 1;
            }
            // Refused for a while after a failed start.
            let _ = pads.plug(0);
        } else if let Some(since) = lost
            && matches!(pads.place(0), Ok(Place::Ready(_)))
        {
            println!("the pad is back after {:?}", since.elapsed());
            lost = None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    ensure!(
        losses > 0,
        "the pad was never gone: nothing replaced its driver, so this shows nothing"
    );
    ensure!(lost.is_none(), "the pad did not come back");
    pads.submit(0, 0x1000, 0, 0, &[0; 4])?;
    wait_until(Instant::now() + NOTICE, || {
        let player = *xinput.players().first()?;
        (xinput.read(player)?.buttons == 0x1000).then_some(())
    })
    .context("games no longer see the pad")
}
