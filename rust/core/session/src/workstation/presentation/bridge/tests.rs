//! Boundary and retirement tests for the private worker transport.

use super::super::{
    Receiver,
    feed::input::{Error as InputError, Event, Link, Outcome, Request as InputRequest},
};
use super::*;
use crate::workstation::{
    AccessPath, Attachment, LockPolicy, Permissions, Role, SessionIdentity,
    provider::{Coordinator, DeviceSession, StartRequest},
    test_provider::FakeProvider,
};
use rubylight_wire::work_input::Channel;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{atomic::AtomicBool, mpsc},
};

#[test]
fn approvals_are_one_use_and_cannot_move_across_pipes_sessions_or_presentations() {
    let mut offers = Offers::default();
    let publisher = AttachmentId(Uuid::new_v4());
    let presentation = PresentationId::new();
    let scope = ApprovalScope::new(publisher, presentation);
    assert!(Selection::new(1, ApprovalScope([0; 16])).is_err());
    let id = offers.offer(1, scope, 42).unwrap();
    let other = offers.offer(2, scope, 74).unwrap();
    assert!(Binding::new(1, id, [0; 16]).is_err());
    assert!(Binding::new(1, other, [3; 16]).is_err());
    assert!(Binding::new(0, id, [3; 16]).is_err());
    assert!(!id.matches(1, ApprovalScope::new(publisher, PresentationId::new())));
    assert!(!id.matches(
        1,
        ApprovalScope::new(AttachmentId(Uuid::new_v4()), presentation)
    ));
    let mut changed = id;
    changed.scope = ApprovalScope([1; 16]);
    assert!(offers.claim(changed).is_err());
    let first = Binding::new(1, id, [3; 16]).unwrap();
    let second = Binding::new(1, id, [4; 16]).unwrap();
    assert!(first.key() != second.key());
    let for_app = id.for_application(42.try_into().unwrap());
    assert!(offers.claim(for_app).is_err());
    let bound = Binding::new(1, for_app, [3; 16]).unwrap();
    assert!(first.key() != bound.key());
    let port = Inbox::default();
    let mut worker = Worker::new(port.clone(), bound, Pending).unwrap();
    assert!(!worker.withdraw_application(43));
    assert_eq!(Rc::strong_count(&port.0), 2);
    assert!(worker.withdraw_application(42));
    assert_eq!(Rc::strong_count(&port.0), 1);
    assert!(worker.pump().is_err());
    assert_eq!(offers.claim(id).unwrap(), 42);
    assert!(offers.claim(id).is_err());
    offers.pending.get_mut(&other).unwrap().0 = Instant::now();
    assert!(offers.claim(other).is_err());
    for i in 0..16 {
        offers.offer(1, scope, i).unwrap();
    }
    assert!(offers.offer(1, scope, 123).is_err());
    offers.clear();
    assert!(offers.offer(1, scope, 123).is_ok());
}

/// Shows whether anybody still has it.
struct Pipe {
    _open: Arc<()>,
}

impl Port for Pipe {
    fn try_send(&mut self, _: &[u8]) -> Result<bool> {
        Ok(true)
    }
    fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

#[test]
fn a_place_closes_with_its_window_even_while_the_pipe_is_being_opened() {
    let owner = Attachment {
        id: AttachmentId(Uuid::new_v4()),
        device: "dev-a".into(),
        role: Role::Control,
        path: AccessPath::Lan,
        presentation: PresentationId::new(),
        generation: 1,
        input_generation: None,
        viewer: None,
    };
    let mut leases = Leases::default();
    let one = Arc::new(());
    let pipe = || Pipe { _open: one.clone() };
    let closed = || Arc::strong_count(&one) == 1;

    let place = leases.reserve(&owner, Some(42)).unwrap();
    leases.withdraw_application(43);
    let mut lease = place.open(Some(42), pipe()).unwrap();
    assert!(lease.try_send(&[]).unwrap());
    leases.withdraw_application(42);
    assert!(lease.try_send(&[]).is_err() && closed());

    // The program is withdrawn or everybody has to leave, and only then the pipe opens.
    let ends: [fn(&mut Leases); 2] = [
        |all| all.withdraw_application(42),
        |all| all.reconcile(None),
    ];
    for end in ends {
        let place = leases.reserve(&owner, Some(42)).unwrap();
        end(&mut leases);
        assert!(place.open(Some(42), pipe()).is_err() && closed());
    }
    let place = leases.reserve(&owner, Some(42)).unwrap();
    let other = place.open(Some(43), pipe());
    assert!(other.is_err() && closed(), "the pipe of another program");
}

#[derive(Default, Clone)]
struct Inbox(Rc<RefCell<Option<Vec<u8>>>>);
impl Port for Inbox {
    fn try_send(&mut self, data: &[u8]) -> Result<bool> {
        assert!(self.0.borrow_mut().replace(data.to_owned()).is_none());
        Ok(true)
    }
    fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.borrow_mut().take())
    }
}

struct Pending;
impl WindowSource for Pending {
    type Image = ();
    type Encoded = Vec<u8>;
    fn stream_format(&self) -> Result<super::super::feed::StreamFormat> {
        super::super::feed::StreamFormat::new(59_940, 6000, true)
    }
    fn capture_lead(&self) -> Duration {
        Duration::from_millis(50)
    }
    fn recheck(&mut self) -> Result<()> {
        Ok(())
    }
    fn acquire(&mut self) -> Result<Option<(Instant, ())>> {
        Ok(Some((Instant::now(), ())))
    }
    fn encode(&mut self, _image: (), _key: bool, _rate: u32) -> Result<Output<Vec<u8>>> {
        Ok(Output::Pending)
    }
    fn poll(&mut self) -> Result<Output<Vec<u8>>> {
        Ok(Output::Pending)
    }
}

fn unbound() -> (Worker<Inbox, Pending>, Inbox, [u8; 16]) {
    let port = Inbox::default();
    let binding = Binding::new(
        5,
        Selection::new(5, ApprovalScope([9; 16])).unwrap(),
        [64; 16],
    )
    .unwrap();
    (
        Worker::new(port.clone(), binding, Pending).unwrap(),
        port,
        binding.key(),
    )
}

fn fixture() -> (Worker<Inbox, Pending>, Inbox, [u8; 16]) {
    let (mut worker, mut port, key) = unbound();
    port.try_send(&encode(key, 1, Request::Describe {}).unwrap())
        .unwrap();
    assert!(worker.pump().unwrap());
    let reply = port.try_receive().unwrap().unwrap();
    assert!(matches!(
        decode::<Reply>(key, 1, &reply),
        Ok(Reply::Format {
            rate_millihz: 59_940,
            bitrate_kbps: 6000,
            full_chroma: true,
            capture_lead_ns: 50_000_000,
            window: None,
            announces: false,
        })
    ));
    (worker, port, key)
}

#[test]
fn format_is_mandatory_once_and_never_chosen_by_the_caller() {
    let (mut worker, mut port, key) = unbound();
    port.try_send(&encode(key, 1, Request::Acquire {}).unwrap())
        .unwrap();
    assert!(worker.pump().is_err());
    let (mut worker, mut port, key) = fixture();
    port.try_send(&encode(key, 2, Request::Describe {}).unwrap())
        .unwrap();
    assert!(worker.pump().is_err());
    let (mut worker, mut port, key) = unbound();
    let mut body: serde_json::Value =
        serde_json::from_slice(&encode(key, 1, Request::Describe {}).unwrap()).unwrap();
    body["body"]["rate_millihz"] = 120_000.into();
    port.try_send(&serde_json::to_vec(&body).unwrap()).unwrap();
    assert!(worker.pump().is_err());
}

