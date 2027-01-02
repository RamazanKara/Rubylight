//! Native Play uses the same input worker, admission and injector. Keep the
//! peer on this thread, including its non-Send platform handles.
use super::super::*;
use super::{input as dispatch, peer::ControlPeer};
use butterpollo_input_policy::input::Input;

type Switches = std::sync::mpsc::SyncSender<(Arc<Session>, u8)>;

#[derive(Default)]
pub(super) struct Peers {
    peers: Vec<(ControlPeer, Arc<dyn native::Sink>)>,
    snapshot: Vec<Arc<dyn native::Sink>>,
}

impl Peers {
    pub fn clear(&mut self, h: &Shared) {
        self.remove_from(h, 0);
    }
    fn remove_from(&mut self, h: &Shared, start: usize) {
        for (mut peer, sink) in self.peers.drain(start..) {
            sink.stop_input();
            crate::dsu::forget(&peer.id);
            if !peer.input_released {
                dispatch::release_input(h, &mut peer, true);
            }
        }
    }
    pub fn contains(&self, id: &str) -> bool {
        self.peers.iter().any(|(p, _)| p.id == id)
    }
    pub fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }
    pub fn due(&self, at: Instant) -> Instant {
        self.peers
            .iter()
            .flat_map(|(p, _)| {
                [
                    p.injector.as_ref().and_then(Injector::next_due),
                    p.pads_wait.retry_at(),
                    p.couch.next_due(),
                    p.session.as_ref().and_then(|s| s.client_cursor.next_due()),
                ]
            })
            .flatten()
            .fold(at, Instant::min)
    }
    pub fn poll(
        &mut self,
        h: &Shared,
        m: &Media,
        menus: &mut crate::couch_menu::Workers,
        switches: &Switches,
        refresh: bool,
    ) {
        // Never hold the media table across permission checks, sending or injection.
        self.snapshot
            .extend(m.native.lock().unwrap().values().cloned());
        let mut n = 0;
        for sink in self.snapshot.drain(..) {
            let Some(s) = sink.input_session().filter(|s| !s.stopping()) else {
                continue;
            };
            if let Some(i) = self.peers[n..].iter().position(|(p, _)| {
                p.session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(session, &s))
            }) {
                self.peers.swap(n, n + i);
            } else {
                let mut peer = ControlPeer::new(
                    h,
                    &s.launch,
                    PeerID(usize::MAX),
                    Some(s.clone()),
                    &m.control_seqs,
                );
                peer.inputs.reserve(128);
                self.peers.insert(n, (peer, sink.clone()));
            }
            let p = &mut self.peers[n].0;
            n += 1;
            dispatch::follow_guest_access(h, p);
            if let Some(kind) = h.device_guests.take_release(&s) {
                dispatch::apply_guest_release(p, kind);
            }
            let mut desk = InputDesk {
                h,
                p,
                s: &s,
                menus,
                switches,
                wake: &m.control_wake,
                refresh,
            };
            sink.input(&mut desk);
        }
        self.remove_from(h, n);
    }
}

/// A single pass on the input thread. A queued event cannot outlive this
/// session, and revoke discards controller setup still awaiting a driver.
pub struct InputDesk<'a> {
    h: &'a Shared,
    p: &'a mut ControlPeer,
    s: &'a Arc<Session>,
    menus: &'a mut crate::couch_menu::Workers,
    switches: &'a Switches,
    wake: &'a Arc<UdpSocket>,
    refresh: bool,
}

