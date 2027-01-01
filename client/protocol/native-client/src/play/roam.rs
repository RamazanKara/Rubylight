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
pub use window::Route;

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
    probing: Option<SocketAddr>,
    return_to_old: bool,
    approved: [Option<SocketAddr>; 2],
    recovering: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interrupt {
    Superseded,
    ReturnToOld,
    HeldOrDisabled,
}

impl State {
    fn approve(&mut self, route: SocketAddr) {
        self.approved[usize::from(route.is_ipv6())] = Some(route);
    }

    fn is_approved(&self, route: SocketAddr) -> bool {
        self.approved[usize::from(route.is_ipv6())]
            .is_some_and(|approved| stays_on(approved, route))
    }

    fn allowed_at(&self, local: SocketAddr, route: SocketAddr, now: Instant) -> bool {
        !self.held
            && self.config.enabled
            && (stays_on(local, route)
                || !self.config.platform_hints
                || self.until.is_some_and(|until| now < until))
    }

    fn allowed(&self, local: SocketAddr, route: SocketAddr) -> bool {
        self.allowed_at(local, route, Instant::now())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum RecoveryTargets {
    Dial(Vec<SocketAddr>),
    Wait,
    Stop,
}

fn select_recovery_targets(
    local: SocketAddr,
    candidates: &[SocketAddr],
    mut route_of: impl FnMut(SocketAddr) -> io::Result<SocketAddr>,
    state: &mut State,
    now: Instant,
) -> RecoveryTargets {
    if state.held {
        return RecoveryTargets::Stop;
    }
    let mut routed = false;
    let mut allowed = Vec::new();
    for &candidate in candidates {
        let Ok(route) = route_of(candidate) else {
            continue;
        };
        routed = true;
        let same = stays_on(local, route);
        let permitted = same
            || state.config.enabled
                && (state.is_approved(route) || state.allowed_at(local, route, now));
        if permitted {
            if !same {
                state.approve(route);
            }
            allowed.push(candidate);
        }
    }
    if !allowed.is_empty() {
        RecoveryTargets::Dial(allowed)
    } else if routed {
        RecoveryTargets::Stop
    } else {
        RecoveryTargets::Wait
    }
}

fn roam_target(local: SocketAddr, ip: Option<IpAddr>) -> SocketAddr {
    match ip {
        Some(ip) => SocketAddr::new(ip, 0),
        None => net::with_port(local, 0),
    }
}

impl Play {
    pub fn roaming(&self, config: RoamingConfig) {
        let mut state = self.live.roam.state.lock().unwrap();
        let disabled = state.config.enabled && !config.enabled;
        state.config = config;
        if disabled {
            state.target = None;
            state.until = None;
            state.return_to_old = false;
            self.live.roam.changed.notify_one();
        }
    }

    pub fn network_changed(&self, hint: NetworkHint) -> NetworkChange {
        let active = self.live.current();
        let route = net::local_address_toward(active.connection.remote_address());
        let local = active.sockets.local();
        let watch = &self.live.roam;
        let mut state = watch.state.lock().unwrap();
        state.approved = [None, None];
        state.held = hint.metered && !state.config.metered;
        if state.held || !state.config.enabled {
            state.target = None;
            state.until = None;
            state.return_to_old = false;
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
        if let Ok(route) = route {
            if !stays_on(local, route) {
                state.return_to_old = false;
                state.target = Some(route);
                watch.changed.notify_one();
                return NetworkChange::Roamed;
            }
            if state.probing.is_some_and(|p| !stays_on(local, p)) || !active.sockets.on_old() {
                state.target = None;
                state.return_to_old = true;
                watch.changed.notify_one();
            }
        }
        if state.recovering || route.is_err() {
            watch.changed.notify_one();
        }
        NetworkChange::CarriesOn
    }

    /// The same explicit rebind used by the CLI and the loopback fixture.
    pub fn roam_to(&self, ip: Option<IpAddr>) -> io::Result<()> {
        let active = self.live.current();
        let local = active.sockets.local();
        let watch = &self.live.roam;
        let mut state = watch.state.lock().unwrap();
        if !state.config.enabled || state.held {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let target = roam_target(local, ip);
        if ip.is_some()
            && stays_on(local, target)
            && (state.probing.is_some_and(|p| !stays_on(local, p)) || !active.sockets.on_old())
        {
            state.target = None;
            state.return_to_old = true;
            watch.changed.notify_one();
            return Ok(());
        }
        state.return_to_old = false;
        state.target = Some(target);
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
    async fn superseded(&self) -> Interrupt {
        loop {
            self.changed.notified().await;
            let mut state = self.state.lock().unwrap();
            if state.held || !state.config.enabled {
                state.return_to_old = false;
                return Interrupt::HeldOrDisabled;
            }
            if state.return_to_old {
                state.return_to_old = false;
                return Interrupt::ReturnToOld;
            }
            if state.target.is_some() {
                return Interrupt::Superseded;
            }
        }
    }

    async fn wait_for_spare_cid(
        &self,
        connection: &Connection,
        sockets: &Sockets,
        want: u64,
        budget_ms: u64,
        stop_on_hold: bool,
    ) -> u64 {
        let mut spares = sockets.spare_cids(Some(connection));
        if spares >= want {
            return spares;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_millis(budget_ms);
        loop {
            spares = sockets.spare_cids(Some(connection));
            if spares >= want {
                return spares;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return spares;
            }
            let wait = (now + Duration::from_millis(15)).min(deadline);
            tokio::select! {
                biased;
                _ = self.changed.notified(), if stop_on_hold => {
                    let state = self.state.lock().unwrap();
                    if state.held || !state.config.enabled {
                        return sockets.spare_cids(Some(connection));
                    }
                }
                _ = tokio::time::sleep_until(wait) => {}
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
        let mut restore_backoff = Duration::from_secs(2);
        let mut last_picture = 0u64;
        let mut burst_started: Option<Instant> = None;
        let mut settle_until: Option<Instant> = None;
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let restore_if_probing = || -> bool {
            if sockets.on_old() {
                return true;
            }
            if sockets.restore(endpoint, Some(connection), remote).is_ok() {
                sockets.route.finish();
                live.input.wake();
                return true;
            }
            false
        };
        loop {
            if let Some(deadline) = settle_until {
                let stop_settling = {
                    let state = self.state.lock().unwrap();
                    state.held || !state.config.enabled || state.return_to_old
                };
                if stop_settling || Instant::now() >= deadline {
                    settle_until = None;
                } else {
                    tokio::select! {
                        biased;
                        _ = self.changed.notified() => {
                            if let Some(first) = burst_started {
                                let cap = first + Duration::from_millis(100);
                                let next = (Instant::now() + Duration::from_millis(30)).min(cap);
                                settle_until = Some(next);
                            }
                            continue;
                        }
                        _ = tokio::time::sleep_until(deadline.into()) => {
                            settle_until = None;
                        }
                    }
                }
            } else {
                tokio::select! {
                    biased;
                    _ = self.changed.notified() => {}
                    _ = tick.tick() => {}
                }
            }
            if live.listener().is_none() {
                if !restore_if_probing() {
                    return None;
                }
                since = now_us();
                continue;
            }
            let now = now_us();
            let local = sockets.local();
            let (requested, return_to_old) = {
                let mut state = self.state.lock().unwrap();
                let back = std::mem::take(&mut state.return_to_old);
                (state.target.take(), back)
            };
            if return_to_old && !sockets.on_old() {
                burst_started = None;
                if self
                    .wait_for_spare_cid(connection, sockets, 1, 300, false)
                    .await
                    == 0
                    || !restore_if_probing()
                {
                    return None;
                }
                live.event(RoamEvent::Unneeded {
                    elapsed: Duration::ZERO,
                });
                since = now_us();
                continue;
            }
            let mic_only = microphone::only(&live.current().answer.plan);
            if mic_only {
                // Voice has no playback worker. Keep the same authenticated
                // heartbeat even while muted or in the background.
                let _ = sockets.clock_probe(now, None);
                sockets.drain_rest();
            }
            let (last, picture) = {
                let receive = sockets.receive.lock().unwrap();
                if receive.collision {
                    connection.close(close::AGAIN);
                    return None;
                }
                (receive.last_us.max(since), receive.picture_us)
            };
            if picture > last_picture {
                last_picture = picture;
                restore_backoff = Duration::from_secs(2);
            }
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
                if !restore_if_probing() {
                    return None;
                }
                continue;
            }
            if requested.is_none() && !quiet && Instant::now() < poll {
                if !restore_if_probing() {
                    return None;
                }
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
                _ => {
                    if !restore_if_probing() {
                        return None;
                    }
                    continue;
                }
            };
            let (allowed, held) = {
                let mut state = self.state.lock().unwrap();
                let allowed = !state.held && (requested.is_some() || state.allowed(local, target));
                if allowed {
                    state.approve(target);
                    if !stays_on(local, target) {
                        state.until = None;
                    }
                }
                (allowed, state.held)
            };
            if !allowed {
                if !restore_if_probing() {
                    return None;
                }
                if now.saturating_sub(last.max(sockets.route.last_ack.load(Ordering::Acquire)))
                    >= 4_000_000
                {
                    if !held && stays_on(local, target) {
                        return None;
                    }
                    return Some(error::DISCONNECTED);
                }
                continue;
            }
            // When leaving a live path, give NEW_CONNECTION_ID a brief chance
            // to replenish spares to >= 3 so a multi-hop probe (A -> B -> C)
            // still has a fresh CID left to restore the old path without DCID reuse.
            let want = if !quiet && sockets.on_old() { 3 } else { 1 };
            let budget_ms = if want > 1 { 500 } else { 300 };
            if self
                .wait_for_spare_cid(connection, sockets, want, budget_ms, true)
                .await
                == 0
            {
                if self.state.lock().unwrap().held
                    && self
                        .wait_for_spare_cid(connection, sockets, 1, 300, false)
                        .await
                        > 0
                    && restore_if_probing()
                {
                    since = now_us();
                    continue;
                }
                // No spare QUIC CID is available; fall back to RESUME on a fresh
                // connection instead of reusing a DCID across addresses.
                return None;
            }
            struct Probing<'a>(&'a Mutex<State>);
            impl Drop for Probing<'_> {
                fn drop(&mut self) {
                    let mut state = self.0.lock().unwrap();
                    state.probing = None;
                    state.return_to_old = false;
                }
            }
            {
                let mut state = self.state.lock().unwrap();
                state.probing = Some(target);
                state.return_to_old = false;
            }
            let probing_guard = Probing(&self.state);
            let started = Instant::now();
            sockets.route.start(quiet);
            live.event(RoamEvent::Started { trigger });
            enum Outcome {
                Moved,
                Failed,
                Interrupted(Interrupt),
            }
            let mut heartbeat = tokio::time::interval(Duration::from_millis(250));
            heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let attempt = timeout(
                Duration::from_secs(3),
                sockets.migrate(endpoint, Some(connection), remote, target),
            );
            tokio::pin!(attempt);
            let outcome = loop {
                tokio::select! {
                    biased;
                    why = self.superseded() => break Outcome::Interrupted(why),
                    result = &mut attempt => break match result {
                        Ok(Ok(())) => Outcome::Moved,
                        _ => Outcome::Failed,
                    },
                    _ = heartbeat.tick(), if mic_only && !quiet => {
                        let _ = sockets.clock_probe(now_us(), None);
                        sockets.drain_rest();
                    }
                }
            };
            drop(probing_guard);
            if mic_only {
                sockets.drain_rest();
            }
            let elapsed = started.elapsed();
            match outcome {
                Outcome::Moved => {
                    burst_started = None;
                    settle_until = None;
                    sockets.route.finish();
                    live.input.wake();
                    restore_backoff = Duration::from_secs(2);
                    if let Some(session) = live.listener()
                        && !stays_on(local, target)
                    {
                        session.packet_route_changed();
                    }
                    live.event(RoamEvent::Roamed { elapsed });
                    since = now_us();
                }
                Outcome::Interrupted(Interrupt::HeldOrDisabled) => {
                    burst_started = None;
                    settle_until = None;
                    if self
                        .wait_for_spare_cid(connection, sockets, 1, 300, false)
                        .await
                        == 0
                        || !restore_if_probing()
                    {
                        return None;
                    }
                    since = now_us();
                }
                Outcome::Interrupted(Interrupt::ReturnToOld) => {
                    burst_started = None;
                    settle_until = None;
                    if self
                        .wait_for_spare_cid(connection, sockets, 1, 300, false)
                        .await
                        == 0
                        || !restore_if_probing()
                    {
                        return None;
                    }
                    live.event(RoamEvent::Unneeded { elapsed });
                    since = now_us();
                }
                Outcome::Interrupted(Interrupt::Superseded) => {
                    if self.state.lock().unwrap().target.is_none() {
                        burst_started = None;
                        settle_until = None;
                        if self
                            .wait_for_spare_cid(connection, sockets, 1, 300, false)
                            .await
                            == 0
                            || !restore_if_probing()
                        {
                            return None;
                        }
                        since = now_us();
                    } else {
                        let now_inst = Instant::now();
                        let first = *burst_started.get_or_insert(now_inst);
                        let cap = first + Duration::from_millis(100);
                        settle_until = Some((now_inst + Duration::from_millis(30)).min(cap));
                    }
                }
                Outcome::Failed => {
                    burst_started = None;
                    settle_until = None;
                    let old_heard = sockets.receive.lock().unwrap().last_us > now;
                    let restored = old_heard
                        && self
                            .wait_for_spare_cid(connection, sockets, 1, 300, false)
                            .await
                            > 0
                        && sockets.restore(endpoint, Some(connection), remote).is_ok();
                    if restored {
                        sockets.route.finish();
                        live.input.wake();
                        live.event(RoamEvent::Unneeded { elapsed });
                        since = now_us();
                        retry = Instant::now() + restore_backoff;
                        restore_backoff = (restore_backoff * 2).min(Duration::from_secs(60));
                    } else if self.state.lock().unwrap().target.is_none() {
                        live.event(RoamEvent::Failed {
                            elapsed,
                            rejected: Default::default(),
                        });
                        return None;
                    }
                }
            }
        }
    }

    pub(super) async fn recover(
        &self,
        dial: &Dial,
        old: &Active,
        plan: &Plan,
    ) -> Result<Open, Failure> {
        self.recover_with(dial, old, plan, net::local_address_toward)
            .await
    }

    async fn recover_with(
        &self,
        dial: &Dial,
        old: &Active,
        plan: &Plan,
        mut route_of: impl FnMut(SocketAddr) -> io::Result<SocketAddr>,
    ) -> Result<Open, Failure> {
        struct Recovering<'a>(&'a Mutex<State>);
        impl Drop for Recovering<'_> {
            fn drop(&mut self) {
                self.0.lock().unwrap().recovering = false;
            }
        }
        self.state.lock().unwrap().recovering = true;
        let _guard = Recovering(&self.state);
        let start = Instant::now();
        let local = old.sockets.local();
        let remote = old.connection.remote_address();
        while start.elapsed() < Duration::from_millis(nightjar_policy::recovery::WINDOW_MS) {
            let mut candidates = tokio::select! {
                biased;
                _ = self.changed.notified() => continue,
                resolved = timeout(CONNECT, addresses(&dial.peer)) => {
                    resolved.ok().and_then(Result::ok).unwrap_or_default()
                }
            };
            if !candidates.contains(&remote) {
                candidates.push(remote);
            }
            let targets = {
                let mut state = self.state.lock().unwrap();
                select_recovery_targets(
                    local,
                    &candidates,
                    &mut route_of,
                    &mut state,
                    Instant::now(),
                )
            };
            match targets {
                RecoveryTargets::Stop => return Err(Failure::Offline),
                RecoveryTargets::Dial(targets) => {
                    let dialed = tokio::select! {
                        biased;
                        _ = self.changed.notified() => continue,
                        result = dial.connect_to(plan, targets) => result,
                    };
                    match dialed {
                        Err(Failure::Offline) => {}
                        result => return result,
                    }
                }
                RecoveryTargets::Wait => {}
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(500)) => {},
                _ = self.changed.notified() => {},
            }
        }
        Err(Failure::Offline)
    }
}

#[tokio::test]
async fn review_m3_android_platform_hints_keeps_60s_recovery() {
    use nightjar_engine::http::{
        HostClient,
        identity::tests::{fixture, fixture_host},
    };
    use rubylight_native::{
        server_config,
        wire::{
            self,
            hello::{ClientHello, HostHello},
            stream,
        },
    };
    use rubylight_native_api::stream::{Answer, Attachment, Plan, Tracks};
    use rustls::{RootCertStore, server::WebPkiClientVerifier};

    fn make_server_cfg() -> rubylight_native::quinn::ServerConfig {
        let host = fixture_host();
        let client = fixture();
        let mut roots = RootCertStore::empty();
        roots.add(identity(&client).certificate).unwrap();
        let verifier = WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            Arc::new(rustls::crypto::ring::default_provider()),
        )
        .build()
        .unwrap();
        server_config(identity(&host), verifier).unwrap()
    }
    let host = fixture_host();
    let client = fixture();
    let (server_udp, port) = loop {
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = udp.local_addr().unwrap().port();
        if port <= u16::MAX - 5 {
            break (udp, port);
        }
    };
    let remote = SocketAddr::from(([127, 0, 0, 1], port));
    let server = endpoint(server_udp, Some(make_server_cfg()), Arc::new(())).unwrap();

    // Establish an initial connection from 127.0.0.2 so local_address_toward(127.0.0.1)
    // is a different local IP (127.0.0.1), triggering the !stays_on platform_hints path.
    let old_udp = UdpSocket::bind("127.0.0.2:0").unwrap();
    old_udp.set_nonblocking(true).unwrap();
    let old_ep = endpoint(old_udp.try_clone().unwrap(), None, Arc::new(())).unwrap();
    let client_cfg = client_config(
        identity(&client),
        Some(host.certificate_der()),
        rubylight_wire::aead_media::current_target_prefers_chacha20(),
    )
    .unwrap();
    let connecting = old_ep
        .connect_with(client_cfg, remote, "127.0.0.1")
        .unwrap();
    let (old_conn_res, server_conn) = tokio::join!(connecting, async {
        server.accept().await.unwrap().await.unwrap()
    });
    let old_conn = Connection::new(old_conn_res.unwrap()).unwrap();
    drop(server_conn);
    server.close(0u32.into(), b"");
    server.wait_idle().await;
    drop(server);

    let sockets = Sockets::for_test(old_udp, remote);
    let plan = Plan {
        microphone: true,
        ..Default::default()
    };
    let old = Active::new(
        old_conn,
        sockets,
        Answer {
            plan: plan.clone(),
            attachment: Attachment {
                run: [1; 16],
                session: 1,
                id: 1,
                owner_revision: 1,
            },
            tracks: Tracks::default(),
            ..Default::default()
        },
    );
    let pc = HostClient::new("127.0.0.1", port + 5, Arc::new(client))
        .unwrap()
        .with_https_port(port);
    pc.pin_server_certificate_der(Some(host.certificate_der().to_vec()));
    let dial = Dial {
        peer: Arc::new(pc.page_peer().unwrap()),
        device: identity(pc.identity().unwrap()),
    };

    let watch = Watch::default();
    {
        let mut state = watch.state.lock().unwrap();
        state.config = RoamingConfig {
            enabled: true,
            metered: false,
            platform_hints: true,
        };
        state.until = Some(Instant::now() + Duration::from_secs(5));
        state.approved = [None, None];
    }

    let reopen = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5300)).await;
        let udp = UdpSocket::bind(remote).unwrap();
        let server = endpoint(udp, Some(make_server_cfg()), Arc::new(())).unwrap();
        let conn = Connection::new(server.accept().await.unwrap().await.unwrap()).unwrap();
        let mut urgent = conn.accept().await.unwrap();
        assert_eq!(urgent.kind(), stream::URGENT);
        let mut buf = vec![];
        let hello = ClientHello::decode(urgent.read_record(&mut buf).await.unwrap()).unwrap();
        buf.clear();
        HostHello {
            version: wire::VERSION,
            cipher: hello.fastest,
            run: [1; 16],
            ..Default::default()
        }
        .encode_into(&mut buf);
        urgent.write_record(&buf).await.unwrap();
        conn.paired();
        tokio::time::sleep(Duration::from_secs(1)).await;
        drop(server);
    });

    let result = timeout(Duration::from_secs(12), watch.recover(&dial, &old, &plan))
        .await
        .unwrap();
    reopen.abort();
    assert!(
        result.is_ok(),
        "Android platform_hints recovery aborted past 5s window: {:?}",
        result.err()
    );
}

