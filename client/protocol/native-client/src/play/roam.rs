//! Route hints and the silence timer race on the existing Play task. Only
//! that task can rebind the endpoint or decide to replace the attachment.
mod window;
use super::*;
use nightjar_engine::{
    control::ControlEvent,
    session::{
        NetworkChange, NetworkHint, RoamingConfig, net, now_us,
        roam_types::{RoamEvent, RoamTrigger, stays_on},
    },
};
use std::{net::IpAddr, time::Instant};
use tokio::sync::Notify;
pub(super) use window::Route;

#[derive(Default)]
pub(super) struct Watch {
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Default)]
struct State {
    config: RoamingConfig,
    held: bool,
    until: Option<Instant>,
    target: Option<SocketAddr>,
    approved: Option<SocketAddr>,
}

impl State {
    fn allowed(&self, local: SocketAddr, route: SocketAddr) -> bool {
        !self.held
            && self.config.enabled
            && (stays_on(local, route)
                || !self.config.platform_hints
                || self.until.is_some_and(|until| Instant::now() < until))
    }
}

impl Play {
    pub fn roaming(&self, config: RoamingConfig) {
        self.live.roam.state.lock().unwrap().config = config;
    }

    pub fn network_changed(&self, hint: NetworkHint) -> NetworkChange {
        let active = self.live.current();
        let route = net::local_address_toward(active.connection.remote_address());
        let local = active.sockets.local();
        let watch = &self.live.roam;
        let mut state = watch.state.lock().unwrap();
        state.approved = None;
        state.held = hint.metered && !state.config.metered;
        if state.held || !state.config.enabled {
            state.target = None;
            state.until = None;
            watch.changed.notify_one();
            drop(state);
            if hint.metered {
                self.live.event(RoamEvent::Held);
            }
            return NetworkChange::standing(local, route);
        }
        let window = if route.is_ok() {
            5000
        } else {
            nightjar_policy::roaming::MAX_REARM_TOTAL_MS
        };
        state.until = Some(Instant::now() + Duration::from_millis(window));
        if let Ok(route) = route
            && !stays_on(local, route)
        {
            state.target = Some(route);
            watch.changed.notify_one();
            return NetworkChange::Roamed;
        }
        NetworkChange::CarriesOn
    }

    /// The same explicit rebind used by the CLI and the loopback fixture.
    pub fn roam_to(&self, ip: Option<IpAddr>) -> io::Result<()> {
        let watch = &self.live.roam;
        let mut state = watch.state.lock().unwrap();
        if !state.config.enabled || state.held {
            return Err(io::ErrorKind::Unsupported.into());
        }
        state.target = Some(SocketAddr::new(
            ip.unwrap_or_else(|| self.live.current().sockets.local().ip()),
            0,
        ));
        watch.changed.notify_one();
        Ok(())
    }
}

impl Live {
    fn event(&self, event: RoamEvent) {
        if let Some(session) = self.listener() {
            session.listener.control_event(ControlEvent::Roam(event));
        }
    }
}

impl Watch {
    // A hint can wake us just before another one replaces the target.
    // Once we have taken that target, its pending wake is harmless.
    async fn superseded(&self) {
        loop {
            self.changed.notified().await;
            let state = self.state.lock().unwrap();
            if state.target.is_some() || state.held || !state.config.enabled {
                return;
            }
        }
    }

