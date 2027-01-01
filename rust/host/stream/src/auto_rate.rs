//! One short check per PC, on the same return path as conventional video.
//! Identity, results and the reason to check a future launch live only here,
//! in memory. A stream claims at most one answer and never inherits a rate.
use crate::{
    network::{Reach, peer_reach},
    state::{Launch, Session, Shared},
    tls::Connection,
};
use butterpollo_media_policy::bandwidth_probe::Limiter;
use butterpollo_session::native::LAUNCH;
use butterpollo_win_io::net::ReplySocket;
use rubylight_native_api::auto_rate_check::{self as wire, Message, Offer, Request};
use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq, Eq)]
struct Route {
    device: String,
    address: IpAddr,
    interface: u64,
    link_mbps: u32,
}

impl Route {
    fn new(device: &str, peer: SocketAddr, link_mbps: u32) -> Self {
        Self {
            device: device.into(),
            address: peer.ip().to_canonical(),
            interface: butterpollo_win_io::net::routed_link(peer).interface,
            link_mbps,
        }
    }
}

struct Job {
    route: Route,
    connection: Connection,
    session: Option<String>,
    offer: Offer,
    wanted: u32,
    created: Instant,
    challenge: Option<(SocketAddr, u64)>,
    started: Option<Instant>,
    live: Arc<AtomicBool>,
}

struct Answer {
    route: Route,
    ticket: String,
    at: Instant,
    tested: u32,
    delivered: u32,
}

struct Start {
    at: Instant,
    id: String,
    route: Route,
    wanted: u32,
    delivered: u32,
}

#[derive(Default)]
struct State {
    job: Option<Job>,
    idle_limit: Limiter,
    launch_limit: Limiter,
    pages: Vec<Answer>,
    start: Option<Start>,
    cuts: Vec<(Route, Instant)>,
}

impl State {
    fn cancel(&mut self) {
        if let Some(job) = self.job.take()
            && job.live.swap(false, Ordering::AcqRel)
        {
            tracing::info!(
                during_launch = job.session.is_some(),
                started = job.started.is_some(),
                "Auto rate check cancelled or inconclusive"
            );
        }
    }

    fn expire(&mut self) {
        if self.job.as_ref().is_some_and(|job| {
            job.created.elapsed() > Duration::from_secs(2) || !job.live.load(Ordering::Acquire)
        }) {
            self.cancel();
        }
        self.pages.retain(|a| a.at.elapsed() < wire::FRESH);
        if self
            .start
            .as_ref()
            .is_some_and(|s| s.at.elapsed() >= wire::FRESH)
        {
            self.start = None;
        }
        self.cuts
            .retain(|(_, at)| at.elapsed() < Duration::from_secs(86400));
    }

    fn offer(
        &mut self,
        route: Route,
        connection: &Connection,
        session: Option<String>,
        port: u16,
        wanted: u32,
        mobile: bool,
    ) -> Option<Offer> {
        let kbps = if mobile {
            wanted.min(wire::MOBILE_MAX_KBPS)
        } else {
            wanted
        };
        if self.job.is_some() || !wire::RATE.contains(&wanted) {
            return None;
        }
        let offer = Offer {
            port,
            kbps,
            ticket: format!("{:032x}", rand::random::<u128>()),
        };
        let now = Instant::now();
        let limit = if session.is_some() {
            &mut self.launch_limit
        } else {
            &mut self.idle_limit
        };
        limit
            .admit(&route.device, offer.packets() * wire::WIRE, now)
            .ok()?;
        tracing::info!(
            tested = kbps,
            during_launch = session.is_some(),
            "Auto rate check offered"
        );
        self.job = Some(Job {
            route,
            connection: connection.clone(),
            session,
            offer: offer.clone(),
            wanted,
            created: now,
            challenge: None,
            started: None,
            live: Arc::new(AtomicBool::new(true)),
        });
        Some(offer)
    }
}

/// A host's bounded, short-lived check state.
#[derive(Default)]
pub(crate) struct Checks(Mutex<State>);

fn allowed(h: &Shared, id: Option<&str>) -> bool {
    !crate::auto_lock::busy_for_check(h, id)
}

fn authorized(h: &Shared, c: &Connection, device: &str) -> bool {
    let Some(der) = c.certificate.as_deref() else {
        return false;
    };
    c.tls
        && !c.second_screen
        && h.paired.try_read().is_ok_and(|state| {
            state.client_by_certificate(der).is_some_and(|client| {
                client.uuid == device
                    && client.allows(LAUNCH)
                    && !crate::invites::invited_expired(client)
            })
        })
}

fn port(h: &Shared) -> Option<u16> {
    let config = h.config.read().unwrap();
    config
        .link_rate_adaptation()
        .then(|| config.ports().ok().map(|p| p.video))?
}