#[test]
fn review_m3_recover_switches_ipv4_and_ipv6() {
    let v4_old = SocketAddr::from(([192, 168, 1, 10], 5000));
    let v4_new = SocketAddr::from(([10, 0, 0, 10], 0));
    let v4_remote = SocketAddr::from(([192, 168, 1, 20], 47984));
    let v6_old = SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, 10], 5000));
    let v6_new = SocketAddr::from(([0x2001, 0xdb8, 0, 1, 0, 0, 0, 10], 0));
    let v6_remote = SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, 20], 47984));
    let candidates = [v4_remote, v6_remote];
    let now = Instant::now();

    // IPv4 -> IPv6-only with roaming on and platform_hints:
    // IPv4 has no route, IPv6 is hinted within 5s and stays approved past 5s.
    let mut state = State {
        config: RoamingConfig {
            enabled: true,
            metered: false,
            platform_hints: true,
        },
        until: Some(now + Duration::from_secs(5)),
        ..Default::default()
    };
    let v6_only = |addr: SocketAddr| {
        if addr.is_ipv6() {
            Ok(v6_new)
        } else {
            Err(io::ErrorKind::NetworkUnreachable.into())
        }
    };
    assert_eq!(
        select_recovery_targets(v4_old, &candidates, v6_only, &mut state, now),
        RecoveryTargets::Dial(vec![v6_remote])
    );
    assert_eq!(
        select_recovery_targets(
            v4_old,
            &candidates,
            v6_only,
            &mut state,
            now + Duration::from_secs(20),
        ),
        RecoveryTargets::Dial(vec![v6_remote])
    );

    // IPv6 -> IPv4-only with roaming on:
    let mut state = State {
        config: RoamingConfig {
            enabled: true,
            metered: false,
            platform_hints: false,
        },
        ..Default::default()
    };
    let v4_only = |addr: SocketAddr| {
        if addr.is_ipv4() {
            Ok(v4_new)
        } else {
            Err(io::ErrorKind::NetworkUnreachable.into())
        }
    };
    assert_eq!(
        select_recovery_targets(v6_old, &candidates, v4_only, &mut state, now),
        RecoveryTargets::Dial(vec![v4_remote])
    );

    // Roaming off on dual-stack keeps only the same-network IPv4 address.
    let mut state = State {
        config: RoamingConfig {
            enabled: false,
            metered: false,
            platform_hints: false,
        },
        ..Default::default()
    };
    let dual_same_v4 = |addr: SocketAddr| {
        Ok(if addr.is_ipv4() {
            SocketAddr::new(v4_old.ip(), 0)
        } else {
            v6_new
        })
    };
    assert_eq!(
        select_recovery_targets(v4_old, &candidates, dual_same_v4, &mut state, now),
        RecoveryTargets::Dial(vec![v4_remote])
    );
    // Roaming off on an IPv6-only network stops immediately.
    assert_eq!(
        select_recovery_targets(v4_old, &candidates, v6_only, &mut state, now),
        RecoveryTargets::Stop
    );
    // No route on any family waits instead of stopping.
    assert_eq!(
        select_recovery_targets(
            v4_old,
            &candidates,
            |_| Err(io::ErrorKind::NetworkUnreachable.into()),
            &mut state,
            now,
        ),
        RecoveryTargets::Wait
    );
}

#[test]
fn review_m7_roam_to_none_preserves_ipv6_scope_id() {
    use std::net::{Ipv6Addr, SocketAddrV6};
    let link_local = SocketAddr::V6(SocketAddrV6::new(
        Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1),
        1234,
        0,
        7,
    ));
    let target = roam_target(link_local, None);
    let SocketAddr::V6(v6) = target else {
        panic!("expected IPv6 target, got {target:?}");
    };
    assert_eq!(v6.ip(), &Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1));
    assert_eq!(v6.port(), 0);
    assert_eq!(v6.scope_id(), 7);
}