    pub(super) async fn monitor(
        &self,
        live: &Live,
        endpoint: &Endpoint,
        connection: &Connection,
        sockets: &Sockets,
        paused: watch::Receiver<bool>,
    ) -> Option<i32> {
        let remote = connection.remote_address();
        let mut poll = Instant::now();
        let mut since = now_us();
        let mut parked = since;
        let mut retry = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = self.changed.notified() => {}
                _ = tick.tick() => {}
            }
            if live.listener().is_none() {
                since = now_us();
                continue;
            }
            let now = now_us();
            let local = sockets.local();
            let requested = self.state.lock().unwrap().target.take();
            if microphone::only(&live.current().answer.plan) {
                // Voice has no playback worker. Keep the same authenticated
                // heartbeat even while muted or in the background.
                let _ = sockets.clock_probe(now, None);
                let rest = sockets.rest.lock().unwrap();
                for mut d in rest.try_iter().take(32) {
                    sockets
                        .receive
                        .lock()
                        .unwrap()
                        .open(&mut d.bytes[..d.size], d.at);
                }
            }
            let (last, picture) = {
                let receive = sockets.receive.lock().unwrap();
                if receive.collision {
                    connection.close(close::AGAIN);
                    return None;
                }
                (receive.last_us.max(since), receive.picture_us)
            };
            // Leave room for two round trips before the host releases
            // held input at one second without authenticated traffic.
            // A NAT can forget just the picture port. Check once after
            // an active picture feed stops, never during a deliberate pause.
            if *paused.borrow() {
                parked = now;
            }
            let picture_stalled =
                picture > since.max(parked) && now.saturating_sub(picture) >= 900_000;
            let quiet = now.saturating_sub(last) >= 650_000 || picture_stalled;
            if requested.is_none() && Instant::now() < retry {
                continue;
            }
            if requested.is_none() && !quiet && Instant::now() < poll {
                continue;
            }
            poll = Instant::now() + Duration::from_secs(1);
            let route = requested.or_else(|| net::local_address_toward(remote).ok());
            let mut trigger = RoamTrigger::NetworkChanged;
            let target = match route {
                Some(r) if requested.is_some() || !stays_on(local, r) => r,
                Some(r) if quiet => {
                    trigger = RoamTrigger::HostSilent;
                    r
                }
                _ if now
                    .saturating_sub(last.max(sockets.route.last_ack.load(Ordering::Acquire)))
                    >= 4_000_000 =>
                {
                    return None;
                }
                _ => continue,
            };
            let allowed = {
                let mut state = self.state.lock().unwrap();
                let allowed = !state.held && (requested.is_some() || state.allowed(local, target));
                if allowed {
                    state.approved = Some(target);
                    if !stays_on(local, target) {
                        state.until = None;
                    }
                }
                allowed
            };
            if !allowed {
                if now.saturating_sub(last.max(sockets.route.last_ack.load(Ordering::Acquire)))
                    >= 4_000_000
                {
                    return Some(error::DISCONNECTED);
                }
                continue;
            }
            let started = Instant::now();
            sockets.route.start(quiet);
            live.event(RoamEvent::Started { trigger });
            let moved = tokio::select! {
                biased;
                _=self.superseded()=> false,
                result=timeout(Duration::from_secs(3), sockets.migrate(endpoint, remote, target))=>matches!(result, Ok(Ok(()))),
            };
            let old_heard = sockets.receive.lock().unwrap().last_us > now;
            let restored = !moved && old_heard && sockets.restore(endpoint, remote).is_ok();
            if moved || restored {
                sockets.route.finish();
                live.input.wake();
            }
            let elapsed = started.elapsed();
            if moved {
                if let Some(session) = live.listener()
                    && !stays_on(local, target)
                {
                    session.packet_route_changed();
                }
                live.event(RoamEvent::Roamed { elapsed });
                since = now_us();
            } else if restored {
                live.event(RoamEvent::Unneeded { elapsed });
                retry = Instant::now() + Duration::from_secs(2);
            } else if self.state.lock().unwrap().target.is_none() {
                live.event(RoamEvent::Failed {
                    elapsed,
                    rejected: Default::default(),
                });
                return None;
            }
        }
    }

    pub(super) async fn recover(
        &self,
        dial: &Dial,
        old: &Active,
        plan: &Plan,
    ) -> Result<Open, Failure> {
        let start = Instant::now();
        let local = old.sockets.local();
        let remote = old.connection.remote_address();
        while start.elapsed() < Duration::from_millis(nightjar_policy::recovery::WINDOW_MS) {
            let route = net::local_address_toward(remote);
            if let Ok(route) = route {
                {
                    let state = self.state.lock().unwrap();
                    if state.held
                        || !stays_on(local, route)
                            && !state.allowed(local, route)
                            && !state
                                .approved
                                .is_some_and(|approved| stays_on(approved, route))
                    {
                        return Err(Failure::Offline);
                    }
                }
                let dialed = tokio::select! {
                    biased;
                    _=self.changed.notified()=>continue,
                    result=dial.connect(plan)=>result,
                };
                match dialed {
                    Err(Failure::Offline) => {}
                    result => return result,
                }
            }
            tokio::select! {
                _=tokio::time::sleep(Duration::from_millis(500))=>{},
                _=self.changed.notified()=>{},
            }
        }
        Err(Failure::Offline)
    }
}