pub fn idle(h: &Shared, c: &Connection, device: &str, req: Request) -> Option<Offer> {
    let port = port(h)?;
    if !authorized(h, c, device)
        || peer_reach(c.peer) > Reach::Lan
        || !allowed(h, None)
        || crate::workstation::services::cleanup_pending_at(&h.directory)
    {
        return None;
    }
    let route = Route::new(device, c.peer, req.link_mbps);
    // Serialize only the offer with the point at which a launch cancels
    // page work. Receiving, sending and reporting never take this lock.
    let _turn = h.launch_transition.try_lock().ok()?;
    let mut state = h.auto_rate.0.lock().unwrap();
    state.expire();
    if !allowed(h, None) {
        return None;
    }
    state.offer(route, c, None, port, req.wanted_kbps, false)
}

impl Checks {
    pub(crate) fn cancel_idle(&self) {
        let mut state = self.0.lock().unwrap();
        if state.job.as_ref().is_some_and(|j| j.session.is_none()) {
            state.cancel();
        }
    }

    pub(crate) fn forget(&self, device: &str) {
        let mut state = self.0.lock().unwrap();
        state.cuts.retain(|(r, _)| r.device != device);
        state.pages.retain(|a| a.route.device != device);
        if state.job.as_ref().is_some_and(|j| j.route.device == device) {
            state.cancel();
        }
        if state
            .start
            .as_ref()
            .is_some_and(|s| s.route.device == device)
        {
            state.start = None;
        }
    }

    pub(crate) fn remember(&self, s: &Session, interface: u64) {
        if s.roams() != 0 || s.config.codec == 3 || !s.launch.plain_stream() {
            return;
        }
        let route = Route {
            device: s.launch.client.uuid.clone(),
            address: s.launch.peer.to_canonical(),
            interface,
            link_mbps: s.config.pyrowave_client_link_mbps,
        };
        let mut state = self.0.lock().unwrap();
        state.expire();
        state.cuts.retain(|(r, _)| *r != route);
        if s.stats.early_link_cut.load(Ordering::Acquire) {
            if state.cuts.len() >= 256 {
                state.cuts.remove(0);
            }
            state.cuts.push((route, Instant::now()));
        }
    }