fn submit(image: u64) -> Request {
    Request::Encode {
        image,
        keyframe: true,
        bitrate_kbps: 6000,
    }
}

#[test]
fn target_queries_have_no_action_payload_and_require_a_completed_picture() {
    for target in [
        InputTarget::Keyboard {},
        InputTarget::Pointer { x: 120, y: 80 },
    ] {
        let (mut worker, mut port, key) = fixture();
        let request = Request::ObserveTarget { image: 2, target };
        let bytes = encode(key, 2, request).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for field in ["button", "key", "text", "down", "window", "pid", "activate"] {
            let mut action = value.clone();
            action["body"]["target"][field] = 1.into();
            assert!(decode::<Request>(key, 2, &serde_json::to_vec(&action).unwrap()).is_err());
        }
        port.try_send(&bytes).unwrap();
        assert!(worker.pump().is_err());
        assert!(port.try_receive().unwrap().is_none());
    }
}

#[test]
fn game_audio_cannot_choose_an_endpoint_or_precede_a_picture() {
    let (mut worker, mut port, key) = fixture();
    let data = encode(
        key,
        2,
        Request::GameAudio {
            image: 2,
            packet_ms: 10,
            high_quality: false,
        },
    )
    .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(value["body"]["packet_ms"], 10);
    for field in ["pid", "microphone", "window", "device", "endpoint", "mix"] {
        let mut action = value.clone();
        action["body"][field] = 1.into();
        assert!(decode::<Request>(key, 2, &serde_json::to_vec(&action).unwrap()).is_err());
    }
    let mut missing = value;
    missing["body"].as_object_mut().unwrap().remove("packet_ms");
    assert!(decode::<Request>(key, 2, &serde_json::to_vec(&missing).unwrap()).is_err());
    port.try_send(&data).unwrap();
    assert!(worker.pump().is_err());
    assert!(port.try_receive().unwrap().is_none());
}

#[test]
fn input_cannot_target_another_window_or_precede_a_picture() {
    for request in [
        Request::OpenInput {
            image: 2,
            whole_desktop: false,
        },
        Request::SendInput {
            stream: 1,
            image: 2,
            event: [0; 16],
        },
        Request::CheckInput { stream: 1 },
        Request::CloseInput { stream: 1 },
    ] {
        let (mut worker, mut port, key) = fixture();
        let data = encode(key, 2, request).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&data).unwrap();
        for field in ["pid", "window", "target", "text", "clipboard", "activate"] {
            let mut action = value.clone();
            action["body"][field] = 1.into();
            assert!(decode::<Request>(key, 2, &serde_json::to_vec(&action).unwrap()).is_err());
        }
        port.try_send(&data).unwrap();
        assert!(worker.pump().is_err());
        assert!(worker.pump().is_err());
        assert!(port.try_receive().unwrap().is_none());
    }
}

#[test]
fn partial_or_misordered_control_permanently_closes_the_worker() {
    for case in 0..8 {
        let (mut worker, mut port, key) = fixture();
        let mut frame = encode(key, 2, Request::Acquire {}).unwrap();
        match case {
            0 => frame.truncate(frame.len() - 1),
            1 => frame = encode(key, 3, Request::Acquire {}).unwrap(),
            2 => frame = encode([0; 16], 2, Request::Acquire {}).unwrap(),
            3 => frame = vec![0; MAX_CONTROL + 1],
            4 => frame = encode(key, 2, submit(2)).unwrap(),
            5 => frame = encode(key, 2, Request::Poll { image: 2 }).unwrap(),
            6 | 7 => {
                let mut value: serde_json::Value = serde_json::from_slice(&frame).unwrap();
                if case == 6 {
                    value["version"] = 2.into();
                } else {
                    value["body"]["window"] = 1.into();
                }
                frame = serde_json::to_vec(&value).unwrap();
            }
            _ => unreachable!(),
        }
        port.try_send(&frame).unwrap();
        assert!(worker.pump().is_err(), "case {case}");
        assert!(port.try_receive().unwrap().is_none());
        assert!(worker.pump().is_err());
    }
}

#[test]
fn refreshing_a_static_window_discards_queued_pixels_and_never_interrupts_encoding() {
    for pending in [false, true] {
        let (mut worker, mut port, key) = fixture();
        port.try_send(&encode(key, 2, Request::Acquire {}).unwrap())
            .unwrap();
        assert!(worker.pump().unwrap());
        assert!(matches!(
            decode::<Reply>(key, 2, &port.try_receive().unwrap().unwrap()),
            Ok(Reply::Captured { .. })
        ));
        if pending {
            port.try_send(&encode(key, 3, submit(2)).unwrap()).unwrap();
            assert!(worker.pump().unwrap());
            assert!(matches!(
                decode::<Reply>(key, 3, &port.try_receive().unwrap().unwrap()),
                Ok(Reply::Pending { image: 2 })
            ));
        }
        let sequence = if pending { 4 } else { 3 };
        port.try_send(&encode(key, sequence, Request::RefreshCapture {}).unwrap())
            .unwrap();
        if !pending {
            assert!(worker.pump().unwrap());
            assert!(matches!(
                decode::<Reply>(key, 3, &port.try_receive().unwrap().unwrap()),
                Ok(Reply::Refreshed {})
            ));
            port.try_send(&encode(key, 4, submit(2)).unwrap()).unwrap();
        }
        assert!(worker.pump().is_err());
        assert!(port.try_receive().unwrap().is_none());
    }
}

#[test]
fn no_replay_replacement_or_other_ticket_while_encoding() {
    for case in 0..6 {
        let (mut worker, mut port, key) = fixture();
        port.try_send(&encode(key, 2, Request::Acquire {}).unwrap())
            .unwrap();
        assert!(worker.pump().unwrap());
        let reply = port.try_receive().unwrap().unwrap();
        assert!(matches!(
            decode::<Reply>(key, 2, &reply),
            Ok(Reply::Captured { .. })
        ));
        assert!(decode::<Reply>(key, 3, &reply).is_err());
        assert!(decode::<Reply>([0; 16], 2, &reply).is_err());
        if case < 2 {
            port.try_send(&encode(key, 3, submit(2)).unwrap()).unwrap();
            assert!(worker.pump().unwrap());
            let reply = port.try_receive().unwrap().unwrap();
            assert!(matches!(
                decode::<Reply>(key, 3, &reply),
                Ok(Reply::Pending { image: 2 })
            ));
        }
        let bytes = match case {
            0 => encode(key, 4, Request::Acquire {}),
            1 => encode(key, 4, Request::Poll { image: 4 }),
            2 => encode(key, 2, Request::Acquire {}),
            3 => encode(key, 3, submit(3)),
            _ => encode(
                key,
                3,
                Request::Encode {
                    image: 2,
                    keyframe: false,
                    bitrate_kbps: if case == 4 { 0 } else { 6001 },
                },
            ),
        }
        .unwrap();
        port.try_send(&bytes).unwrap();
        assert!(worker.pump().is_err());
        assert!(port.try_receive().unwrap().is_none());
        assert!(worker.pump().is_err());
    }
}

