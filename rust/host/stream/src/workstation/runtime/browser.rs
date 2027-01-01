//! Single-use browser code exchange and signalling, scoped to one current
//! presenter. Neither an HTTP cookie nor a game invitation reaches this API.
//!
//! Browser grants are self-contained snapshots of the issuer's authenticated
//! paired identity. They never depend on a paired transport Visit still
//! existing in `Book::visits`: a controller that disconnects leaves invited
//! viewers alive within their own grant lifetime, and a browser controller may
//! take over after the paired publisher has relinquished its attachment.
//! Controller holder changes and workstation generations are fenced explicitly
//! in both directions; a browser never becomes the paired owner by accident.
use super::*;

use butterpollo_session::workstation::browser_visit::{
    Binding, BrowserApproval, Challenge, Moment, Presence, Proof,
};
use sha2::{Digest, Sha256};

/// Maximum monotonic time after an invite code is exchanged for a browser
/// viewer grant to complete its first `work-attach`. Authentication, retries
/// and polls never extend it, and the original grant deadline caps it. Once
/// work-attached, the grant returns to its original lifetime.
const VIEWER_JOIN_TIMEOUT: Duration = Duration::from_secs(30);

/// How long an unused code opens Work, whatever the visit's length: one left in
/// a clipboard or a note must not open the PC days later.
const CODE_LIFETIME: Duration = Duration::from_secs(3600);

/// Time for a browser that this PC's user let take control to sign in with what
/// it got for its code. Counts from that approval, however long it took. Until
/// then the browser keeps others from control without being shown anywhere.
const CONTROLLER_AUTH_TIMEOUT: Duration = Duration::from_secs(60);

fn moment() -> Moment {
    Moment {
        at: Instant::now(),
        wall_ms: now(),
    }
}

#[derive(Clone, Copy)]
pub struct BrowserLink {
    pub visit: u64,
    pub connection: u64,
}

pub enum BrowserCommand {
    Exchange {
        code: String,
        binding: Binding,
        name: String,
        path: AccessPath,
        control: bool,
    },
    Authenticate {
        token: String,
        origin: String,
        challenge: Option<Challenge>,
        signature: String,
        generation: u64,
        path: AccessPath,
        control: bool,
    },
    Message {
        link: BrowserLink,
        message: Value,
    },
    /// The WebRTC data channel has the specific peer's id, never a visit token.
    Data {
        peer: u64,
        message: Value,
    },
    Check(BrowserLink),
    Heartbeat(BrowserLink),
    Close(BrowserLink),
    Reject(BrowserLink),
    #[cfg(any(test, feature = "test-support"))]
    TestLapseControl,
    /// Test hook: move every incomplete viewer join, and every controller that
    /// has not signed in, to its deadline so timeout cleanup is exercised
    /// deterministically without waiting.
    #[cfg(any(test, feature = "test-support"))]
    TestExpireViewerJoins,
    /// Test hook: move every unused code to the end of its hour, by the clock
    /// on the wall alone if the PC `slept` through it.
    #[cfg(any(test, feature = "test-support"))]
    TestLapseCodes {
        slept: bool,
    },
}
#[derive(Clone)]
pub(super) struct Grant {
    /// Current live holder attachment. For a browser controller this is the
    /// fresh control attachment admitted for the browser; for a viewer it is
    /// the paired issuer snapshot whose invitation created the visit.
    issuer: Attachment,
    /// Exact paired issuer attachment that created this grant. Revocation by
    /// the original paired controller matches this, never a later holder.
    origin: Attachment,
    /// Snapshot of the paired issuer identity at invitation time. Revoking or
    /// changing that device's Work grant fences every browser grant derived
    /// from it, even after the paired Visit itself has gone away.
    client: Client,
    key: String,
    grant_current: Arc<dyn Fn() -> bool + Send + Sync>,
    path: AccessPath,
    presentation: PresentationId,
    generation: u64,
    /// True only when this browser controller caused the coordinator to
    /// create a fresh control attachment (paired publisher had disconnected).
    /// Releasing such a grant must disconnect that attachment.
    owns_attachment: bool,
    code: [u8; 32],
    token: Option<[u8; 32]>,
    binding: Option<Binding>,
    presence: Presence,
    approval: BrowserApproval,
    // Media, input, transfers and late worker cleanup use a fresh id for every link.
    peer: u64,
    needs_consent: bool,
    expires: u64,
    deadline: Instant,
    /// Wall-clock end of an unused code beside its `join_deadline`, which may
    /// stand still while the PC sleeps. `None` once the code is used.
    code_expires: Option<u64>,
    /// Monotonic deadline of the next step: for an unused code its exchange,
    /// then for a viewer its first `work-attach` and for a controller its
    /// authentication. Set once at each; never extended. A controller that
    /// signed in has none.
    join_deadline: Option<Instant>,
    used: Option<u64>,
    last_active: Arc<Mutex<Instant>>,
    name: String,
    visit: u64,
    control: bool,
    connected: bool,
    awaiting_approval: bool,
    attached: bool,
    online: bool,
}
fn digest(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}
fn matches(value: &str, hash: &[u8; 32]) -> bool {
    butterpollo_crypto::crypto::equal(&digest(value), hash)
}
fn role(control: bool) -> &'static str {
    if control { "controller" } else { "viewer" }
}
fn path(p: AccessPath) -> &'static str {
    if p == AccessPath::Wan { "wan" } else { "lan" }
}
fn viewer_join_deadline(exchanged_at: Instant, grant_deadline: Instant) -> Instant {
    (exchanged_at + VIEWER_JOIN_TIMEOUT).min(grant_deadline)
}
fn code_deadline(issued_at: Instant, grant_deadline: Instant) -> Instant {
    (issued_at + CODE_LIFETIME).min(grant_deadline)
}
fn code_expires(issued_ms: u64, grant_expires: u64) -> u64 {
    issued_ms
        .saturating_add(CODE_LIFETIME.as_millis() as u64)
        .min(grant_expires)
}
fn controller_auth_deadline(approved_at: Instant, grant_deadline: Instant) -> Instant {
    (approved_at + CONTROLLER_AUTH_TIMEOUT).min(grant_deadline)
}
/// The end by the clock on the wall: of an unused code its own, then the visit's.
fn wall_end(expires: u64, code_expires: Option<u64>) -> u64 {
    code_expires.map_or(expires, |code| code.min(expires))
}
fn join_open(join_deadline: Option<Instant>, attached: bool, at: Instant) -> bool {
    attached || join_deadline.is_none_or(|deadline| at < deadline)
}
fn grant_live(
    expires: u64,
    deadline: Instant,
    join_deadline: Option<Instant>,
    attached: bool,
    wall_ms: u64,
    at: Instant,
    current: bool,
) -> bool {
    expires > wall_ms && deadline > at && join_open(join_deadline, attached, at) && current
}
fn active(g: &Grant) -> bool {
    grant_live(
        wall_end(g.expires, g.code_expires),
        g.deadline,
        g.join_deadline,
        g.attached,
        now(),
        Instant::now(),
        (g.grant_current)(),
    )
}
fn issuer_access(h: &Shared, g: &Grant) -> Option<ControllerAccess> {
    super::control(h, &g.client, g.path).filter(|a| a.device_key() == g.key && active(g))
}
fn issuer_authorized(h: &Shared, g: &Grant) -> bool {
    issuer_access(h, g).is_some()
}
impl Book {
    pub(super) fn browser_controls(&self) -> bool {
        self.grants.iter().any(|g| {
            g.owns_attachment
                && !g.needs_consent
                && !g.presence.needs_approval(moment())
                && active(g)
        })
    }

    pub(super) fn offline_browser_holder(&self, owner: &Attachment) -> bool {
        self.grants
            .iter()
            .any(|g| g.owns_attachment && !g.online && g.issuer == *owner && active(g))
    }

    pub(super) fn online_browser_controller(&self) -> bool {
        self.grants
            .iter()
            .any(|g| g.owns_attachment && g.online && active(g))
    }