impl InputDesk<'_> {
    pub fn release(&mut self) {
        self.p.inputs.clear();
        self.p.pads_wait.held.clear();
        self.p.couch = Default::default();
        crate::dsu::forget(&self.p.id);
        dispatch::release_input(self.h, self.p, true);
    }
    pub fn release_focus(&mut self) {
        dispatch::apply_guest_release(self.p, crate::multiclient::ReleaseKind::KeyboardMouse);
    }
    pub fn allowed(&self, event: &Input, rights: u32) -> bool {
        let required = required_permission(event);
        let launch = &self.s.launch;
        !self.s.stopping()
            && !launch.sound_only()
            && !launch.isolated
            && launch.role != Role::RemoteMonitor
            && (launch.nucleus.is_none() || required == input::CONTROLLER_PERMISSION)
            && rights & required == required
            && launch.client.allows(required)
            && self.h.device_guests.admits(self.s, required)
    }
    pub fn submit(&mut self, event: Input, rights: u32, waveforms: bool) -> bool {
        if !self.allowed(&event, rights) {
            return false;
        }
        self.p.seen = Instant::now();
        self.p.input_released = false;
        dispatch::submit(self.h, waveforms, self.p, self.s, false, event);
        true
    }
    pub fn cursor(&mut self, request: Option<&[u8]>, emit: impl FnMut(u16, &[u8]) -> bool) {
        if let Some(req) = request {
            super::cursor::handle_cursor_packet(
                self.h,
                self.wake,
                self.p,
                self.s,
                rubylight_protocol::cursor_shape::CURSOR_SHAPE_REQUEST_MESSAGE_TYPE,
                req,
            );
        }
        super::cursor::native_updates(self.wake, self.p, self.s, emit);
    }

    pub fn desktop_due(&self) -> bool {
        self.refresh
            || self.p.launch_curtain.due(self.h)
            || super::guests::due(self.h, self.p)
            || self
                .s
                .client_cursor
                .next_due()
                .is_some_and(|at| at <= Instant::now())
    }
    pub fn launch_curtain(&mut self, mut emit: impl FnMut(&[u8]) -> bool) {
        super::launch_curtain::poll(self.h, self.p, self.s, |_, frame| emit(frame));
    }
    pub fn running_game(&mut self, mut emit: impl FnMut(&[u8]) -> bool) {
        super::running_game::poll(self.h, self.p, self.s, |_, payload| emit(payload));
    }
    pub fn guests_changed(&mut self, mut emit: impl FnMut(&[u8]) -> bool) {
        super::guests::poll(self.h, self.p, |_, payload| emit(payload));
    }
    pub fn pause_clipboard(&mut self) {
        self.p.clipboard_sync.pause();
    }

    pub fn clipboard(&mut self, rights: u32, packet: Option<&[u8]>, mut emit: impl FnMut(Vec<u8>)) {
        let p = &mut *self.p;
        let s = self.s;
        let access = s.launch.options.extensions.clipboard_sync
            && s.launch.guest().is_none()
            && self.h.device_guests.full_access(s);
        let allowed = if access {
            p.config(self.h, s)
                .map(|config| clipboard_sync::allowed(&config, &s.launch).live(rights))
                .unwrap_or_default()
        } else {
            Default::default()
        };
        if let Some(packet) = packet {
            p.clipboard_sync.receive(s, packet, allowed, self.wake);
        }
        p.clipboard_sync.refresh(allowed);
        for _ in 0..4 {
            if !p.clipboard_sync.queued() {
                break;
            }
            let Some(frame) = p.clipboard_sync.take(Instant::now(), || allowed.read) else {
                break;
            };
            emit(frame);
        }
    }

    pub fn feedback(&mut self, mut emit: impl FnMut(u16, &[u8])) {
        let p = &mut *self.p;
        let s = self.s;
        let suspended = super::haptics::game_suspended(self.h, s);
        if suspended && !p.was_suspended {
            dispatch::release_input(self.h, p, true);
        }
        let sends = super::haptics::collect(self.h, p, s, true, suspended, true);
        for (kind, data) in sends.messages {
            emit(kind, &data);
        }
        for (kind, data) in sends.waveforms {
            emit(kind, &data);
            if kind == rubylight_wire::haptics::PACKET_TYPE
                && let Some((id, _, samples)) = rubylight_wire::haptics::parse_pcm(&data)
            {
                p.rumble.note_waveform(id, samples, "waveform sent");
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(f) = self.h.reconnect_fixture() {
            for (kind, data) in f.pad_feedback.lock().unwrap().drain(..) {
                emit(kind, &data)
            }
        }
        if let Some(i) = &p.injector {
            let allowed = !suspended && i.feedback_allowed(rubylight_wire::haptics::PACKET_TYPE);
            p.audio_haptics.follow(
                self.h.config_version.load(Ordering::Acquire),
                &s.launch.warnings,
                || effective_config(self.h, &s.launch),
            );
            for payload in p.audio_haptics.generate(
                allowed,
                &s.audio_haptics,
                &mut p.controller_pcm,
                Instant::now(),
            ) {
                emit(rubylight_wire::haptics::PACKET_TYPE, &payload)
            }
        }
    }
    pub fn finish(
        &mut self,
        received: Option<Instant>,
        allowed: impl FnOnce() -> Option<u32>,
    ) -> bool {
        let p = &mut *self.p;
        if !dispatch::ensure_input_ready(self.h, self.wake, p, self.s) {
            return allowed().is_some();
        }
        super::event_loop::follow_couch_menu(self.h, self.wake, p, self.s);
        dispatch::follow_session(self.h, p, self.s);
        if let Some(kind) = self.h.device_guests.take_release(self.s) {
            dispatch::apply_guest_release(p, kind);
        }
        // The driver may have taken time to attach. Check current rights
        // here too, including on reports retained during controller setup.
        let Some(rights) = allowed().filter(|_| !self.s.stopping()) else {
            return false;
        };
        p.inputs.retain(|event| {
            let permission = required_permission(event);
            rights & permission == permission
                && self.s.launch.client.allows(permission)
                && self.h.device_guests.admits(self.s, permission)
        });
        dispatch::apply_input(self.h, p, self.s, self.menus, self.switches, received);
        if let Some(i) = &mut p.injector {
            let _ = if super::haptics::game_suspended(self.h, self.s) {
                i.flush_suspended()
            } else if self.refresh {
                i.refresh()
            } else {
                i.flush_virtual_left_release().and_then(|()| i.due())
            };
        }
        true
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Media {
    /// A loopback Media has no socket workers. Run exactly the control
    /// worker's native-input pass, with recording injection required.
    pub fn recorded_input<'a>(&'a self, h: &'a Shared) -> impl FnMut() + 'a {
        let mut peers = Peers::default();
        let mut menus = Default::default();
        let (switches, _) = std::sync::mpsc::sync_channel(1);
        move || {
            assert!(
                h.reconnect_fixture()
                    .is_some_and(|f| f.record_inputs.load(Ordering::Acquire))
            );
            peers.poll(h, self, &mut menus, &switches, true)
        }
    }
}

#[test]
fn native_input_permission_changes_after_controller_setup() {
    use crate::stream::reconnect_harness::Fixture as Seen;
    let f = crate::state::test_support::Fixture::new();
    let seen = Arc::new(Seen {
        record_inputs: AtomicBool::new(true),
        ..Default::default()
    });
    f.host.set_reconnect_fixture(seen.clone());
    let session = f.session(f.client(u32::MAX), Role::Stream);
    let media = Media::loopback().unwrap();
    let mut peer = ControlPeer::new(
        &f.host,
        &session.launch,
        PeerID(0),
        Some(session.clone()),
        &media.control_seqs,
    );
    let (switches, _) = std::sync::mpsc::sync_channel(1);
    let mut desk = InputDesk {
        h: &f.host,
        s: &session,
        p: &mut peer,
        menus: &mut Default::default(),
        switches: &switches,
        wake: &media.control_wake,
        refresh: true,
    };
    let now = Instant::now();
    desk.p.pads_wait.failed(now);
    let pad = Input::Controller {
        id: 0,
        active: 1,
        buttons: 1,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [1; 4],
    };
    assert!(desk.submit(pad, u32::MAX, false));
    assert!(desk.finish(None, || Some(u32::MAX)));
    assert_eq!(desk.p.pads_wait.held.len(), 1);
    let held = desk
        .p
        .pads_wait
        .retry(now + Duration::from_secs(60), || Ok(()))
        .unwrap();
    desk.p.inputs.extend(held);
    assert!(desk.submit(
        Input::MouseButton {
            button: 1,
            down: true
        },
        u32::MAX,
        false
    ));
    assert!(desk.finish(None, || Some(0)));
    assert!(seen.forwarded_inputs.lock().unwrap().is_empty());
    assert!(desk.submit(
        Input::MouseButton {
            button: 1,
            down: true
        },
        u32::MAX,
        false
    ));
    assert!(!desk.finish(None, || None));
    desk.release();
    assert!(seen.forwarded_inputs.lock().unwrap().is_empty());
    assert!(desk.p.inputs.is_empty() && desk.p.pads_wait.held.is_empty());
    assert_eq!(seen.input_releases.load(Ordering::Acquire), 1);
}