#[test]
fn route_loss_or_worker_retirement_stops_both_directions_permanently() {
    use std::cell::Cell;
    let inbox = Inbox::default();
    assert!(WatchedPort::new(inbox.clone(), || false).is_err());
    let live = Rc::new(Cell::new(true));
    let watch = Rc::downgrade(&live);
    let mut pipe = WatchedPort::new(inbox.clone(), move || {
        watch.upgrade().is_some_and(|ok| ok.get())
    })
    .unwrap();
    assert!(pipe.try_send(b"one").unwrap());
    live.set(false);
    assert!(pipe.try_receive().is_err());
    live.set(true);
    assert!(pipe.try_send(b"two").is_err());
    assert_eq!(inbox.0.borrow().as_deref(), Some(b"one".as_slice()));

    let watch = Rc::downgrade(&live);
    let mut second = WatchedPort::new(inbox, move || watch.upgrade().is_some()).unwrap();
    drop(live);
    assert!(second.try_receive().is_err());
}

#[test]
fn notification_during_receive_or_between_fragments_cannot_deliver_a_complete_picture() {
    use std::cell::Cell;
    // The local check succeeds at bind and before reading, then fails
    // before the request can reach the source.
    let checks = Cell::new(0);
    let mut inbound = Inbox::default();
    inbound.try_send(b"pending request").unwrap();
    let mut pipe = WatchedPort::new(inbound, move || {
        checks.set(checks.get() + 1);
        checks.get() < 3
    })
    .unwrap();
    assert!(pipe.try_receive().is_err());

    let live = Rc::new(Cell::new(true));
    let watch = live.clone();
    let mut inbox = Inbox::default();
    let mut pipe = WatchedPort::new(inbox.clone(), move || watch.get()).unwrap();
    let mut delivered = Vec::new();
    let data = vec![0x5a; 100_000];
    let sent = fragments::send([12; 16], 9, &data, |part| {
        require(pipe.try_send(part)?)?;
        delivered.push(inbox.try_receive()?.unwrap());
        live.set(false);
        Ok(())
    });
    assert!(sent.is_err());
    assert_eq!(delivered.len(), 1);
    let mut messages = delivered.into_iter();
    assert!(
        fragments::receive([12; 16], 9, data.len(), || messages
            .next()
            .ok_or(ProviderError::Unavailable))
        .is_err()
    );
}

#[test]
fn display_query_requires_description_and_approved_window() {
    for (sequence, (mut worker, mut port, key)) in [(1, unbound()), (2, fixture())] {
        let request = encode(key, sequence, Request::WorkspaceDisplays {}).unwrap();
        port.try_send(&request).unwrap();
        assert!(worker.pump().is_err());
        assert!(port.try_receive().unwrap().is_none());
        assert!(worker.pump().is_err());
    }
}

#[test]
fn maximum_topology_fits_control_envelope_and_uses_canonical_encoding() {
    use rubylight_native_api::workspace::{Display, Layout, MAX_DISPLAYS};
    let template = Layout::single_display(1920, 1080).displays[0];
    let displays: Vec<_> = (0..MAX_DISPLAYS)
        .map(|i| Display {
            id: u64::MAX - i as u64,
            x: i as i32 * 1920,
            primary: i == 0,
            ..template
        })
        .collect();
    let expected = Topology::new(&displays).unwrap();
    let key = [255; 16];
    let message = encode(
        key,
        u64::MAX,
        Reply::WorkspaceDisplays {
            topology: hex::encode(expected.encode()),
        },
    )
    .unwrap();
    let Reply::WorkspaceDisplays { topology } = decode::<Reply>(key, u64::MAX, &message).unwrap()
    else {
        panic!()
    };
    assert_eq!(topology.len(), Topology::MAX_BYTES * 2);
    assert!(decode_topology(&topology).unwrap() == expected);
    for invalid in [
        topology.to_uppercase(),
        topology[1..].into(),
        topology[2..].into(),
        format!("{topology}00"),
        "g0".into(),
    ] {
        assert!(decode_topology(&invalid).is_err());
    }
}

