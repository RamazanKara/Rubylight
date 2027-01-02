//! Managed Linux seat client for `/run/rubylight/pads.sock` (gamepad-only `/dev/uinput` broker).
//!
//! Selected once at host startup by `butterpollo --seat-contract` (`enable_seat_contract()`).
//! On ordinary single-player PCs `enabled()` is `false` and this module does zero I/O.

use anyhow::{Context, Result, bail};
use rubylight_vgamepad_proto::protocol::{InputStateRequest, button_mask as button};
use std::{
    collections::BTreeSet,
    io::{self, Write},
    os::unix::{fs::FileTypeExt, net::UnixStream},
    path::Path,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub const PADS_SOCK_PATH: &str = "/run/rubylight/pads.sock";
pub const MAX_SEAT_PADS: u8 = 4;
const MAX_RECONNECT_ATTEMPTS: usize = 3;
const RETRY_BACKOFFS: [Duration; MAX_RECONNECT_ATTEMPTS] = [
    Duration::from_millis(50),
    Duration::from_millis(150),
    Duration::from_millis(300),
];
const OUTAGE_COOLDOWN: Duration = Duration::from_secs(5);

static SEAT_CONTRACT: AtomicBool = AtomicBool::new(false);

/// Enables managed Linux seat input mode once at host startup (`--seat-contract`).
pub fn enable_seat_contract() {
    SEAT_CONTRACT.store(true, Ordering::Release);
}

/// Whether this host runs inside a managed Linux seat (single atomic load; zero I/O).
pub(super) fn enabled() -> bool {
    SEAT_CONTRACT.load(Ordering::Acquire)
}

/// Whether `/run/rubylight/pads.sock` is present as a Unix socket.
pub(super) fn available() -> bool {
    std::fs::symlink_metadata(PADS_SOCK_PATH).is_ok_and(|meta| meta.file_type().is_socket())
}

/// Validates a requested controller profile inside a managed seat (Xbox/Auto only; F/seat-contract).
pub(super) fn check_seat_profile(profile: u16, sock_available: bool) -> Result<()> {
    use butterpollo_input_policy::input_policy::{
        USBIP_DUALSENSE, USBIP_SWITCH2, VHF_AUTO, VHF_XBOX_ONE, VHF_XBOX_SERIES, VIGEM_X360,
        XINPUT_X360,
    };
    match profile {
        USBIP_DUALSENSE | USBIP_SWITCH2 => {
            bail!("USB controllers are not available inside a managed seat; choose Auto or Xbox")
        }
        0 | VHF_AUTO | VHF_XBOX_ONE | VHF_XBOX_SERIES | VIGEM_X360 | XINPUT_X360 => {
            anyhow::ensure!(
                sock_available,
                "seat controllers need the seat service (/run/rubylight/pads.sock) to be running"
            );
            Ok(())
        }
        _ => bail!(
            "managed seats support Xbox controllers only; switch the controller type to Auto or Xbox"
        ),
    }
}

type Connector = Box<dyn FnMut() -> io::Result<UnixStream> + Send>;

struct BrokerClient {
    connect: Connector,
    backoffs: [Duration; MAX_RECONNECT_ATTEMPTS],
    stream: Option<UnixStream>,
    active_slots: BTreeSet<u8>,
    /// Set after `MAX_RECONNECT_ATTEMPTS` consecutive failures to prevent endless retry storms.
    outage_until: Option<Instant>,
}

impl BrokerClient {
    fn new(connect: Connector, backoffs: [Duration; MAX_RECONNECT_ATTEMPTS]) -> Self {
        Self {
            connect,
            backoffs,
            stream: None,
            active_slots: BTreeSet::new(),
            outage_until: None,
        }
    }

    fn default_broker() -> Self {
        Self::new(
            Box::new(|| UnixStream::connect(Path::new(PADS_SOCK_PATH))),
            RETRY_BACKOFFS,
        )
    }

    fn ensure_connected(&mut self) -> io::Result<()> {
        if self.stream.is_some() {
            return Ok(());
        }
        if let Some(until) = self.outage_until
            && Instant::now() < until
        {
            return Err(io::Error::from_raw_os_error(libc::ENODEV));
        }
        let mut last_err = None;
        for (attempt, delay) in self.backoffs.iter().enumerate() {
            if attempt > 0 && !delay.is_zero() {
                std::thread::sleep(*delay);
            }
            match (self.connect)() {
                Ok(mut stream) => {
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                    // Replay active slots so a restarted rubylight-seats service restores pads.
                    let mut replay_ok = true;
                    for &slot in &self.active_slots {
                        if writeln!(stream, "CREATE {slot}").is_err() {
                            replay_ok = false;
                            break;
                        }
                    }
                    if replay_ok {
                        self.stream = Some(stream);
                        self.outage_until = None;
                        if attempt > 0 {
                            tracing::info!(
                                restored = self.active_slots.len(),
                                "reconnected to seat controller service"
                            );
                        }
                        return Ok(());
                    }
                }
                Err(err) => last_err = Some(err),
            }
        }
        self.outage_until = Some(Instant::now() + OUTAGE_COOLDOWN);
        tracing::error!(
            error = ?last_err,
            attempts = MAX_RECONNECT_ATTEMPTS,
            "seat controller service unavailable; pausing controller input instead of retrying endlessly"
        );
        Err(io::Error::from_raw_os_error(libc::ENODEV))
    }

    fn send_line(&mut self, line: &str) -> io::Result<()> {
        self.ensure_connected()?;
        if let Some(stream) = self.stream.as_mut()
            && stream.write_all(line.as_bytes()).is_ok()
        {
            return Ok(());
        }
        // Service disconnected mid-play (e.g. rubylight-seats.service restart): try bounded recovery once.
        tracing::warn!("seat controller service disconnected mid-stream; attempting reconnect");
        self.stream = None;
        self.ensure_connected()?;
        if let Some(stream) = self.stream.as_mut()
            && stream.write_all(line.as_bytes()).is_ok()
        {
            return Ok(());
        }
        self.stream = None;
        self.outage_until = Some(Instant::now() + OUTAGE_COOLDOWN);
        Err(io::Error::from_raw_os_error(libc::ENODEV))
    }

    fn create_slot(&mut self, slot: u32) -> Result<u8> {
        let Ok(slot_u8) = u8::try_from(slot) else {
            bail!("seat controller limit ({MAX_SEAT_PADS}) reached");
        };
        if slot_u8 >= MAX_SEAT_PADS {
            bail!("seat controller limit ({MAX_SEAT_PADS}) reached");
        }
        // Explicit new controller attach resets any prior cooldown so the user can retry cleanly.
        self.outage_until = None;
        let line = format!("CREATE {slot_u8}\n");
        self.send_line(&line).context(
            "could not create virtual controller via seat service (/run/rubylight/pads.sock)",
        )?;
        self.active_slots.insert(slot_u8);
        Ok(slot_u8)
    }

    fn submit_report(&mut self, slot: u8, state: &InputStateRequest) -> io::Result<()> {
        let line = encode_report(slot, state);
        self.send_line(&line)
    }

    fn destroy_slot(&mut self, slot: u8) {
        self.active_slots.remove(&slot);
        if let Some(stream) = self.stream.as_mut() {
            let _ = writeln!(stream, "DESTROY {slot}");
        }
    }
}

fn shared_broker() -> &'static Mutex<BrokerClient> {
    static BROKER: OnceLock<Mutex<BrokerClient>> = OnceLock::new();
    BROKER.get_or_init(|| Mutex::new(BrokerClient::default_broker()))
}