    pub(super) fn browser_publisher(&self, member: &Attachment) -> Option<&Attachment> {
        self.grants
            .iter()
            .find(|g| {
                g.control
                    && g.owns_attachment
                    && g.connected
                    && active(g)
                    && g.issuer.presentation == member.presentation
                    && g.issuer.generation == member.generation
            })
            .map(|g| &g.issuer)
    }

    pub(super) fn browser_activity(&self, offline: bool) -> impl Iterator<Item = Instant> + '_ {
        self.grants
            .iter()
            .filter(move |g| (g.connected || (offline && g.used.is_some())) && active(g))
            .filter_map(|g| g.last_active.lock().ok().map(|instant| *instant))
    }
    fn fence_paired(&mut self, issuer: &Attachment) {
        let now = Instant::now();
        for v in &mut self.visits {
            if v.member.role == Role::Control
                && v.member.device == issuer.device
                && v.member.path == issuer.path
                && v.member.id != issuer.id
            {
                v.connected = false;
                v.fenced = true;
                v.deadline = v.deadline.max(now + Duration::from_secs(30));
            }
        }
        let fenced: Vec<AttachmentId> = self
            .visits
            .iter()
            .filter(|v| v.fenced)
            .map(|v| v.member.id)
            .collect();
        self.invitations.retain(|(id, _, _)| !fenced.contains(id));
        self.receipts.retain(|r| !fenced.contains(&r.attachment));
    }
    fn cleanup_viewer_members<D: ChildDesktop>(&mut self, h: &Shared, live: &mut Live<D>) {
        let runtime = runtime(h);
        let services = &runtime.resources.services;
        let mut keep = Vec::new();
        for (origin, member) in std::mem::take(&mut self.viewer_members) {
            let needed = self.grants.iter().any(|g| {
                !g.control
                    && (g.connected || g.token.is_some())
                    && active(g)
                    && g.origin == origin
                    && g.presentation == member.presentation
                    && issuer_authorized(h, g)
            }) && live.publisher_surface_live(&origin);
            let valid = live
                .workstation()
                .is_some_and(|ws| ws.validate_attachment(&member).is_ok());
            if needed && valid {
                keep.push((origin, member));
            } else {
                let _ = live.detach_browser_viewer(&member);
                services.browser_viewer_detach(&member);
            }
        }
        self.viewer_members = keep;
    }
    fn ensure_viewer_member<D: ChildDesktop>(
        &mut self,
        h: &Shared,
        live: &mut Live<D>,
        origin: &Attachment,
    ) -> Option<Attachment> {
        let runtime = runtime(h);
        let services = &runtime.resources.services;
        if let Some((_, member)) = self.viewer_members.iter().find(|(current, member)| {
            current == origin
                && member.presentation == origin.presentation
                && live.publisher_surface_live(origin)
                && live
                    .workstation()
                    .is_some_and(|ws| ws.validate_attachment(member).is_ok())
        }) {
            let member = member.clone();
            services.browser_viewer_attach(origin, &member);
            return Some(member);
        }
        if !live.workstation().is_some_and(|ws| {
            origin.role == Role::Control && ws.validate_attachment(origin).is_ok()
        }) {
            return None;
        }
        let stale: Vec<Attachment> = self
            .viewer_members
            .iter()
            .filter(|(current, member)| {
                current == origin && member.presentation == origin.presentation
            })
            .map(|(_, member)| member.clone())
            .collect();
        for member in stale {
            let _ = live.detach_browser_viewer(&member);
            services.browser_viewer_detach(&member);
            self.viewer_members
                .retain(|(current, existing)| !(current == origin && existing.id == member.id));
        }
        match live.attach_browser_viewer(origin) {
            Ok(member) => {
                self.viewer_members.push((origin.clone(), member.clone()));
                services.browser_viewer_attach(origin, &member);
                Some(member)
            }
            Err(_) => None,
        }
    }
    fn finish_work_attach<D: ChildDesktop>(
        &mut self,
        h: &Shared,
        live: &mut Live<D>,
        visit: u64,
    ) -> Result<(), ErrorCode> {
        let expired = {
            let g = self
                .grants
                .iter_mut()
                .find(|g| g.visit == visit)
                .ok_or(Stale)?;
            if join_open(g.join_deadline, g.attached, Instant::now()) {
                g.attached = true;
                g.join_deadline = None;
                false
            } else {
                true
            }
        };
        if expired {
            let _ = self.remove_browser_live(h, live, visit);
            return Err(Denied);
        }
        Ok(())
    }
    fn any_control_grant(&self, except: Option<u64>) -> bool {
        self.grants.iter().any(|g| {
            g.control && active(g) && (g.token.is_some() || g.connected) && Some(g.visit) != except
        })
    }
    pub(super) fn has_viewer(&self, id: u64) -> bool {
        self.grants
            .iter()
            .any(|g| g.visit == id && g.used.is_some() && !g.control && active(g))
    }
    pub(super) fn active_browser_viewers(&self) -> Vec<u64> {
        self.grants
            .iter()
            .filter(|g| g.connected && !g.control && active(g))
            .map(|g| g.visit)
            .collect()
    }
    pub(super) fn browser_member_facts(&self) -> Vec<MemberFacts> {
        self.grants
            .iter()
            .filter(|g| g.presence.connection().is_some() && active(g))
            .map(|g| MemberFacts {
                away: !g.online,
                role: if g.control {
                    wire::WorkRole::Control
                } else {
                    wire::WorkRole::Viewer
                },
                device: g.name.clone(),
                since_unix_ms: g.used.unwrap_or(0),
            })
            .collect()
    }
    pub(super) fn browser_viewer_devices<D: ChildDesktop>(&self, live: &Live<D>) -> Vec<String> {
        self.viewer_members
            .iter()
            .filter(|(_, member)| {
                live.workstation()
                    .is_some_and(|ws| ws.validate_attachment(member).is_ok())
            })
            .map(|(_, member)| member.device.clone())
            .collect()
    }
    pub(super) fn browser_viewer_entries(
        &self,
        presentation: PresentationId,
    ) -> Vec<wire::ViewerEntry> {
        self.grants
            .iter()
            .filter(|g| {
                g.presence.connection().is_some()
                    && !g.control
                    && active(g)
                    && g.issuer.presentation == presentation
            })
            .map(|g| wire::ViewerEntry {
                away: !g.online,
                visit: g.visit,
                role: wire::WorkRole::Viewer,
                device: g.name.clone(),
                since_unix_ms: g.used.unwrap_or(0),
            })
            .collect()
    }
    pub(super) fn finish_desktop_switch(
        &mut self,
        h: &Shared,
        exclude_browser_visit: Option<u64>,
        disconnect_viewers: bool,
    ) {
        let stale: Vec<u64> = self
            .grants
            .iter()
            .filter(|g| {
                exclude_browser_visit != Some(g.visit)
                    && (disconnect_viewers || !g.connected || !active(g))
            })
            .map(|g| g.visit)
            .collect();
        for viewer in stale {
            self.remove_browser(h, viewer);
        }
        self.invitations.clear();
    }
    /// Expire and fence grants with the coordinator lock held. This also
    /// releases any fresh controller attachment owned by a browser grant and
    /// clears the service-side controller decision through close_browser.
    pub(super) fn expire_grants_live<D: ChildDesktop>(&mut self, h: &Shared, live: &mut Live<D>) {
        let runtime = runtime(h);
        let services = &runtime.resources.services;
        let mut removed = false;
        let mut index = 0;
        while index < self.grants.len() {
            let g = &self.grants[index];
            let live_ok = if g.control {
                let approved = g.needs_consent || services.browser_control(&g.issuer, g.peer);
                if g.owns_attachment {
                    approved
                        && live.workstation().is_some_and(|ws| {
                            ws.generation() == g.generation
                                && ws.validate_attachment(&g.issuer).is_ok()
                        })
                } else {
                    // A pending controller invitation has not taken ownership
                    // from the paired attachment yet. Its approval survives a
                    // disconnect so the next admission can rebind it to the
                    // fresh holder; an expired, revoked, blocked or ended
                    // session must never keep or disconnect the paired owner.
                    approved
                        && g.token.is_some()
                        && live
                            .workstation()
                            .is_some_and(|ws| matches!(ws.phase(), Phase::Active | Phase::Detached))
                }
            } else {
                // Before redemption a code has no role. Only the exact
                // departing issuer can leave an invitation for a locally
                // approved takeover. A viewer still needs a live surface.
                live.publisher_surface_live(&g.issuer)
                    || (g.used.is_none()
                        && live.phase() == CoordinatorPhase::Detached
                        && issuer_access(h, g).is_some_and(|access| {
                            live.previous_presentation(&access)
                                == Some((g.origin.id, g.presentation))
                        }))
            };
            let keep = active(g) && issuer_authorized(h, g) && live_ok;
            if keep {
                if g.connected
                    && ((g.attached && !services.browser_alive(g.peer))
                        || g.presence.needs_approval(moment()))
                {
                    self.pause_browser(h, index);
                }
                index += 1;
                continue;
            }
            let g = self.grants.remove(index);
            if g.control
                && g.owns_attachment
                && live.workstation().is_some_and(|ws| {
                    ws.generation() == g.generation && ws.validate_attachment(&g.issuer).is_ok()
                })
            {
                services.close_browser(g.peer);
                let _ = live.disconnect(&g.issuer.device);
            } else {
                services.close_browser(g.peer);
            }
            removed = true;
        }
        self.cleanup_viewer_members(h, live);
        if removed {
            self.update(h);
        }
    }
    pub(super) fn browser_grant<D: ChildDesktop>(
        &mut self,
        h: &Shared,
        m: Attachment,
        r: wire::BrowserRequest,
        live: &mut Live<D>,
    ) -> Reply {
        let issued = match r.operation {
            wire::BrowserOperation::Issue { seconds } => {
                if self.grants.len() >= 32 {
                    return Err(ErrorCode::SessionBusy);
                }
                let client = self
                    .visits
                    .iter()
                    .find(|v| v.member == m && !v.fenced)
                    .map(|v| v.client.clone())
                    .ok_or(Stale)?;
                let access = super::control(h, &client, m.path).ok_or(Denied)?;
                let grant_current =
                    Arc::new(live.watch_controller_grant(&m, &access).ok_or(Stale)?);
                let code = token();
                let issued_ms = now();
                let expires = issued_ms.saturating_add(u64::from(seconds) * 1000);
                let visit = self.number();
                let issued_at = Instant::now();
                let deadline = issued_at + Duration::from_secs(seconds.into());
                self.grants.push(Grant {
                    issuer: m.clone(),
                    origin: m.clone(),
                    client,
                    key: access.device_key().to_owned(),
                    grant_current,
                    path: m.path,
                    presentation: m.presentation,
                    generation: m.generation,
                    owns_attachment: false,
                    code: digest(&code),
                    token: None,
                    binding: None,
                    presence: Presence::default(),
                    approval: BrowserApproval::default(),
                    peer: visit,
                    needs_consent: false,
                    expires,
                    deadline,
                    code_expires: Some(code_expires(issued_ms, expires)),
                    join_deadline: Some(code_deadline(issued_at, deadline)),
                    used: None,
                    last_active: Arc::new(Mutex::new(Instant::now())),
                    name: String::new(),
                    visit,
                    control: false,
                    connected: false,
                    awaiting_approval: false,
                    attached: false,
                    online: false,
                });
                Some(wire::BrowserGrant {
                    token: code,
                    expires_unix_ms: expires,
                })
            }
            wire::BrowserOperation::Revoke { token } => {
                // A lapsed code or a visit that is over already is what the
                // caller asked for. Somebody else's stays refused.
                if let Some(g) = self.grants.iter_mut().find(|g| matches(&token, &g.code)) {
                    if g.origin != m {
                        return Err(Stale);
                    }
                    g.expires = 0;
                    self.expire_grants_live(h, live);
                }
                None
            }
        };
        self.update(h);
        Ok(json!(wire::Browser {
            request_id: r.request_id,
            generation: m.generation,
            revision: self.revision,
            issued,
            grants: self
                .grants
                .iter()
                .filter(|g| g.origin == m && g.expires > 0)
                .map(|g| wire::BrowserGrantSummary {
                    expires_unix_ms: g.expires,
                    last_used_unix_ms: g.used
                })
                .collect()
        }))
    }
    pub(super) fn audience(&self, presentation: &str) -> Vec<Value> {
        let presentation = if presentation.starts_with("app-") {
            "single_app"
        } else {
            presentation
        };
        let delegated = self.browser_controls();
        let paired = self
            .visits
            .iter()
            .filter(|v| !v.fenced && (!delegated || v.member.role != Role::Control))
            .map(|v| {
                json!({
                    "id": v.visit.to_string(),
                    "device_id": v.key,
                    "name": v.client.name,
                    "role": role(v.member.role == Role::Control),
                    "path": path(v.member.path),
                    "connected_at_ms": v.since,
                    "presentation": presentation
                })
            });
        let browsers = self
            .grants
            .iter()
            .filter(|g| g.presence.connection().is_some() && active(g))
            .map(|g| {
                json!({
                    "id": g.visit.to_string(),
                    "name": g.name,
                    "away": !g.online,
                    "role": role(g.control),
                    "path": path(g.path),
                    "connected_at_ms": g.used,
                    "presentation": presentation
                })
            });
        paired.chain(browsers).collect()
    }
    /// Keep a redeemed invitation and its original deadlines, but retire every
    /// handle to this peer before a replacement can send input or media.
    fn pause_browser(&mut self, h: &Shared, index: usize) {
        let next = self.number();
        let g = &mut self.grants[index];
        g.connected = false;
        g.online = false;
        g.attached = false;
        runtime(h).resources.services.pause_browser(g.peer, next);
        g.peer = next;
        self.update(h);
    }

    pub(super) fn end_browser_visits<D: ChildDesktop>(&mut self, h: &Shared, live: &mut Live<D>) {
        for g in &mut self.grants {
            if g.used.is_some() {
                g.expires = 0;
            }
        }
        self.expire_grants_live(h, live);
    }
    pub(super) fn remove_browser(&mut self, h: &Shared, visit: u64) -> bool {
        let Some(index) = self.grants.iter().position(|g| g.visit == visit) else {
            return false;
        };
        if self.grants[index].control && self.grants[index].owns_attachment {
            return false;
        }
        let g = self.grants.remove(index);
        runtime(h).resources.services.close_browser(g.peer);
        self.update(h);
        true
    }
    fn remove_browser_live<D: ChildDesktop>(
        &mut self,
        h: &Shared,
        live: &mut Live<D>,
        visit: u64,
    ) -> Result<bool, ErrorCode> {
        let Some(index) = self.grants.iter().position(|g| g.visit == visit) else {
            return Ok(false);
        };
        let g = self.grants[index].clone();
        if g.control
            && g.owns_attachment
            && live.workstation().is_some_and(|ws| {
                ws.generation() == g.generation && ws.validate_attachment(&g.issuer).is_ok()
            })
        {
            runtime(h).resources.services.close_browser(g.peer);
            live.disconnect(&g.issuer.device).map_err(error)?;
        }
        self.grants.retain(|x| x.visit != visit);
        self.cleanup_viewer_members(h, live);
        runtime(h).resources.services.close_browser(g.peer);
        self.update(h);
        Ok(true)
    }
    fn remove_browser_force<D: ChildDesktop>(
        &mut self,
        h: &Shared,
        live: &mut Live<D>,
        visit: u64,
    ) {
        if self.remove_browser_live(h, live, visit).is_ok() {
            return;
        }
        let Some(g) = self.grants.iter().find(|g| g.visit == visit).cloned() else {
            return;
        };
        if g.control
            && g.owns_attachment
            && live.workstation().is_some_and(|ws| {
                ws.generation() == g.generation && ws.validate_attachment(&g.issuer).is_ok()
            })
        {
            runtime(h).resources.services.close_browser(g.peer);
            let _ = live.disconnect(&g.issuer.device);
        }
        self.grants.retain(|x| x.visit != visit);
        self.cleanup_viewer_members(h, live);
        runtime(h).resources.services.close_browser(g.peer);
        self.update(h);
    }
}
impl<D: ChildDesktop> Engine<D> {
    pub(super) fn signal(&self, h: &Shared, cmd: BrowserCommand) -> Reply {
        self.signal_checked(h, cmd, None)
    }
    fn signal_checked(&self, h: &Shared, mut cmd: BrowserCommand, approved: Option<u64>) -> Reply {
        use BrowserCommand::*;
        // Reject malformed or unauthenticated Exchange/Authenticate attempts
        // before locking `self.live` or invoking `recheck_isolation()`.
        if !matches!(cmd, Close(_) | Reject(_))
            && (h.work_interrupted()
                || h.stop.load(Ordering::Acquire)
                || h.restart.load(Ordering::Acquire))
        {
            return Err(Denied);
        }
        match &mut cmd {
            Exchange {
                code, name, path, ..
            } => {
                if name.trim().is_empty()
                    || name.len() > 96
                    || name.chars().any(char::is_control)
                    || code.len() != 64
                {
                    return Err(Denied);
                }
                let book = self.book.lock().map_err(|_| Unavailable)?;
                let found = book.grants.iter().any(|g| {
                    g.used.is_none()
                        && g.path == *path
                        && active(g)
                        && issuer_authorized(h, g)
                        && matches(code, &g.code)
                });
                if !found {
                    return Err(Denied);
                }
            }
            Authenticate {
                token,
                generation,
                path,
                control,
                origin,
                signature,
                challenge,
            } => {
                if token.len() != 64 {
                    return Err(Denied);
                }
                let binding = {
                    let book = self.book.lock().map_err(|_| Unavailable)?;
                    let g = book
                        .grants
                        .iter()
                        .find(|g| {
                            g.control == *control
                                && g.generation == *generation
                                && g.token.is_some_and(|s| matches(token, &s))
                                && active(g)
                                && issuer_authorized(h, g)
                        })
                        .ok_or(Denied)?;
                    // Roaming is allowed. It never gives a LAN-only issuer WAN rights.
                    if super::control(h, &g.client, *path).is_none() {
                        return Err(Denied);
                    }
                    g.binding.clone().ok_or(Denied)?
                };
                if !binding.verify(
                    challenge.take().ok_or(Denied)?,
                    Proof {
                        origin,
                        certificate: &h.console.leaf_sha256_hex().ok_or(Denied)?,
                        token,
                        generation: *generation,
                        control: *control,
                        signature,
                    },
                    moment(),
                ) {
                    return Err(Denied);
                }
            }
            _ => {}
        }
        let mut live = self.live.lock().map_err(|_| Unavailable)?;
        let mut book = self.book.lock().map_err(|_| Unavailable)?;
        if let Close(link) | Reject(link) = cmd {
            if let Some(index) = book.grants.iter().position(|g| {
                g.visit == link.visit && g.connected && g.presence.current(link.connection)
            }) {
                if matches!(cmd, Reject(_)) {
                    book.remove_browser_force(h, &mut live, link.visit);
                } else {
                    book.pause_browser(h, index);
                }
            }
            return Ok(Value::Null);
        }
        if h.work_interrupted()
            || h.stop.load(Ordering::Acquire)
            || h.restart.load(Ordering::Acquire)
            || self.ending().is_some()
        {
            return Err(Denied);
        }
        live.recheck_isolation().map_err(error)?;
        book.prune(h, &mut live);
        let services = &self.resources.services;
        let cmd = if let Data { peer, message } = cmd {
            let g = book
                .grants
                .iter()
                .find(|g| g.peer == peer && g.connected)
                .ok_or(Denied)?;
            Message {
                link: BrowserLink {
                    visit: g.visit,
                    connection: g.presence.connection().ok_or(Denied)?,
                },
                message,
            }
        } else {
            cmd
        };
        match cmd {
            Exchange {
                code,
                binding,
                name,
                path: peer,
                control: want,
            } => {
                if name.trim().is_empty()
                    || name.len() > 96
                    || name.chars().any(char::is_control)
                    || code.len() != 64
                {
                    return Err(Denied);
                }
                let exchanged_at = Instant::now();
                let index = book
                    .grants
                    .iter()
                    .position(|g| {
                        g.used.is_none()
                            && active(g)
                            && issuer_authorized(h, g)
                            && matches(&code, &g.code)
                    })
                    .ok_or(Denied)?;
                if book.grants[index].path != peer {
                    return Err(Denied);
                }
                if want {
                    if book.any_control_grant(None) {
                        return Err(Denied);
                    }
                    let visit = book.grants[index].visit;
                    if approved.is_none() {
                        let issuer = book.grants[index].issuer.clone();
                        let approval = book.grants[index].approval.clone();
                        drop(book);
                        drop(live);
                        approval
                            .ask(Instant::now, || services.approve_browser(&issuer, visit))
                            .map_err(|_| Denied)?;
                        let result = self.signal_checked(
                            h,
                            Exchange {
                                code,
                                binding,
                                name,
                                path: peer,
                                control: want,
                            },
                            Some(visit),
                        );
                        if result.is_err() {
                            services.close_browser(visit);
                        }
                        return result;
                    }
                    if approved != Some(visit)
                        || !services.browser_control(&book.grants[index].issuer, visit)
                    {
                        return Err(Denied);
                    }
                }
                let snapshot = book.grants[index].clone();
                let access = issuer_access(h, &snapshot).ok_or(Denied)?;
                let rights = CallerGrant::control(&access).as_status();
                let inv = self.inventory(&live)?;
                let caps = services.capabilities();
                let mut presentations =
                    vec![json!({"id":"apps", "label":"Shared applications", "kind":"apps"})];
                if caps.desktop_presentation {
                    presentations.push(
                        json!({"id":"desktop","label":"Full private desktop","kind":"desktop"}),
                    );
                }
                let mut shares = Vec::new();
                if let Some((_, policy)) = services.provisioned() {
                    if want && (rights.files_read || rights.files_write) {
                        shares = policy.shared_folders.iter().map(|share| json!({
                            "id":share.id, "name":share.name, "read_only":share.read_only || !rights.files_write
                        })).collect();
                    }
                    for a in policy.applications {
                        if inv
                            .apps
                            .iter()
                            .any(|app| app.app_id == a.id && app.presentation.is_some())
                        {
                            presentations.push(json!({"id":format!("app-{}",a.id),"label":a.name,"kind":"single_app"}));
                        }
                    }
                }
                let config = h.config.read().map_err(|_| Unavailable)?;
                let host_name = network::host_name(&config);
                drop(config);
                let issuer = snapshot.issuer.clone();
                let mut generation = snapshot.generation;
                if want {
                    let current_owner = live.workstation().is_some_and(|ws| {
                        ws.generation() == snapshot.generation
                            && snapshot.issuer.role == Role::Control
                            && ws.validate_attachment(&snapshot.issuer).is_ok()
                    });
                    if current_owner {
                        // The paired holder stays live until the browser
                        // actually authenticates its fresh attachment.
                        generation = snapshot.generation;
                    } else {
                        // Validate that the verified paired identity may be
                        // resumed once the browser authenticates. Do not
                        // mutate the coordinator or fence the paired owner
                        // before the browser has authenticated.
                        live.browser_control_ready(
                            device(&snapshot.client),
                            access,
                            snapshot.presentation,
                        )
                        .map_err(error)?;
                        generation = live
                            .workstation()
                            .map(|ws| ws.generation())
                            .ok_or(Unavailable)?;
                    }
                } else if !live
                    .workstation()
                    .is_some_and(|ws| matches!(ws.phase(), Phase::Active | Phase::Detached))
                {
                    return Err(Stale);
                }
                if !want {
                    // Attach the surviving viewer model as soon as the browser
                    // authorization is redeemed, before the paired controller
                    // can disconnect. Later work-attach/continuation reuses
                    // this exact membership without stale authorization.
                    book.ensure_viewer_member(h, &mut live, &snapshot.issuer)
                        .ok_or(Denied)?;
                    generation = live
                        .workstation()
                        .map(|ws| ws.generation())
                        .ok_or(Unavailable)?;
                }
                let secret = token();
                let expires;
                let grant_generation;
                let grant_name;
                {
                    let g = &mut book.grants[index];
                    g.issuer = issuer;
                    g.owns_attachment = false;
                    g.generation = generation;
                    g.token = Some(digest(&secret));
                    g.binding = Some(binding);
                    g.control = want;
                    // For a controller this pass began with the approval.
                    g.join_deadline = Some(if want {
                        controller_auth_deadline(exchanged_at, g.deadline)
                    } else {
                        viewer_join_deadline(exchanged_at, g.deadline)
                    });
                    g.code_expires = None;
                    g.used = Some(now());
                    g.name = name.trim().to_owned();
                    expires = g.expires;
                    grant_generation = g.generation;
                    grant_name = g.name.clone();
                }
                // Exchanging a code alone does not change the audience.
                // Authentication publishes the connected member below.
                Ok(json!({
                    "grant_token": secret,
                    "certificate": h.console.leaf_sha256_hex().ok_or(Denied)?,
                    "expires_at_ms": expires,
                    "host_name": host_name,
                    "generation": grant_generation,
                    "role": role(want),
                    "path": path(peer),
                    "device_name": grant_name,
                    "permissions": {
                        "control": want, "handoff": want, "manage_audience": want,
                        "restart_workstation": want, "end_workstation": want,
                        "clipboard_read": want && rights.clipboard_read, "clipboard_write": want && rights.clipboard_write,
                        "clipboard_image":want && caps.clipboard_image && (rights.clipboard_read || rights.clipboard_write),
                        "files_read": want && rights.files_read && caps.files_download, "files_write": want && rights.files_write,
                        "playback": want && services.playback_available() && rights.peripherals.contains(&wire::PeripheralClass::Playback),
                        // Browser /work/ has no WebRTC inbound microphone ingest yet.
                        "microphone": false
                    },
                    "displays": console::displays(&inv),
                    "shared_folders":shares,
                    "presentations":presentations,
                    "active_presentation_id":services.presentation()
                }))
            }
            Authenticate {
                token,
                generation,
                path: peer,
                control: want,
                ..
            } => {
                let mut index = book
                    .grants
                    .iter()
                    .position(|g| {
                        g.control == want
                            && g.generation == generation
                            && g.token.is_some_and(|s| matches(&token, &s))
                            && active(g)
                            && issuer_authorized(h, g)
                            && super::control(h, &g.client, peer).is_some()
                    })
                    .ok_or(Denied)?;
                // A reload during the local question must neither open another one
                // nor consume the visit. The page can retry after the answer.
                if book.grants[index].awaiting_approval {
                    return Ok(json!({"type":"work-offline"}));
                }
                if book.grants[index].connected {
                    book.pause_browser(h, index);
                }
                let mut snapshot = book.grants[index].clone();
                let mut admitted_holder = None;
                let mut approved_again = false;
                if want
                    && snapshot.owns_attachment
                    && (snapshot.needs_consent || snapshot.presence.needs_approval(moment()))
                {
                    // Exactly the first-visit prompt, with its local-only guard, arming
                    // time and refusal cooldown. No coordinator locks while it is open.
                    let id = snapshot.peer;
                    book.grants[index].needs_consent = true;
                    book.grants[index].awaiting_approval = true;
                    services.close_browser(id);
                    drop(book);
                    drop(live);
                    let answer = snapshot.approval.ask(Instant::now, || {
                        services.approve_browser(&snapshot.issuer, id)
                    });
                    live = self.live.lock().map_err(|_| Unavailable)?;
                    book = self.book.lock().map_err(|_| Unavailable)?;
                    let position = book
                        .grants
                        .iter()
                        .position(|g| g.peer == id && g.awaiting_approval);
                    let Some(position) = position else {
                        services.close_browser(id);
                        return Err(Denied);
                    };
                    index = position;
                    let g = &mut book.grants[index];
                    g.awaiting_approval = false;
                    if h.work_interrupted()
                        || h.stop.load(Ordering::Acquire)
                        || h.restart.load(Ordering::Acquire)
                        || self.ending().is_some()
                        || !issuer_authorized(h, g)
                        || super::control(h, &g.client, peer).is_none()
                        || live.recheck_isolation().is_err()
                        || !live.workstation().is_some_and(|ws| {
                            ws.generation() == generation
                                && ws.validate_attachment(&g.issuer).is_ok()
                        })
                    {
                        services.close_browser(id);
                        return Err(Denied);
                    }
                    if let Err(pause) = answer {
                        services.close_browser(id);
                        let left = pause.until.saturating_duration_since(Instant::now());
                        return Ok(json!({
                            "type":"approval-declined",
                            "code":if pause.unanswered { "approval-expired" } else { "approval-declined" },
                            "retry_after_ms":left.as_micros().div_ceil(1000) as u64
                        }));
                    }
                    if !services.browser_control(&g.issuer, id) {
                        services.close_browser(id);
                        return Err(Denied);
                    }
                    g.needs_consent = false;
                    approved_again = true;
                }
                if want
                    && (book.any_control_grant(Some(snapshot.visit))
                        || !services.browser_control(&snapshot.issuer, snapshot.peer))
                {
                    return Err(Denied);
                }
                if want && !snapshot.owns_attachment {
                    let access = issuer_access(h, &snapshot).ok_or(Denied)?;
                    // It came in time. From here on it gets control or is
                    // closed, also after a question that the PC's user takes
                    // all the time for.
                    book.grants[index].join_deadline = None;
                    snapshot.join_deadline = None;
                    let current_owner = live.workstation().is_some_and(|ws| {
                        ws.generation() == snapshot.generation
                            && snapshot.issuer.role == Role::Control
                            && ws.validate_attachment(&snapshot.issuer).is_ok()
                    });
                    let holder = if current_owner {
                        // Replace the paired attachment with a fresh, distinct
                        // browser control attachment and retire its input,
                        // queued work and channels before publishing.
                        match live.replace_with_browser_controller(
                            &snapshot.issuer,
                            device(&snapshot.client),
                            access,
                            snapshot.presentation,
                        ) {
                            Ok(session) => session.attachment,
                            Err(e) => {
                                services.close_browser(snapshot.peer);
                                return Err(error(e));
                            }
                        }
                    } else {
                        // The paired publisher disconnected or relinquished
                        // between approval and authentication. Admit a fresh
                        // paired identity as a distinct browser holder.
                        if live.previous_presentation(&access)
                            != Some((snapshot.origin.id, snapshot.presentation))
                        {
                            services.close_browser(snapshot.peer);
                            return Err(Stale);
                        }
                        let attempt = match live.begin_browser_resume(
                            device(&snapshot.client),
                            access,
                            snapshot.presentation,
                        ) {
                            Ok(attempt) => attempt,
                            Err(e) => {
                                services.close_browser(snapshot.peer);
                                return Err(error(e));
                            }
                        };
                        let prompt = approval::prompt(h, &mut live, attempt).map_err(|e| {
                            services.close_browser(snapshot.peer);
                            error(e)
                        })?;
                        let answer = if let Some(mut pending) = prompt {
                            // Never hold the coordinator or audience lock while
                            // the local user reads a prompt. Re-find the exact
                            // visit after each wait: revoke, timeout or another
                            // visit changing the list can invalidate its index.
                            book.grants[index].awaiting_approval = true;
                            loop {
                                drop(book);
                                drop(live);
                                butterpollo_win_graphics::timing::wait(Duration::from_millis(10));
                                live = self.live.lock().map_err(|_| Unavailable)?;
                                book = self.book.lock().map_err(|_| Unavailable)?;
                                let current = book.grants.iter().position(|g| {
                                    g.visit == snapshot.visit
                                        && g.awaiting_approval
                                        && !g.connected
                                        && g.token == snapshot.token
                                        && g.issuer == snapshot.issuer
                                        && active(g)
                                        && issuer_authorized(h, g)
                                        && services.browser_control(&g.issuer, g.peer)
                                });
                                let Some(position) = current.filter(|_| {
                                    !h.work_interrupted()
                                        && !h.stop.load(Ordering::Acquire)
                                        && !h.restart.load(Ordering::Acquire)
                                }) else {
                                    let _ = live.cancel_start(attempt);
                                    services.close_browser(snapshot.peer);
                                    return Err(Denied);
                                };
                                if let Poll::Ready(result) = pending.poll(&mut live) {
                                    index = position;
                                    book.grants[index].awaiting_approval = false;
                                    break Some(result.map_err(|e| {
                                        services.close_browser(snapshot.peer);
                                        error(e)
                                    })?);
                                }
                            }
                        } else {
                            None
                        };
                        let current = || {
                            let access = issuer_access(h, &snapshot)?;
                            Some((device(&snapshot.client), access))
                        };
                        match live.complete_paired_start(attempt, answer, current) {
                            Ok(session) => session.attachment,
                            Err(e) => {
                                services.close_browser(snapshot.peer);
                                return Err(error(e));
                            }
                        }
                    };
                    let holder_generation = live
                        .workstation()
                        .map(|ws| ws.generation())
                        .ok_or(Unavailable)?;
                    if holder.generation != holder_generation
                        || !live.workstation().is_some_and(|ws| {
                            ws.generation() == holder_generation
                                && ws.validate_attachment(&holder).is_ok()
                        })
                    {
                        if live
                            .workstation()
                            .is_some_and(|ws| ws.validate_attachment(&holder).is_ok())
                        {
                            let _ = live.disconnect(&holder.device);
                        }
                        services.close_browser(snapshot.peer);
                        return Err(Stale);
                    }
                    if !services.rebind_browser_control(&snapshot.issuer, &holder, snapshot.peer) {
                        if live
                            .workstation()
                            .is_some_and(|ws| ws.validate_attachment(&holder).is_ok())
                        {
                            let _ = live.disconnect(&holder.device);
                        }
                        services.close_browser(snapshot.peer);
                        return Err(Denied);
                    }
                    admitted_holder = Some((holder.clone(), holder_generation));
                    if let Some(session) = live.owned_session().cloned() {
                        services.controller_admitted(&session, &holder);
                    }
                    // Fence every paired control record and its open transport:
                    // the browser's fresh attachment is the only holder.
                    book.fence_paired(&holder);
                } else if !live
                    .workstation()
                    .is_some_and(|ws| matches!(ws.phase(), Phase::Active | Phase::Detached))
                {
                    return Err(Stale);
                } else if !want {
                    // A viewer may authenticate after the paired publisher
                    // disconnected; reuse the membership secured at exchange
                    // or attach one now while the paired attachment is live.
                    book.ensure_viewer_member(h, &mut live, &snapshot.issuer)
                        .ok_or(Denied)?;
                }
                let visit;
                let connection;
                let generation;
                {
                    let g = &mut book.grants[index];
                    if let Some((holder, holder_generation)) = admitted_holder {
                        g.issuer = holder;
                        g.owns_attachment = true;
                        g.generation = holder_generation;
                    }
                    connection = if !want || approved_again {
                        g.presence.admit(moment())
                    } else {
                        g.presence.enter(moment())
                    };
                    g.connected = true;
                    if connection == 1 {
                        *g.last_active.lock().map_err(|_| Unavailable)? = Instant::now();
                    }
                    visit = g.visit;
                    generation = g.generation;
                }
                book.update(h);
                let audience = book.audience(&services.presentation());
                Ok(json!({
                    "type":"work-authenticated",
                    "generation":generation,
                    "visit":visit,
                    "connection":connection,
                    "path":path(peer),
                    "active_presentation_id":services.presentation(),
                    "audience":audience
                }))
            }
            Check(link) | Heartbeat(link) | Message { link, .. } => {
                let visit = link.visit;
                if let Some(g) = book.grants.iter_mut().find(|g| g.visit == visit) {
                    if !g.presence.current(link.connection) {
                        return Ok(json!({"type":"work-replaced"}));
                    }
                    if !g.connected {
                        return Ok(json!({"type":"work-offline"}));
                    }
                    if matches!(cmd, Heartbeat(_)) {
                        // An SDP offer or socket alone proves no desktop is connected.
                        let ready = g.attached && services.browser_ready(g.peer);
                        if !g.presence.heartbeat(link.connection, moment(), ready) {
                            return Ok(json!({"type":"work-offline"}));
                        }
                        if ready && !g.online {
                            g.online = true;
                            book.update(h);
                        }
                        return Ok(Value::Null);
                    }
                }
                let index = book
                    .grants
                    .iter()
                    .position(|g| {
                        g.visit == visit && g.connected && active(g) && issuer_authorized(h, g)
                    })
                    .ok_or(Denied)?;
                let snapshot = book.grants[index].clone();
                let control = if snapshot.control {
                    if !live.workstation().is_some_and(|ws| {
                        ws.generation() == snapshot.generation
                            && ws.validate_attachment(&snapshot.issuer).is_ok()
                    }) || !services.browser_control(&snapshot.issuer, snapshot.peer)
                    {
                        let _ = book.remove_browser_live(h, &mut live, visit);
                        return Err(Denied);
                    }
                    true
                } else {
                    if !live
                        .workstation()
                        .is_some_and(|ws| matches!(ws.phase(), Phase::Active | Phase::Detached))
                    {
                        let _ = book.remove_browser_live(h, &mut live, visit);
                        return Err(Stale);
                    }
                    false
                };
                let deadline = book.grants[index].deadline;
                if let Check(_) = cmd {
                    return Ok(
                        json!({"type":"audience-updated","audience":book.audience(&services.presentation())}),
                    );
                }
                let Message { message, .. } = cmd else {
                    unreachable!()
                };
                let kind = message["type"].as_str().ok_or(Invalid)?;
                if !matches!(kind, "answer" | "ice-candidate")
                    && message["generation"].as_u64() != Some(snapshot.generation)
                {
                    return Err(Stale);
                }
                // Only completed user actions renew the idle timer. Polls,
                // WebRTC signalling, rejected commands and video are passive.
                let record_activity = || {
                    if let Ok(mut instant) = snapshot.last_active.lock() {
                        *instant = Instant::now();
                    }
                };
                match kind {
                    "work-disconnect" => {
                        book.remove_browser_live(h, &mut live, visit)?;
                    }
                    "work-end-session" if control => {
                        live.end(
                            &device(&snapshot.client),
                            snapshot.generation,
                            EndConfirmation::EndConfirmed,
                        )
                        .map_err(error)?;
                        let visits: Vec<u64> = book.grants.iter().map(|g| g.visit).collect();
                        for id in visits {
                            book.remove_browser_force(h, &mut live, id);
                        }
                        return Ok(
                            json!({"type":"workstation-ended","generation":snapshot.generation}),
                        );
                    }
                    "work-restart-session" if control => {
                        self.run(&mut live, Action::RestartApps, || {
                            issuer_authorized(h, &snapshot)
                                && services.browser_control(&snapshot.issuer, snapshot.peer)
                        })?;
                        live.detach().map_err(error)?;
                        let visits: Vec<u64> = book.grants.iter().map(|g| g.visit).collect();
                        for id in visits {
                            book.remove_browser_force(h, &mut live, id);
                        }
                        return Ok(
                            json!({"type":"workstation-restarting","generation":snapshot.generation}),
                        );
                    }
                    "work-handoff" if control => {
                        // Truthful relinquish: confirm only after the holder
                        // attachment (if any) and service decision are released.
                        if !book.remove_browser_live(h, &mut live, visit)? {
                            return Err(Stale);
                        }
                        return Ok(
                            json!({"type":"handoff-complete","generation":snapshot.generation}),
                        );
                    }
                    "work-remove-viewer" | "work-revoke-viewer" if control => {
                        let id = message["visit_id"]
                            .as_str()
                            .and_then(|v| v.parse().ok())
                            .ok_or(Invalid)?;
                        if book.grants.iter().any(|g| g.visit == id && !g.control) {
                            book.remove_browser_live(h, &mut live, id)?;
                        } else {
                            let target = book
                                .visits
                                .iter()
                                .find(|v| v.visit == id && v.member.role == Role::Viewer)
                                .ok_or(Stale)?;
                            if kind == "work-revoke-viewer" {
                                console::revoke_viewer(h, &target.key)?;
                                live.invalidate_access(Some(&target.member.device))
                                    .map_err(error)?;
                            } else {
                                live.stop_sharing_with(&snapshot.issuer, target.member.id)
                                    .map_err(error)?;
                            }
                        }
                        record_activity();
                    }
                    "work-switch-presentation" if control => {
                        use butterpollo_session::workstation::{
                            PresentationTarget, ViewerSharingDecision,
                        };
                        let scope = message["presentation_id"].as_str().ok_or(Invalid)?;
                        let desktop = scope == "desktop";
                        let disconnect = message["disconnect_viewers"].as_bool() == Some(true);
                        let previous = services.presentation();
                        if previous == scope {
                            return Ok(
                                json!({"type":"presentation-changed","generation":snapshot.generation,"presentation_id":scope}),
                            );
                        }
                        let mut decision = None;
                        if desktop {
                            if !services.capabilities().desktop_presentation {
                                return Err(Unavailable);
                            }
                            let live_viewers = book
                                .visits
                                .iter()
                                .filter(|v| !v.fenced && v.member.role == Role::Viewer);
                            let active_browser = book.grants.iter().filter(|g| {
                                g.visit != visit && !g.control && g.connected && active(g)
                            });
                            let audience: std::collections::BTreeSet<_> = live_viewers
                                .clone()
                                .map(|v| v.visit.to_string())
                                .chain(active_browser.map(|g| g.visit.to_string()))
                                .collect();
                            if let Some(approval) = message.get("reauthorize_viewers") {
                                let accepted: std::collections::BTreeSet<String> =
                                    serde_json::from_value(approval.clone())
                                        .map_err(|_| Invalid)?;
                                if disconnect || accepted != audience {
                                    return Err(Denied);
                                }
                                let mut approved: std::collections::BTreeSet<String> =
                                    live_viewers.map(|v| v.member.device.clone()).collect();
                                approved.extend(book.browser_viewer_devices(&live));
                                decision =
                                    Some(ViewerSharingDecision::ReauthorizeViewers(approved));
                            } else if disconnect {
                                decision = Some(ViewerSharingDecision::DisconnectViewers);
                            } else if !audience.is_empty() {
                                return Err(Denied);
                            } else if !book.browser_viewer_devices(&live).is_empty() {
                                // Only pending browser joins hold viewer attachments;
                                // nobody is watching yet, so retire them.
                                decision = Some(ViewerSharingDecision::DisconnectViewers);
                            }
                        }
                        let target = if desktop {
                            PresentationTarget::Desktop
                        } else {
                            PresentationTarget::Apps
                        };
                        if !desktop && scope != "apps" && !scope.starts_with("app-") {
                            return Err(Invalid);
                        }
                        // Validate and stage service selection BEFORE disconnecting viewers or
                        // clearing invitations so any failure leaves audience and state intact.
                        let prepared = services
                            .prepare_presentation(&snapshot.issuer, scope)
                            .map_err(|_| Unavailable)?;
                        live.switch_presentation(&snapshot.issuer, target, decision)
                            .map_err(error)?;
                        services.commit_presentation(prepared);
                        if desktop {
                            // Expire invitations and browser grants issued against the previous
                            // presentation even when no viewer has joined yet.
                            book.finish_desktop_switch(h, Some(visit), disconnect);
                        }
                        book.prune(h, &mut live);
                        book.update(h);
                        record_activity();
                        return Ok(
                            json!({"type":"presentation-changed","generation":snapshot.generation,"presentation_id":scope}),
                        );
                    }
                    "work-switch-display" | "work-configure-display" if control => {
                        use rubylight_native_api::workspace::Orientation;
                        let id = message["display_id"]
                            .as_str()
                            .and_then(|s| s.parse::<u64>().ok())
                            .ok_or(Invalid)?;
                        let mut inv = self.inventory(&live)?;
                        let [panel] = inv.displays.as_slice() else {
                            return Err(Invalid);
                        };
                        if panel.id != id {
                            return Err(Stale);
                        }
                        if kind == "work-configure-display" {
                            let desired = rubylight_native_api::workspace::Display {
                                id,
                                x: panel.x,
                                y: panel.y,
                                primary: panel.primary,
                                width: serde_json::from_value(message["width"].clone())
                                    .map_err(|_| Invalid)?,
                                height: serde_json::from_value(message["height"].clone())
                                    .map_err(|_| Invalid)?,
                                scale_pct: serde_json::from_value(message["scale_percent"].clone())
                                    .map_err(|_| Invalid)?,
                                orientation: match message["orientation"].as_u64() {
                                    Some(0) => Orientation::Landscape,
                                    Some(90) => Orientation::Portrait,
                                    Some(180) => Orientation::LandscapeFlipped,
                                    Some(270) => Orientation::PortraitFlipped,
                                    _ => return Err(Invalid),
                                },
                            };
                            let op = wire::DisplaysOperation::Apply {
                                expected_revision: book.revision,
                                displays: vec![desired],
                            };
                            inv = self.run(&mut live, Action::Displays(op), || {
                                deadline > Instant::now()
                                    && issuer_authorized(h, &snapshot)
                                    && services.browser_control(&snapshot.issuer, snapshot.peer)
                            })?;
                            book.update(h);
                        }
                        record_activity();
                        return Ok(
                            json!({"type":"display-changed","display_id":id.to_string(),"displays":console::displays(&inv)}),
                        );
                    }
                    "work-attach" | "answer" | "ice-candidate" => {
                        if !message["presentation_id"].is_null()
                            && message["presentation_id"] != services.presentation()
                        {
                            return Err(Denied);
                        }
                        let viewer_member = if kind == "work-attach" && !control {
                            book.ensure_viewer_member(h, &mut live, &snapshot.issuer)
                        } else {
                            None
                        };
                        let paired_connected = book.visits.iter().any(|v| {
                            !v.fenced
                                && v.member == snapshot.issuer
                                && v.connected
                                && authorized(h, v)
                        });
                        let owner_live = live
                            .workstation()
                            .is_some_and(|ws| ws.validate_attachment(&snapshot.issuer).is_ok());
                        let startup = kind == "work-attach"
                            && !paired_connected
                            && (control || owner_live || viewer_member.is_some());
                        let last_active = snapshot.last_active.clone();
                        // Keep the original weak grant, including when a new
                        // grant is written while the worker opens the peer.
                        let grant_current = snapshot.grant_current.clone();
                        let expires = snapshot.expires;
                        let presence = snapshot.presence.clone();
                        let current = Arc::new(move || {
                            let at = moment();
                            at.at < deadline
                                && at.wall_ms < expires
                                && presence.live(link.connection, at)
                                && grant_current()
                        });
                        let activity = Arc::new(move || {
                            if let Ok(mut instant) = last_active.lock() {
                                *instant = Instant::now();
                            }
                        });
                        let response = services
                            .clone()
                            .signal(
                                &snapshot.issuer,
                                snapshot.peer,
                                control,
                                current,
                                &message,
                                activity,
                            )
                            .map_err(|_| Unavailable)?;
                        let join_expired = kind == "work-attach"
                            && book
                                .grants
                                .iter()
                                .find(|g| g.visit == visit)
                                .is_none_or(|g| {
                                    !join_open(g.join_deadline, g.attached, Instant::now())
                                });
                        if join_expired {
                            let _ = book.remove_browser_live(h, &mut live, visit);
                            return Err(Denied);
                        }
                        if let Err(e) = live.recheck_isolation().map_err(error).and_then(|_| {
                            if startup {
                                // The signalling path already holds book. Never
                                // re-lock it while opening the first feed.
                                (self.start_browser)(
                                    self,
                                    &mut live,
                                    &snapshot.issuer,
                                    book.preferences.choices(),
                                )
                            } else {
                                Ok(())
                            }
                        }) {
                            let _ = book.remove_browser_live(h, &mut live, visit);
                            return Err(e);
                        }
                        if kind == "work-attach" {
                            book.finish_work_attach(h, &mut live, visit)?;
                            if link.connection == 1 {
                                record_activity();
                            }
                        }
                        return Ok(response.unwrap_or(Value::Null));
                    }
                    _ => return Err(Denied),
                }
                book.prune(h, &mut live);
                Ok(
                    json!({"type":"audience-updated","audience":book.audience(&services.presentation())}),
                )
            }
            Close(_) | Reject(_) | Data { .. } => unreachable!(),
            #[cfg(any(test, feature = "test-support"))]
            TestLapseControl => {
                for g in &mut book.grants {
                    if g.owns_attachment {
                        // Model sleep with no progress on the monotonic clock.
                        g.presence.admit(Moment {
                            at: Instant::now(),
                            wall_ms: now().saturating_sub(30_000),
                        });
                    }
                }
                Ok(Value::Null)
            }
            #[cfg(any(test, feature = "test-support"))]
            TestLapseCodes { slept } => {
                for g in book.grants.iter_mut().filter(|g| g.used.is_none()) {
                    if slept {
                        g.code_expires = Some(now());
                    } else {
                        g.join_deadline = Some(Instant::now());
                    }
                }
                Ok(Value::Null)
            }
            #[cfg(any(test, feature = "test-support"))]
            TestExpireViewerJoins => {
                let at = Instant::now();
                for g in &mut book.grants {
                    if g.used.is_some() && !g.attached && g.join_deadline.is_some() {
                        g.join_deadline = Some(at);
                    }
                }
                book.prune(h, &mut live);
                Ok(Value::Null)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_join_timeout_is_monotonic_and_capped_by_grant_deadline() {
        let base = Instant::now();
        let long_deadline = base + Duration::from_secs(60);
        assert_eq!(
            viewer_join_deadline(base, long_deadline),
            base + VIEWER_JOIN_TIMEOUT
        );
        assert_eq!(
            viewer_join_deadline(base, long_deadline),
            base + Duration::from_secs(30)
        );
        let short_deadline = base + Duration::from_secs(12);
        assert_eq!(viewer_join_deadline(base, short_deadline), short_deadline);
        let exact = base + VIEWER_JOIN_TIMEOUT;
        assert_eq!(viewer_join_deadline(base, exact), exact);
    }

    #[test]
    fn an_unused_code_lapses_after_an_hour_while_a_redeemed_visit_keeps_its_end() {
        let issued = Instant::now();
        let hour = Duration::from_secs(3600);
        let week = issued + Duration::from_secs(u64::from(wire::MAX_BROWSER_SECONDS));
        let live =
            |join_deadline, attached, at| grant_live(2, week, join_deadline, attached, 1, at, true);
        let code = Some(code_deadline(issued, week));
        assert!(live(code, false, issued + hour - Duration::from_millis(1)));
        assert!(!live(code, false, issued + hour));
        // Redeemed in time: a viewer once attached, a controller at once.
        let exchanged = issued + hour - Duration::from_secs(1);
        let viewer = Some(viewer_join_deadline(exchanged, week));
        for (join, attached) in [(viewer, true), (None, false)] {
            assert!(live(join, attached, week - Duration::from_millis(1)));
            assert!(!live(join, attached, week));
        }
        // A short visit's code never outlives the visit.
        let short = issued + Duration::from_secs(u64::from(wire::MIN_BROWSER_SECONDS));
        assert_eq!(code_deadline(issued, short), short);
        assert_eq!(code_expires(1_000, 61_000), 61_000);
    }

    #[test]
    fn an_unused_code_lapses_by_whichever_clock_says_so_first() {
        let (hour, minute) = (3_600_000, 60_000);
        let issued = Instant::now();
        let wall = 50 * hour;
        let week = issued + Duration::from_secs(u64::from(wire::MAX_BROWSER_SECONDS));
        let expires = wall + 7 * 24 * hour;
        let code = Some(code_expires(wall, expires));
        let live = |code: Option<u64>, join, attached, wall_ms, later_ms| {
            let at = issued + Duration::from_millis(later_ms);
            grant_live(
                wall_end(expires, code),
                week,
                join,
                attached,
                wall_ms,
                at,
                true,
            )
        };
        let unused = |wall_ms, later_ms| {
            live(
                code,
                Some(code_deadline(issued, week)),
                false,
                wall_ms,
                later_ms,
            )
        };
        assert!(unused(wall + hour - 1, hour - 1));
        // The PC slept, or its clock was put forward: the monotonic one stood still.
        assert!(!unused(wall + hour, minute));
        assert!(!unused(wall + 30 * hour, minute));
        // Its clock was put back: the monotonic one still counts.
        assert!(unused(wall - 20 * hour, hour - 1));
        assert!(!unused(wall - 20 * hour, hour));
        // A visit the code opened in time goes on through all of that, up to its own end.
        for (join, attached) in [(Some(issued), true), (None, false)] {
            assert!(live(None, join, attached, wall + 30 * hour, minute));
            assert!(live(None, join, attached, wall - 20 * hour, 2 * hour));
            assert!(!live(None, join, attached, expires, minute));
        }
    }

    #[test]
    fn an_approved_controller_has_a_minute_to_sign_in() {
        let approved = Instant::now();
        let week = approved + Duration::from_secs(u64::from(wire::MAX_BROWSER_SECONDS));
        let minute = approved + Duration::from_secs(60);
        let sign_in = Some(controller_auth_deadline(approved, week));
        let live = |join, at| grant_live(2, week, join, false, 1, at, true);
        assert!(live(sign_in, minute - Duration::from_millis(1)));
        assert!(!live(sign_in, minute));
        // Once signed in only the visit's end is left.
        assert!(live(None, week - Duration::from_millis(1)) && !live(None, week));
        let soon = approved + Duration::from_secs(5);
        assert_eq!(controller_auth_deadline(approved, soon), soon);
    }

    #[test]
    fn incomplete_viewer_join_expires_without_shortening_attached_grant_lifetime() {
        let base = Instant::now();
        let deadline = base + Duration::from_secs(60);
        let join = viewer_join_deadline(base, deadline);
        let expires = 1_000_000u64;
        let wall = 500_000u64;
        let live = |at: Instant,
                    attached: bool,
                    join_deadline: Option<Instant>,
                    expires: u64,
                    wall: u64,
                    current: bool| {
            grant_live(
                expires,
                deadline,
                join_deadline,
                attached,
                wall,
                at,
                current,
            )
        };
        // The join window is strictly monotonic and closes at its deadline.
        assert!(live(base, false, Some(join), expires, wall, true));
        assert!(live(
            join - Duration::from_millis(1),
            false,
            Some(join),
            expires,
            wall,
            true
        ));
        assert!(!live(join, false, Some(join), expires, wall, true));
        assert!(!live(
            join + Duration::from_millis(1),
            false,
            Some(join),
            expires,
            wall,
            true
        ));
        // Neither authentication, retries nor polls replace the exchange
        // deadline, so a delayed join after the window is still refused.
        let after_auth = base + Duration::from_secs(5);
        assert!(!live(
            after_auth + VIEWER_JOIN_TIMEOUT,
            false,
            Some(join),
            expires,
            wall,
            true
        ));
        // Once work-attached the original grant lifetime applies.
        assert!(live(
            join + Duration::from_secs(20),
            true,
            Some(join),
            expires,
            wall,
            true
        ));
        assert!(live(
            deadline - Duration::from_millis(1),
            true,
            None,
            expires,
            wall,
            true
        ));
        assert!(!live(deadline, true, None, expires, wall, true));
        // A controller that signed in keeps the original lifetime.
        assert!(live(
            join + Duration::from_secs(20),
            false,
            None,
            expires,
            wall,
            true
        ));
        // Original wall and live-grant fences remain authoritative.
        assert!(!live(base, true, None, expires, expires, true));
        assert!(!live(base, true, None, expires, wall, false));
        assert!(!live(base, true, None, 0, wall, true));
    }
}