#[test]
fn cold_encode_timeout_budget_and_reply_deadline_tolerate_slow_hardware_init() {
    assert!(WAIT >= Duration::from_secs(5));
    assert!(ENCODE_WAIT >= Duration::from_secs(10));
    assert!(CAPTURE_MAX_AGE <= WAIT);

    struct SlowColdEncoder;
    impl WindowSource for SlowColdEncoder {
        type Image = ();
        type Encoded = Vec<u8>;
        fn stream_format(&self) -> Result<super::super::feed::StreamFormat> {
            super::super::feed::StreamFormat::new(60_000, 10_000, false)
        }
        fn recheck(&mut self) -> Result<()> {
            Ok(())
        }
        fn acquire(&mut self) -> Result<Option<(Instant, ())>> {
            Ok(Some((Instant::now(), ())))
        }
        fn encode(&mut self, _: (), _: bool, _: u32) -> Result<Output<Vec<u8>>> {
            std::thread::sleep(Duration::from_millis(20));
            Ok(Output::Whole {
                data: vec![0xaa, 0xbb, 0xcc, 0xdd],
                independent: true,
            })
        }
        fn poll(&mut self) -> Result<Output<Vec<u8>>> {
            Ok(Output::Pending)
        }
    }

    #[derive(Default, Clone)]
    struct QueuePort {
        inbound: Rc<RefCell<std::collections::VecDeque<Vec<u8>>>>,
        outbound: Rc<RefCell<std::collections::VecDeque<Vec<u8>>>>,
    }
    impl Port for QueuePort {
        fn try_send(&mut self, data: &[u8]) -> Result<bool> {
            self.outbound.borrow_mut().push_back(data.to_owned());
            Ok(true)
        }
        fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
            Ok(self.inbound.borrow_mut().pop_front())
        }
    }

    let port = QueuePort::default();
    let binding = Binding::new(
        9,
        Selection::new(9, ApprovalScope([7; 16])).unwrap(),
        [11; 16],
    )
    .unwrap();
    let key = binding.key();
    let mut worker = Worker::new(port.clone(), binding, SlowColdEncoder).unwrap();
    port.inbound
        .borrow_mut()
        .push_back(encode(key, 1, Request::Describe {}).unwrap());
    assert!(worker.pump().unwrap());
    let _ = port.outbound.borrow_mut().pop_front().unwrap();

    port.inbound
        .borrow_mut()
        .push_back(encode(key, 2, Request::Acquire {}).unwrap());
    assert!(worker.pump().unwrap());
    assert!(matches!(
        decode::<Reply>(key, 2, &port.outbound.borrow_mut().pop_front().unwrap()),
        Ok(Reply::Captured { .. })
    ));

    port.inbound
        .borrow_mut()
        .push_back(encode(key, 3, submit(2)).unwrap());
    assert!(worker.pump().unwrap());
    let header = port.outbound.borrow_mut().pop_front().unwrap();
    assert!(matches!(
        decode::<Reply>(key, 3, &header),
        Ok(Reply::Picture {
            image: 2,
            length: 4,
            independent: true
        })
    ));
    let payload = fragments::receive(key, 3, 4, || {
        port.outbound
            .borrow_mut()
            .pop_front()
            .ok_or(ProviderError::Unavailable)
    })
    .unwrap();
    assert_eq!(payload, [0xaa, 0xbb, 0xcc, 0xdd]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkFault {
    None,
    DropOnAcquire,
    DropOnEncode,
    DropOnPoll,
}

struct CountingState {
    checks: usize,
    workspace_reads: usize,
    acquires: usize,
    encodes: usize,
    polls: usize,
    alive: bool,
    fault: WorkFault,
    drift: bool,
    arrived: Option<bool>,
}

impl CountingState {
    fn new() -> Self {
        Self {
            checks: 0,
            workspace_reads: 0,
            acquires: 0,
            encodes: 0,
            polls: 0,
            alive: true,
            fault: WorkFault::None,
            drift: false,
            arrived: None,
        }
    }
}

struct CountingSource {
    state: Rc<RefCell<CountingState>>,
    window: bool,
}

impl CountingSource {
    fn new(state: Rc<RefCell<CountingState>>, window: bool) -> Self {
        Self { state, window }
    }
}

pub(super) fn counting_topology(offset: i32) -> Topology {
    use rubylight_native_api::workspace::Layout;
    let mut display = Layout::single_display(1920, 1080).displays[0];
    display.x = offset;
    Topology::new(&[display]).unwrap()
}

pub(super) fn counting_stream(window: bool) -> super::super::feed::StreamFormat {
    let format = super::super::feed::StreamFormat::new(60_000, 6000, false).unwrap();
    if !window {
        return format;
    }
    use super::super::feed::video::WindowFormat;
    use butterpollo_media_policy::rtsp::Negotiated;
    let negotiated = Negotiated {
        whole_frames: true,
        codec: 0,
        ..Default::default()
    };
    let window = WindowFormat::from_negotiated(&negotiated, (0, 0), (1280, 720), 96).unwrap();
    // The longest there is, for the size limit of the private messages.
    format.with_window(window.of([u64::MAX; 3])).unwrap()
}

impl WindowSource for CountingSource {
    type Image = u64;
    type Encoded = Vec<u8>;

    fn stream_format(&self) -> Result<super::super::feed::StreamFormat> {
        Ok(counting_stream(self.window))
    }

    fn workspace_displays(&mut self) -> Result<Topology> {
        let mut state = self.state.borrow_mut();
        state.workspace_reads += 1;
        Ok(counting_topology(i32::from(state.drift)))
    }

    fn recheck(&mut self) -> Result<()> {
        let mut state = self.state.borrow_mut();
        state.checks += 1;
        state.alive.then_some(()).ok_or(ProviderError::Unavailable)
    }

    fn arrived(&mut self) -> Result<Option<bool>> {
        Ok(self.state.borrow().arrived)
    }

    fn acquire(&mut self) -> Result<Option<(Instant, u64)>> {
        let mut state = self.state.borrow_mut();
        state.acquires += 1;
        if state.fault == WorkFault::DropOnAcquire {
            state.alive = false;
        }
        Ok(Some((Instant::now(), state.acquires as u64)))
    }

    fn encode(&mut self, _: u64, _: bool, _: u32) -> Result<Output<Vec<u8>>> {
        let mut state = self.state.borrow_mut();
        state.encodes += 1;
        if state.fault == WorkFault::DropOnEncode {
            state.alive = false;
        }
        Ok(Output::Pending)
    }

    fn poll(&mut self) -> Result<Output<Vec<u8>>> {
        let mut state = self.state.borrow_mut();
        state.polls += 1;
        if state.fault == WorkFault::DropOnPoll {
            state.alive = false;
        }
        Ok(Output::Pending)
    }
}

fn counting_worker(
    window: bool,
    fault: WorkFault,
) -> (
    Worker<Inbox, CountingSource>,
    Inbox,
    [u8; 16],
    Rc<RefCell<CountingState>>,
) {
    let port = Inbox::default();
    let binding = Binding::new(
        5,
        Selection::new(5, ApprovalScope([9; 16]))
            .unwrap()
            .for_application(42.try_into().unwrap()),
        [64; 16],
    )
    .unwrap();
    let key = binding.key();
    let state = Rc::new(RefCell::new(CountingState::new()));
    state.borrow_mut().fault = fault;
    let source = CountingSource::new(state.clone(), window);
    let worker = Worker::new(port.clone(), binding, source).unwrap();
    (worker, port, key, state)
}

fn pump_reply(
    worker: &mut Worker<Inbox, CountingSource>,
    port: &mut Inbox,
    key: [u8; 16],
    sequence: u64,
    request: Request,
) -> Reply {
    port.try_send(&encode(key, sequence, request).unwrap())
        .unwrap();
    assert!(worker.pump().unwrap());
    decode(key, sequence, &port.try_receive().unwrap().unwrap()).unwrap()
}

#[test]
fn worker_brackets_capture_encode_and_poll_once_but_check_performs_one_full_check() {
    let (mut worker, mut port, key, state) = counting_worker(false, WorkFault::None);
    assert_eq!(state.borrow().checks, 1, "new source is checked once");

    assert!(matches!(
        pump_reply(&mut worker, &mut port, key, 1, Request::Describe {}),
        Reply::Format { .. }
    ));
    assert_eq!(state.borrow().checks, 3, "Describe keeps pre/post checks");
    assert!(matches!(
        pump_reply(&mut worker, &mut port, key, 2, Request::Acquire {}),
        Reply::Captured { .. }
    ));
    assert_eq!(state.borrow().checks, 5, "Acquire keeps pre/post checks");
    assert!(matches!(
        pump_reply(
            &mut worker,
            &mut port,
            key,
            3,
            Request::Encode {
                image: 2,
                keyframe: true,
                bitrate_kbps: 6000,
            }
        ),
        Reply::Pending { image: 2 }
    ));
    assert_eq!(state.borrow().checks, 7, "Encode keeps pre/post checks");
    assert!(matches!(
        pump_reply(&mut worker, &mut port, key, 4, Request::Poll { image: 2 }),
        Reply::Pending { image: 2 }
    ));
    assert_eq!(state.borrow().checks, 9, "Poll keeps pre/post checks");
    assert!(matches!(
        pump_reply(&mut worker, &mut port, key, 5, Request::Check {}),
        Reply::Checked {}
    ));
    assert_eq!(
        state.borrow().checks,
        10,
        "Check itself performs exactly one full source check"
    );
    assert!(matches!(
        pump_reply(&mut worker, &mut port, key, 6, Request::Check {}),
        Reply::Checked {}
    ));
    assert_eq!(
        state.borrow().checks,
        11,
        "repeated Check requests remain one full source check each"
    );
    {
        let state = state.borrow();
        assert_eq!((state.acquires, state.encodes, state.polls), (1, 1, 1));
        assert_eq!(state.workspace_reads, 0);
    }

    // A source that disappears during Check fails closed without a reply and
    // does not run a second source check before retiring the worker.
    state.borrow_mut().alive = false;
    port.try_send(&encode(key, 7, Request::Check {}).unwrap())
        .unwrap();
    assert!(worker.pump().is_err());
    assert_eq!(state.borrow().checks, 12);
    assert!(port.try_receive().unwrap().is_none());
    assert!(worker.pump().is_err());
}

#[test]
fn workspace_drift_is_rejected_on_encode_poll_and_single_check_without_a_reply() {
    for case in ["encode", "poll", "check"] {
        let (mut worker, mut port, key, state) = counting_worker(true, WorkFault::None);
        assert!(matches!(
            pump_reply(&mut worker, &mut port, key, 1, Request::Describe {}),
            Reply::Format { .. }
        ));
        assert!(matches!(
            pump_reply(
                &mut worker,
                &mut port,
                key,
                2,
                Request::WorkspaceDisplays {}
            ),
            Reply::WorkspaceDisplays { .. }
        ));
        assert!(matches!(
            pump_reply(&mut worker, &mut port, key, 3, Request::Acquire {}),
            Reply::Captured { .. }
        ));
        let mut next = 4;
        if case == "poll" {
            assert!(matches!(
                pump_reply(
                    &mut worker,
                    &mut port,
                    key,
                    next,
                    Request::Encode {
                        image: 3,
                        keyframe: true,
                        bitrate_kbps: 6000,
                    }
                ),
                Reply::Pending { image: 3 }
            ));
            next += 1;
        }
        state.borrow_mut().drift = true;
        let request = match case {
            "encode" => Request::Encode {
                image: 3,
                keyframe: true,
                bitrate_kbps: 6000,
            },
            "poll" => Request::Poll { image: 3 },
            "check" => Request::Check {},
            _ => unreachable!(),
        };
        port.try_send(&encode(key, next, request).unwrap()).unwrap();
        assert!(worker.pump().is_err(), "{case} must reject display drift");
        assert!(
            port.try_receive().unwrap().is_none(),
            "{case} must not emit a stale reply after drift"
        );
        assert!(worker.pump().is_err(), "{case} retires the worker");
        if case == "poll" {
            assert_eq!(
                state.borrow().polls,
                0,
                "pre-poll check rejects drift first"
            );
        }
    }
}

#[test]
fn a_worker_announces_the_next_picture_once_after_each_look() {
    let (mut worker, mut port, key, state) = counting_worker(false, WorkFault::None);
    state.borrow_mut().arrived = Some(true);
    assert!(matches!(
        pump_reply(&mut worker, &mut port, key, 1, Request::Describe {}),
        Reply::Format {
            announces: true,
            ..
        }
    ));
    let word = |worker: &mut Worker<Inbox, CountingSource>, port: &mut Inbox, sequence| {
        assert!(!worker.pump().unwrap(), "it counts as no work");
        let message = port.try_receive().unwrap()?;
        Some(matches!(
            decode(key, sequence, &message),
            Ok(Reply::Arrived {})
        ))
    };
    assert_eq!(word(&mut worker, &mut port, 1), None, "nobody looked yet");
    for sequence in [2, 3] {
        assert!(matches!(
            pump_reply(&mut worker, &mut port, key, sequence, Request::Acquire {}),
            Reply::Captured { .. }
        ));
        state.borrow_mut().arrived = Some(false);
        assert_eq!(word(&mut worker, &mut port, sequence), None);
        state.borrow_mut().arrived = Some(true);
        assert_eq!(word(&mut worker, &mut port, sequence), Some(true));
        assert_eq!(word(&mut worker, &mut port, sequence), None, "only once");
    }
    // It never looked at the window for that.
    assert_eq!(state.borrow().acquires, 2);
}

/// What a worker written by hand has sent, in order. Requests go nowhere.
#[derive(Clone, Default)]
struct Sent(Arc<Mutex<std::collections::VecDeque<Vec<u8>>>>);
impl Port for Sent {
    fn try_send(&mut self, _: &[u8]) -> Result<bool> {
        Ok(true)
    }
    fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().pop_front())
    }
}