    pub(crate) fn take_start(&self, s: &Session) -> Option<u32> {
        let mut state = self.0.lock().unwrap();
        if !state.start.as_ref().is_some_and(|a| a.id == s.launch.id) {
            return None;
        }
        let start = state.start.take()?;
        drop(state);
        if start.at.elapsed() >= wire::FRESH
            || s.config.codec == 3
            || s.config.configured_bitrate_kbps != start.wanted
            || s.roams() != 0
            || start.route
                != Route::new(
                    &s.launch.client.uuid,
                    (s.launch.peer, 0).into(),
                    s.config.pyrowave_client_link_mbps,
                )
        {
            return None;
        }
        Some(start.delivered)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    Local,
    Remote,
    Mobile,
}

/// An optional rate check. The ticket is used once and never stored on a session.
pub struct LaunchCheck {
    pub wanted_kbps: u32,
    pub link_mbps: u32,
    pub path: Path,
    pub ticket: Option<String>,
}

/// Called after successful admission. Only a sole, unclaimed pending stream
/// may run a check between its launch reply and RTSP.
pub(crate) fn launch(
    h: &Shared,
    c: &Connection,
    launch: &Launch,
    check: &LaunchCheck,
) -> Option<String> {
    let wanted = check.wanted_kbps;
    let path = check.path;
    if !wire::RATE.contains(&wanted)
        || !launch.plain_stream()
        || launch.guest().is_some()
        || launch.sound_only()
        || !authorized(h, c, &launch.client.uuid)
        || !allowed(h, Some(&launch.id))
    {
        return None;
    }
    let port = port(h)?;
    let route = Route::new(&launch.client.uuid, c.peer, check.link_mbps);
    let remote = path != Path::Local || peer_reach(c.peer) > Reach::Lan;
    let mut state = h.auto_rate.0.lock().unwrap();
    state.expire();
    let page = state
        .pages
        .iter()
        .position(|a| a.route.device == route.device)
        .map(|i| state.pages.swap_remove(i));
    if let Some(a) = page
        && path != Path::Mobile
        && a.route == route
        && check.ticket.as_ref() == Some(&a.ticket)
        && if a.delivered == 0 {
            a.tested >= wanted
        } else {
            a.tested <= wanted
        }
    {
        tracing::info!(
            wanted,
            limit = if a.delivered == 0 { "none" } else { "measured" },
            measured = (a.delivered != 0).then_some(a.delivered),
            "using fresh page rate check"
        );
        if a.delivered != 0 {
            state.start = Some(Start {
                at: a.at,
                id: launch.id.clone(),
                route,
                wanted,
                delivered: a.delivered,
            });
        }
        return None;
    }
    if !remote && !state.cuts.iter().any(|(r, _)| *r == route) {
        return None;
    }
    let offer = state.offer(
        route,
        c,
        Some(launch.id.clone()),
        port,
        wanted,
        path == Path::Mobile,
    )?;
    Some(offer.launch_value())
}

/// Called by the media ping receiver for a rate-check datagram. No lock is
/// taken for an ordinary ping. UDP can neither open an offer nor choose an IP.
pub(crate) fn receive(
    h: &Shared,
    socket: &Arc<ReplySocket>,
    bytes: &[u8],
    peer: SocketAddr,
    local: Option<IpAddr>,
) -> bool {
    if bytes.len() != wire::HEADER {
        return false;
    }
    let Some((token, msg)) = Message::decode(bytes) else {
        return false;
    };
    let mut state = h.auto_rate.0.lock().unwrap();
    let Some(job) = state.job.as_mut() else {
        return true;
    };
    if peer.port() < 1024
        || job.route.address != crate::network::media_client(peer)
        || job.offer.token() != Some(token)
        || job.created.elapsed() > Duration::from_secs(2)
        || !job.live.load(Ordering::Acquire)
    {
        return true;
    }
    match msg {
        Message::Hello if job.started.is_none() => {
            // The one retry also covers a lost reply. Keep the original
            // nonce and return port so either copy can complete the round.
            let (bound, nonce) = *job.challenge.get_or_insert_with(|| (peer, rand::random()));
            if bound != peer {
                return true;
            }
            drop(state);
            // The OS may otherwise reply from a different adapter or a VPN.
            socket.answer_from(peer, local);
            let _ = socket.send_to(&Message::Challenge(nonce).encode(token), peer);
            socket.forget(peer);
        }
        Message::Start(nonce) if job.started.is_none() && job.challenge == Some((peer, nonce)) => {
            if !allowed(h, job.session.as_deref())
                || !authorized(h, &job.connection, &job.route.device)
            {
                state.cancel();
                return true;
            }
            job.started = Some(Instant::now());
            let offer = job.offer.clone();
            let live = job.live.clone();
            let session = job.session.clone();
            let socket = socket.clone();
            let h = h.clone();
            if std::thread::Builder::new()
                .name("auto-rate".into())
                .spawn(move || {
                    socket.answer_from(peer, local);
                    if send(&h, session.as_deref(), &socket, peer, &offer, token, &live).is_none()
                        && live.swap(false, Ordering::AcqRel)
                    {
                        tracing::info!(
                            during_launch = session.is_some(),
                            "Auto rate check inconclusive, sender stopped early"
                        );
                    }
                    socket.forget(peer);
                })
                .is_err()
            {
                state.cancel();
            }
        }
        Message::Cancel if job.challenge.is_some_and(|(address, _)| address == peer) => {
            state.cancel()
        }
        Message::Report(delivered)
            if job.challenge.is_some_and(|(address, _)| address == peer)
                && job
                    .started
                    .is_some_and(|at| (160..=800).contains(&at.elapsed().as_millis()))
                && delivered <= job.offer.kbps * 3 / 4 =>
        {
            if !allowed(h, job.session.as_deref())
                || !authorized(h, &job.connection, &job.route.device)
            {
                state.cancel();
                return true;
            }
            let job = state.job.take().unwrap();
            job.live.store(false, Ordering::Release);
            tracing::info!(
                tested = job.offer.kbps,
                limit = if delivered == 0 { "none" } else { "measured" },
                delivered = (delivered != 0).then_some(delivered),
                during_launch = job.session.is_some(),
                "Auto rate check complete"
            );
            if let Some(id) = job.session {
                if delivered != 0 {
                    state.start = Some(Start {
                        at: job.created,
                        id,
                        route: job.route,
                        wanted: job.wanted,
                        delivered,
                    });
                }
            } else {
                state.pages.retain(|a| a.route.device != job.route.device);
                if state.pages.len() >= 32 {
                    state.pages.remove(0);
                }
                state.pages.push(Answer {
                    route: job.route,
                    ticket: job.offer.ticket,
                    at: job.created,
                    tested: job.offer.kbps,
                    delivered,
                });
            }
        }
        _ => {}
    }
    true
}

fn send(
    h: &Shared,
    session: Option<&str>,
    socket: &ReplySocket,
    peer: SocketAddr,
    offer: &Offer,
    token: u128,
    live: &AtomicBool,
) -> Option<()> {
    let timer = butterpollo_win_graphics::timing::Timer::new().ok()?;
    let mut bytes = vec![0; wire::payload(peer.ip())];
    // Give a compressing tunnel the same work as compressed video.
    let mut rng = rand::thread_rng();
    let begin = Instant::now();
    let mut check = 0;
    for sequence in 0..offer.packets() {
        let due = offer.sent_us(sequence);
        timer.until_paced(begin + Duration::from_micros(due.into()));
        if !live.load(Ordering::Acquire) || h.stop.load(Ordering::Acquire) {
            return None;
        }
        if due >= check {
            if !allowed(h, session) {
                return None;
            }
            check = due + 4_000;
        }
        rand::RngCore::fill_bytes(&mut rng, &mut bytes[wire::HEADER..]);
        let sent_us = begin.elapsed().as_micros() as u32;
        if sent_us.abs_diff(due) > wire::MAX_LATE_US {
            return None;
        }
        bytes[..wire::HEADER].copy_from_slice(&Message::Packet { sequence, sent_us }.encode(token));
        socket.send_to(&bytes, peer).ok()?;
    }
    Some(())
}

#[cfg(test)]
mod tests;