/// One virtual Xbox controller leased from `rubylight-seats` over `/run/rubylight/pads.sock`.
pub(super) struct SeatPad {
    slot: u8,
    last: Mutex<InputStateRequest>,
}

impl SeatPad {
    pub(super) fn create(slot: u32) -> Result<Self> {
        let slot = super::vgamepad::lock_broker(shared_broker()).create_slot(slot)?;
        Ok(Self {
            slot,
            last: Mutex::default(),
        })
    }

    pub(super) fn submit(&self, state: &InputStateRequest) -> io::Result<()> {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if *last == *state {
            return Ok(());
        }
        super::vgamepad::lock_broker(shared_broker()).submit_report(self.slot, state)?;
        *last = *state;
        Ok(())
    }
}

impl Drop for SeatPad {
    fn drop(&mut self) {
        super::vgamepad::lock_broker(shared_broker()).destroy_slot(self.slot);
    }
}

/// Encodes `InputStateRequest` into the exact `pads.sock` protocol matching
/// `rust/linux-seats/src/pads.rs` (`GAMEPAD_KEYS` bits 0..=10 and `GAMEPAD_AXES` 0..=7).
pub(super) fn encode_report(slot: u8, state: &InputStateRequest) -> String {
    const MAP: [(u32, u32); 11] = [
        (button::SOUTH, 1 << 0),
        (button::EAST, 1 << 1),
        (button::WEST, 1 << 2),
        (button::NORTH, 1 << 3),
        (button::LEFT_SHOULDER, 1 << 4),
        (button::RIGHT_SHOULDER, 1 << 5),
        (button::BACK, 1 << 6),
        (button::START, 1 << 7),
        (button::HOME, 1 << 8),
        (button::LEFT_STICK, 1 << 9),
        (button::RIGHT_STICK, 1 << 10),
    ];
    let buttons = MAP
        .into_iter()
        .filter(|(src, _)| state.buttons & src != 0)
        .fold(0u32, |acc, (_, dst)| acc | dst);
    let hat = |low: u32, high: u32| {
        i32::from(state.buttons & high != 0) - i32::from(state.buttons & low != 0)
    };
    let a0 = i32::from(state.left_x);
    let a1 = !i32::from(state.left_y);
    let a2 = i32::from(state.left_trigger);
    let a3 = i32::from(state.right_x);
    let a4 = !i32::from(state.right_y);
    let a5 = i32::from(state.right_trigger);
    let a6 = hat(button::DPAD_LEFT, button::DPAD_RIGHT);
    let a7 = hat(button::DPAD_UP, button::DPAD_DOWN);
    format!("REPORT {slot} {buttons} {a0} {a1} {a2} {a3} {a4} {a5} {a6} {a7}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::sync::{Arc, atomic::AtomicUsize};

    const ZERO_BACKOFF: [Duration; MAX_RECONNECT_ATTEMPTS] =
        [Duration::ZERO; MAX_RECONNECT_ATTEMPTS];

    #[test]
    fn creates_reports_and_destroys_over_socket_pair() {
        let (client_end, server_end) = UnixStream::pair().unwrap();
        let mut opt = Some(client_end);
        let mut broker = BrokerClient::new(
            Box::new(move || opt.take().ok_or_else(|| io::Error::other("used"))),
            ZERO_BACKOFF,
        );
        let slot = broker.create_slot(0).unwrap();
        assert_eq!(slot, 0);
        let state = InputStateRequest {
            buttons: button::SOUTH | button::DPAD_UP,
            left_x: 1234,
            left_y: i16::MAX,
            right_trigger: 255,
            ..Default::default()
        };
        broker.submit_report(slot, &state).unwrap();
        broker.destroy_slot(slot);
        drop(broker);

        let lines: Vec<String> = BufReader::new(server_end)
            .lines()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            lines,
            vec![
                "CREATE 0",
                "REPORT 0 1 1234 -32768 0 0 -1 255 0 -1",
                "DESTROY 0",
            ]
        );
    }

    #[test]
    fn enforces_per_seat_limit_of_four_controllers() {
        let (c, _s) = UnixStream::pair().unwrap();
        let mut opt = Some(c);
        let mut broker = BrokerClient::new(
            Box::new(move || opt.take().ok_or_else(|| io::Error::other("used"))),
            ZERO_BACKOFF,
        );
        for slot in 0..4 {
            assert_eq!(broker.create_slot(slot).unwrap(), slot as u8);
        }
        let err = broker.create_slot(4).unwrap_err();
        assert!(err.to_string().contains("limit (4)"), "{err}");
    }

    #[test]
    fn reconnects_and_restores_active_pads_after_service_restart() {
        let (c1, s1) = UnixStream::pair().unwrap();
        let (c2, s2) = UnixStream::pair().unwrap();
        let mut queue = std::collections::VecDeque::from([c1, c2]);
        let mut broker = BrokerClient::new(
            Box::new(move || queue.pop_front().ok_or_else(|| io::Error::other("down"))),
            ZERO_BACKOFF,
        );
        broker.create_slot(1).unwrap();
        // Simulate rubylight-seats.service stopping: close first server socket.
        drop(s1);
        // Next report triggers bounded reconnect, replays CREATE 1, and delivers REPORT 1.
        let state = InputStateRequest {
            buttons: button::EAST,
            ..Default::default()
        };
        broker.submit_report(1, &state).unwrap();
        drop(broker);

        let lines: Vec<String> = BufReader::new(s2).lines().map(Result::unwrap).collect();
        assert_eq!(lines[0], "CREATE 1");
        assert_eq!(lines[1], "REPORT 1 2 0 -1 0 0 -1 0 0 0");
    }

    #[test]
    fn stops_retrying_after_bounded_outage_and_returns_enodev() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_bg = Arc::clone(&attempts);
        let mut broker = BrokerClient::new(
            Box::new(move || {
                attempts_bg.fetch_add(1, Ordering::Relaxed);
                Err(io::Error::from_raw_os_error(libc::ECONNREFUSED))
            }),
            ZERO_BACKOFF,
        );
        let err1 = broker
            .submit_report(0, &InputStateRequest::default())
            .unwrap_err();
        assert_eq!(err1.raw_os_error(), Some(libc::ENODEV));
        assert_eq!(attempts.load(Ordering::Relaxed), MAX_RECONNECT_ATTEMPTS);

        // Subsequent reports during cooldown must NOT retry endlessly!
        let err2 = broker
            .submit_report(0, &InputStateRequest::default())
            .unwrap_err();
        assert_eq!(err2.raw_os_error(), Some(libc::ENODEV));
        assert_eq!(attempts.load(Ordering::Relaxed), MAX_RECONNECT_ATTEMPTS);
    }

    #[test]
    fn rejects_unsupported_controller_profiles_in_seat_mode() {
        use butterpollo_input_policy::input_policy::{
            USBIP_DUALSENSE, VHF_AUTO, VHF_DS4, VHF_DUALSENSE, VHF_STEAM_CONTROLLER, VHF_SWITCH,
            VHF_XBOX_ONE, VHF_XBOX_SERIES,
        };
        assert!(check_seat_profile(VHF_AUTO, true).is_ok());
        assert!(check_seat_profile(VHF_XBOX_ONE, true).is_ok());
        assert!(check_seat_profile(VHF_XBOX_SERIES, true).is_ok());
        assert!(check_seat_profile(VHF_XBOX_ONE, false).is_err());
        for unsupported in [
            VHF_DS4,
            VHF_DUALSENSE,
            VHF_SWITCH,
            VHF_STEAM_CONTROLLER,
            USBIP_DUALSENSE,
        ] {
            assert!(
                check_seat_profile(unsupported, true).is_err(),
                "profile {unsupported} must be rejected in seat mode"
            );
        }
    }
}