/// The host's end of such a pipe, and how the worker answers.
fn host_end(next: NextPicture) -> (Remote<Sent>, impl Fn(u64, Reply)) {
    const KEY: [u8; 16] = [0x44; 16];
    let sent = Sent::default();
    let exchange = Exchange {
        port: sent.clone(),
        key: KEY,
        sequence: 0,
        pending: None,
        captured: None,
        windows_updates: None,
        last_picture: None,
        next,
        input_checked: false,
        released: Arc::default(),
    };
    let remote = Remote {
        exchange: Arc::new(Mutex::new(Some(exchange))),
        application: Some(42),
        capture_lead: Duration::ZERO,
    };
    let say = move |sequence, reply| {
        let message = encode(KEY, sequence, reply).unwrap();
        sent.0.lock().unwrap().push_back(message);
    };
    (remote, say)
}

#[test]
fn the_host_hears_of_the_next_picture_also_across_its_own_request() {
    let (mut remote, say) = host_end(NextPicture::There);
    assert_eq!(
        remote.arrived().unwrap(),
        Some(true),
        "the first look is free"
    );
    say(1, Reply::Idle {});
    assert!(remote.acquire().unwrap().is_none());
    assert_eq!(remote.arrived().unwrap(), Some(false));
    say(1, Reply::Arrived {});
    assert_eq!(remote.arrived().unwrap(), Some(true));
    assert_eq!(remote.arrived().unwrap(), Some(true), "until it looks");
    say(
        2,
        Reply::Captured {
            age_ns: 0,
            windows_updates: Some(7),
        },
    );
    assert!(remote.acquire().unwrap().is_some());
    assert_eq!(remote.windows_updates(), Some(7));
    // The worker sent its word before it saw the next request.
    say(2, Reply::Arrived {});
    say(3, Reply::Checked {});
    remote.recheck().unwrap();
    assert_eq!(remote.arrived().unwrap(), Some(true));
    // One that crosses the look itself is about a picture the look has taken.
    say(4, Reply::Idle {});
    assert!(remote.acquire().unwrap().is_none());
    say(4, Reply::Arrived {});
    say(5, Reply::Idle {});
    assert!(remote.acquire().unwrap().is_none());
    assert_eq!(remote.arrived().unwrap(), Some(false));
}

#[test]
fn a_worker_that_says_more_than_it_may_loses_its_window() {
    // A second word for the same look, one with a wrong number, and an answer nobody asked for.
    for (sequence, reply) in [
        (1, Reply::Arrived {}),
        (7, Reply::Arrived {}),
        (1, Reply::Idle {}),
    ] {
        let (mut remote, say) = host_end(NextPicture::There);
        say(1, Reply::Idle {});
        assert!(remote.acquire().unwrap().is_none());
        if sequence == 1 && matches!(reply, Reply::Arrived {}) {
            say(1, Reply::Arrived {});
            assert_eq!(remote.arrived().unwrap(), Some(true));
            say(sequence, reply);
            // The answer lies behind it, so only the word too many can be what fails.
            say(2, Reply::Checked {});
            assert!(remote.recheck().is_err());
        } else {
            say(sequence, reply);
            assert!(remote.arrived().is_err());
        }
        assert!(remote.arrived().is_err(), "for good");
    }
    // One that can't tell is never listened to between two requests.
    let (mut remote, say) = host_end(NextPicture::None);
    say(0, Reply::Arrived {});
    say(1, Reply::Checked {});
    assert_eq!(remote.arrived().unwrap(), None);
    assert!(remote.recheck().is_err());
}

#[test]
fn host_remote_checked_operations_emit_no_extra_check_rpc_and_keep_explicit_recheck() {
    use std::collections::VecDeque;

    const KEY: [u8; 16] = [0x44; 16];
    struct Script {
        state: Arc<Mutex<ScriptState>>,
    }
    #[derive(Default)]
    struct ScriptState {
        replies: VecDeque<Vec<u8>>,
        inbound: Option<Vec<u8>>,
        sent: Vec<Vec<u8>>,
    }
    impl Port for Script {
        fn try_send(&mut self, data: &[u8]) -> Result<bool> {
            let mut state = self.state.lock().unwrap();
            state.sent.push(data.to_owned());
            state.inbound = Some(
                state
                    .replies
                    .pop_front()
                    .ok_or(ProviderError::Unavailable)?,
            );
            Ok(true)
        }
        fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
            Ok(self.state.lock().unwrap().inbound.take())
        }
    }

    let state = Arc::new(Mutex::new(ScriptState {
        replies: VecDeque::from([
            encode(
                KEY,
                1,
                Reply::Captured {
                    age_ns: 0,
                    windows_updates: None,
                },
            )
            .unwrap(),
            encode(KEY, 2, Reply::Pending { image: 1 }).unwrap(),
            encode(KEY, 3, Reply::Pending { image: 1 }).unwrap(),
            encode(KEY, 4, Reply::Checked {}).unwrap(),
        ]),
        inbound: None,
        sent: Vec::new(),
    }));
    let script = Script {
        state: state.clone(),
    };
    let exchange = Exchange {
        port: script,
        key: KEY,
        sequence: 0,
        pending: None,
        captured: None,
        windows_updates: None,
        last_picture: None,
        next: NextPicture::None,
        input_checked: false,
        released: Arc::default(),
    };
    let mut remote = Remote {
        exchange: Arc::new(Mutex::new(Some(exchange))),
        application: Some(42),
        capture_lead: Duration::ZERO,
    };
    assert!(matches!(remote.acquire_checked().unwrap(), Some((_, 1))));
    assert!(matches!(
        remote.encode_checked(1, true, 6000).unwrap(),
        Output::Pending
    ));
    assert!(matches!(remote.poll_checked().unwrap(), Output::Pending));
    remote.recheck().unwrap();

    let ops: Vec<String> = state
        .lock()
        .unwrap()
        .sent
        .iter()
        .enumerate()
        .map(|(index, bytes)| {
            let _ = decode::<Request>(KEY, index as u64 + 1, bytes).unwrap();
            let value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            value["body"]["op"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(ops, ["acquire", "encode", "poll", "check"]);
}

#[test]
fn worker_rejects_disappearance_during_capture_encode_or_poll_before_any_reply() {
    for (fault, acquires, encodes, polls) in [
        (WorkFault::DropOnAcquire, 1, 0, 0),
        (WorkFault::DropOnEncode, 1, 1, 0),
        (WorkFault::DropOnPoll, 1, 1, 1),
    ] {
        let (mut worker, mut port, key, state) = counting_worker(false, fault);
        assert!(matches!(
            pump_reply(&mut worker, &mut port, key, 1, Request::Describe {}),
            Reply::Format { .. }
        ));
        if matches!(fault, WorkFault::DropOnAcquire) {
            port.try_send(&encode(key, 2, Request::Acquire {}).unwrap())
                .unwrap();
            assert!(worker.pump().is_err());
        } else {
            assert!(matches!(
                pump_reply(&mut worker, &mut port, key, 2, Request::Acquire {}),
                Reply::Captured { .. }
            ));
            port.try_send(
                &encode(
                    key,
                    3,
                    Request::Encode {
                        image: 2,
                        keyframe: true,
                        bitrate_kbps: 6000,
                    },
                )
                .unwrap(),
            )
            .unwrap();
            if matches!(fault, WorkFault::DropOnEncode) {
                assert!(worker.pump().is_err());
            } else {
                assert!(worker.pump().unwrap());
                assert!(matches!(
                    decode::<Reply>(key, 3, &port.try_receive().unwrap().unwrap()),
                    Ok(Reply::Pending { image: 2 })
                ));
                port.try_send(&encode(key, 4, Request::Poll { image: 2 }).unwrap())
                    .unwrap();
                assert!(worker.pump().is_err());
            }
        }
        let state = state.borrow();
        assert_eq!(
            (state.acquires, state.encodes, state.polls),
            (acquires, encodes, polls),
            "fault {fault:?} reached the intended mutable work"
        );
        assert!(!state.alive);
        drop(state);
        assert!(
            port.try_receive().unwrap().is_none(),
            "fault must close without returning a stale reply"
        );
        assert!(worker.pump().is_err());
    }
}

/// The private pipe between two threads.
struct Duplex(mpsc::Sender<Vec<u8>>, mpsc::Receiver<Vec<u8>>);
impl Port for Duplex {
    fn try_send(&mut self, data: &[u8]) -> Result<bool> {
        self.0
            .send(data.to_owned())
            .map_err(|_| ProviderError::Unavailable)?;
        Ok(true)
    }
    fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        match self.1.try_recv() {
            Ok(data) => Ok(Some(data)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(ProviderError::Unavailable),
        }
    }
}

/// A device that has the picture and the input of `source`, whose worker runs in a thread of its
/// own, with a live coordinator between them.
pub(super) struct Live<S: WindowSource> {
    pub(super) host: Coordinator<FakeProvider>,
    pub(super) feed: Feed<S>,
    receiver: Receiver,
    link: Link,
    client: Channel,
    leases: Leases,
    worker: std::thread::JoinHandle<()>,
}

/// The worker crashes as soon as `crashed` is set.
pub(super) fn live<S>(
    source: S,
    crashed: &Arc<AtomicBool>,
) -> Live<impl WindowSource<Encoded = AccessUnit> + use<S>>
where
    S: WindowSource<Encoded = Vec<u8>> + Send + 'static,
{
    let presentation = PresentationId::new();
    let mut host = Coordinator::new(
        FakeProvider::new()
            .with_identity(SessionIdentity {
                provider: "test".into(),
                session_id: 2,
                account: "S-1-5-21-1000".into(),
                logon_id: 7,
                desktop: r"WinSta0\Default".into(),
                worker_pid: 42,
                worker_created: 99,
            })
            .with_simple_leases(),
    );
    let owner = host
        .start(StartRequest {
            device: DeviceSession::new("dev-a", true, true),
            role: Role::Control,
            path: AccessPath::Lan,
            presentation,
            grant: Permissions {
                viewer: Some(presentation),
                control: true,
                ..Default::default()
            },
            lock_policy: LockPolicy::DisconnectOnLock,
        })
        .unwrap()
        .attachment;
    let surface = Surface::open(&mut host, &owner, presentation).unwrap();
    let session = surface.provider.clone();
    let selection =
        Selection::new(session.generation, ApprovalScope::for_surface(&surface)).unwrap();
    let binding = Binding::new(session.generation, selection, [3; 16]).unwrap();

    let (to_worker, from_host) = mpsc::channel();
    let (to_host, from_worker) = mpsc::channel();
    let crash = crashed.clone();
    let worker = std::thread::spawn(move || {
        let mut worker = Worker::new(Duplex(to_host, from_host), binding, source).unwrap();
        while !crash.load(Ordering::SeqCst) && worker.pump().is_ok() {
            std::thread::sleep(Duration::from_micros(100));
        }
    });
    let mut leases = Leases::default();
    let port = Duplex(to_worker, from_worker);
    let lease = leases.reserve(&owner, None).unwrap();
    let mut feed = connect(lease, port, binding, &session, surface).unwrap();
    let mut receiver = feed.subscribe(&mut host, &owner).unwrap();
    while !feed.advance(&mut host, 6000).unwrap() {}
    assert!(
        feed.deliver(&mut host, &mut receiver, |_, _, _| true)
            .unwrap()
    );
    let (window, incarnation) = receiver.window_key();
    let request = InputRequest {
        window,
        incarnation,
        challenge: [0x33; 16],
        first_picture: 1,
    };
    let (link, invitation) = feed.bind_input(&mut host, &mut receiver, request).unwrap();
    let client = invitation
        .accept(&owner.workspace_token(), owner.generation, request)
        .unwrap();
    Live {
        host,
        feed,
        receiver,
        link,
        client,
        leases,
        worker,
    }
}

impl<S: WindowSource<Encoded = AccessUnit>> Live<S> {
    /// The device sends this event.
    pub(super) fn send(&mut self, event: Event) -> std::result::Result<Outcome, InputError> {
        let record = self.client.seal(1, event).unwrap();
        self.feed
            .dispatch_input(&mut self.host, &self.receiver, self.link, &record)
    }

    /// The worker ends with its pipe.
    pub(super) fn end(self) {
        drop((self.feed, self.leases));
        self.worker.join().unwrap();
    }
}

mod ended_window {
    use super::*;
    use crate::workstation::{
        presentation::feed::{TargetPin, input::Endpoint},
        provider::CoordinatorPhase,
    };

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Found {
        Capturing,
        CheckingInput,
        BeforeInput,
        AfterInput,
        RefusingInput,
        ClosingInput,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Release {
        Confirmed,
        Failed,
        WorkerCrashed,
    }

    #[derive(Clone)]
    struct Window {
        gone: Arc<AtomicBool>,
        /// Where the window ends by itself, after the worker's first check of a request.
        ends: Option<Found>,
        release: Release,
    }
    impl Window {
        fn end_if(&self, found: Found) {
            self.gone
                .fetch_or(self.ends == Some(found), Ordering::SeqCst);
        }
    }
    impl Endpoint for Window {
        fn recheck_input(&mut self) -> Result<bool> {
            Ok(true)
        }
        fn deliver(&mut self, _: Event) -> Result<bool> {
            self.end_if(Found::AfterInput);
            self.end_if(Found::RefusingInput);
            Ok(self.ends != Some(Found::RefusingInput))
        }
        fn close(self: Box<Self>) -> Result<()> {
            self.end_if(Found::ClosingInput);
            require(self.release != Release::Failed)
        }
    }
    impl WindowSource for Window {
        type Image = ();
        type Encoded = Vec<u8>;
        fn stream_format(&self) -> Result<super::super::super::feed::StreamFormat> {
            Ok(counting_stream(false))
        }
        fn recheck(&mut self) -> Result<()> {
            require(!self.gone.load(Ordering::SeqCst))
        }
        fn observe_and_pin_target(&mut self, _: InputTarget) -> Result<Option<TargetPin>> {
            Ok(Some(Box::new(|_| true)))
        }
        fn open_input(&mut self) -> Result<Option<Box<dyn Endpoint>>> {
            Ok(Some(Box::new(self.clone())))
        }
        fn acquire(&mut self) -> Result<Option<(Instant, ())>> {
            Ok(Some((Instant::now(), ())))
        }
        fn encode(&mut self, (): (), _: bool, _: u32) -> Result<Output<Vec<u8>>> {
            Ok(Output::Whole {
                data: vec![0, 0, 0, 1, 0x65],
                independent: true,
            })
        }
        fn poll(&mut self) -> Result<Output<Vec<u8>>> {
            unreachable!()
        }
    }

    #[test]
    fn keeps_the_session_only_if_the_worker_confirmed_the_input_release() {
        for found in [
            Found::Capturing,
            Found::CheckingInput,
            Found::BeforeInput,
            Found::AfterInput,
            Found::RefusingInput,
            Found::ClosingInput,
        ] {
            for release in [Release::Confirmed, Release::Failed, Release::WorkerCrashed] {
                let case = format!("{found:?}, {release:?}");
                let ends_itself = matches!(
                    found,
                    Found::AfterInput | Found::RefusingInput | Found::ClosingInput
                );
                let window = Window {
                    gone: Arc::default(),
                    ends: (ends_itself && release != Release::WorkerCrashed).then_some(found),
                    release,
                };
                let gone = window.gone.clone();
                let crashed = Arc::new(AtomicBool::new(false));
                let mut live = live(window, &crashed);

                match release {
                    Release::WorkerCrashed => crashed.store(true, Ordering::SeqCst),
                    _ => gone.store(!ends_itself, Ordering::SeqCst),
                }
                let confirmed = release == Release::Confirmed;
                match found {
                    Found::Capturing => {
                        while live.feed.advance(&mut live.host, 6000).is_ok() {}
                        let isolated = live.host.recheck_isolation();
                        assert_eq!(isolated.is_ok(), confirmed, "{case}");
                        let phase = if confirmed {
                            CoordinatorPhase::Active
                        } else {
                            CoordinatorPhase::Blocked
                        };
                        assert_eq!(live.host.phase(), phase, "{case}");
                    }
                    Found::CheckingInput => {
                        // The worker may take a moment to crash.
                        let input = live.host.window_input.as_ref().unwrap();
                        let checked = loop {
                            match input.recheck(live.link) {
                                Ok(true) => std::thread::yield_now(),
                                checked => break checked,
                            }
                        };
                        assert_eq!(checked.is_ok(), confirmed, "{case}");
                    }
                    Found::ClosingInput => {
                        while release == Release::WorkerCrashed && !live.worker.is_finished() {
                            std::thread::yield_now();
                        }
                        let closed = live.host.release_window_input();
                        assert_eq!(closed.is_ok(), confirmed, "{case}");
                    }
                    Found::BeforeInput | Found::AfterInput | Found::RefusingInput => {
                        let event = Event::Key {
                            code: 4,
                            down: true,
                        };
                        let result = loop {
                            match live.send(event) {
                                Ok(_) => std::thread::yield_now(),
                                Err(error) => break error,
                            }
                        };
                        let expected = if confirmed {
                            InputError::Stale
                        } else {
                            InputError::Unavailable
                        };
                        assert_eq!(result, expected, "{case}");
                    }
                }
                if confirmed {
                    assert!(live.host.release_window_input().is_ok(), "{case}");
                    assert!(live.host.recheck_isolation().is_ok(), "{case}");
                    assert_eq!(live.host.phase(), CoordinatorPhase::Active, "{case}");
                }
                live.end();
            }
        }
    }
}

/// Both ends of the pipe on one thread: the worker answers as soon as the host has asked.
#[derive(Default, Clone)]
struct Wire(Rc<RefCell<[std::collections::VecDeque<Vec<u8>>; 2]>>);
impl Port for Wire {
    fn try_send(&mut self, data: &[u8]) -> Result<bool> {
        self.0.borrow_mut()[1].push_back(data.to_owned());
        Ok(true)
    }
    fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.borrow_mut()[0].pop_front())
    }
}

struct Answering {
    worker: Worker<Wire, Sounding>,
    wire: Wire,
}
impl Port for Answering {
    fn try_send(&mut self, data: &[u8]) -> Result<bool> {
        self.wire.0.borrow_mut()[0].push_back(data.to_owned());
        self.worker.pump()
    }
    fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        let reply = self.wire.0.borrow_mut()[1].pop_front();
        reply.map(Some).ok_or(ProviderError::Unavailable)
    }
}

#[derive(Default)]
struct Sound {
    ready: Vec<audio::Packet>,
    checks: usize,
}

struct Sounding(Rc<RefCell<Sound>>);
impl WindowSource for Sounding {
    type Image = ();
    type Encoded = Vec<u8>;
    fn stream_format(&self) -> Result<super::super::feed::StreamFormat> {
        Ok(counting_stream(false))
    }
    fn recheck(&mut self) -> Result<()> {
        self.0.borrow_mut().checks += 1;
        Ok(())
    }
    fn game_audio(&mut self, _: audio::Format) -> Result<Vec<audio::Packet>> {
        Ok(std::mem::take(&mut self.0.borrow_mut().ready))
    }
    fn acquire(&mut self) -> Result<Option<(Instant, ())>> {
        Ok(Some((Instant::now(), ())))
    }
    fn encode(&mut self, _: (), _: bool, _: u32) -> Result<Output<Vec<u8>>> {
        Ok(Output::Whole {
            independent: true,
            data: vec![1],
        })
    }
    fn poll(&mut self) -> Result<Output<Vec<u8>>> {
        Err(ProviderError::Unavailable)
    }
}

/// A game's window that has shown its first picture.
fn sounding() -> (Exchange<Answering>, Rc<RefCell<Sound>>) {
    let wire = Wire::default();
    let selection = Selection::new(5, ApprovalScope([9; 16])).unwrap();
    let binding = Binding::new(
        5,
        selection.for_application(42.try_into().unwrap()),
        [64; 16],
    )
    .unwrap();
    let sound = Rc::<RefCell<Sound>>::default();
    let worker = Worker::new(wire.clone(), binding, Sounding(sound.clone())).unwrap();
    let mut host = Exchange {
        port: Answering { worker, wire },
        key: binding.key(),
        sequence: 0,
        pending: None,
        captured: None,
        windows_updates: None,
        last_picture: None,
        next: NextPicture::None,
        input_checked: false,
        released: Arc::default(),
    };
    host.call(Request::Describe {}, Instant::now() + WAIT)
        .unwrap();
    let (_, image) = host.acquire().unwrap().unwrap();
    assert!(matches!(
        host.encode(image, true, 6000).unwrap(),
        Output::Whole { .. }
    ));
    (host, sound)
}

fn opus(format: audio::Format, length: usize, mark: u8) -> audio::Packet {
    let mut bytes = vec![mark; length];
    bytes[0] = 0x88;
    let captured = Instant::now() - Duration::from_millis(40 - u64::from(mark));
    format.packet(captured, bytes).unwrap()
}

/// The pictures wait while the worker answers. It once took a question for every packet.
#[test]
fn one_answer_brings_all_the_sound_that_is_ready_in_order() {
    let format = audio::Format::new(5, false).unwrap();
    let (mut host, sound) = sounding();
    let lengths: Vec<_> = (0..sound::KEPT).map(|i| audio::MAX_BYTES - i).collect();
    sound.borrow_mut().ready = lengths
        .iter()
        .zip(0..)
        .map(|(&length, mark)| opus(format, length, mark))
        .collect();
    let first = sound.borrow_mut().ready.remove(0);
    let first = first.after(Duration::from_millis(700));
    sound.borrow_mut().ready.insert(0, first);
    let (asked, checked) = (host.sequence, sound.borrow().checks);

    let got = host.game_audio(format).unwrap();
    assert_eq!(host.sequence, asked + 1, "one question");
    assert_eq!(sound.borrow().checks, checked + 2, "one check on each side");
    assert!(host.port.wire.0.borrow().iter().all(|way| way.is_empty()));
    assert_eq!(got.len(), lengths.len());
    for ((packet, length), mark) in got.iter().zip(lengths).zip(0..) {
        assert_eq!(packet.bytes.len(), length);
        assert!(packet.bytes[1..].iter().all(|&byte| byte == mark));
        // Never younger than it is: the way here counts as well.
        assert!(packet.captured.elapsed() >= Duration::from_millis(40 - u64::from(mark)));
        let skipped = if mark == 0 { 700 } else { 0 };
        assert_eq!(packet.skipped, Duration::from_millis(skipped));
    }
    assert!(got.windows(2).all(|two| two[0].captured < two[1].captured));
    assert!(host.game_audio(format).unwrap().is_empty());
}

#[test]
fn a_worker_that_sends_more_sound_than_fits_or_another_kind_is_refused() {
    let short = audio::Format::new(5, false).unwrap();
    let (mut host, sound) = sounding();
    sound.borrow_mut().ready = (0..=sound::KEPT as u8)
        .map(|mark| opus(short, 9, mark))
        .collect();
    assert!(host.game_audio(short).is_err(), "too many");

    let (mut host, sound) = sounding();
    sound.borrow_mut().ready = vec![opus(short, 9, 1)];
    let long = audio::Format::new(20, false).unwrap();
    assert!(host.game_audio(long).is_err(), "another length");

    struct Canned(std::collections::VecDeque<Vec<u8>>);
    impl Port for Canned {
        fn try_send(&mut self, _: &[u8]) -> Result<bool> {
            Ok(true)
        }
        fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
            self.0
                .pop_front()
                .map(Some)
                .ok_or(ProviderError::Unavailable)
        }
    }
    let key = [3; 16];
    let answer = |lengths: &[u16]| {
        let reply = Reply::GameAudio {
            image: 7,
            packets: lengths.iter().map(|&n| SoundPacket(n, 0, 0)).collect(),
            news: None,
        };
        let mut messages = std::collections::VecDeque::from([encode(key, 1, reply).unwrap()]);
        let bytes = vec![0x88; lengths.iter().copied().map(usize::from).sum()];
        if !bytes.is_empty() {
            fragments::send(key, 1, &bytes, |part| {
                messages.push_back(part.to_owned());
                Ok(())
            })
            .unwrap();
        }
        let mut host = Exchange {
            port: Canned(messages),
            key,
            sequence: 0,
            pending: None,
            captured: None,
            windows_updates: None,
            last_picture: Some(7),
            next: NextPicture::None,
            input_checked: false,
            released: Arc::default(),
        };
        host.game_audio(short).map(|packets| packets.len())
    };
    assert_eq!(answer(&[2, audio::MAX_BYTES as u16]).unwrap(), 2);
    assert_eq!(answer(&[]).unwrap(), 0);
    for lengths in [
        &[0][..],
        &[9, 0],
        &[1, 9],
        &[audio::MAX_BYTES as u16 + 1],
        &[9; sound::KEPT + 1],
    ] {
        assert!(answer(lengths).is_err(), "{lengths:?}");
    }
}

#[test]
fn the_fullest_sound_answer_fits_into_one_message() {
    use crate::workstation::supervisor::{RefusalReason, RefusalStep};
    let refusal = Refusal {
        status: Some(i32::MIN),
        ..RefusalReason::Application.at(RefusalStep::FeedSoundOpen)
    };
    let news = sound::News::Failed {
        ms: u32::MAX,
        refusal,
    };
    let reply = Reply::GameAudio {
        image: u64::MAX,
        packets: vec![SoundPacket(audio::MAX_BYTES as u16, u64::MAX, u64::MAX); sound::KEPT],
        news: Some(news),
    };
    encode([255; 16], u64::MAX, reply).unwrap();
}
