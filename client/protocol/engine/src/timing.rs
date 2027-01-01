//! The active player's timing report. Its lifetime follows the stream, never
//! the menu. A single worker owns requests and cursors on both transports.
mod capture;
mod local;
mod shares;
mod transfer;
use crate::http::{Client, Feature, HostCapabilities, TimingReply};
pub use capture::{Sample, Tap};
pub use nightjar_policy::timing::{Phase, Press, View};
use rubylight_native_api::timing_report::{Action, MAJOR, Request, Status, ZIP_BYTES};
use shares::{Lease, publish};
#[cfg(target_os = "ios")]
pub use shares::{clean_previous_shares, share_directory};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

struct Cancel(Box<dyn FnOnce() + Send>);
impl Cancel {
    fn cancel(self) {
        (self.0)();
    }
}

trait Peer: Send + 'static {
    fn detached(&self) -> Self;
    fn canceller(&self) -> Cancel;
    fn timing_report(&self, request: &Request) -> Result<TimingReply, crate::http::Error>;
}

struct HttpPeer<P>(Client<P>, HostCapabilities);
impl<P: 'static> Peer for HttpPeer<P> {
    fn detached(&self) -> Self {
        Self(self.0.detached(), self.1.clone())
    }
    fn canceller(&self) -> Cancel {
        let cancel = self.0.canceller();
        Cancel(Box::new(move || cancel.cancel()))
    }
    fn timing_report(&self, request: &Request) -> Result<TimingReply, crate::http::Error> {
        self.0.timing_report(&self.1, request)
    }
}

#[derive(Default)]
struct Ui {
    view: View,
    shown: Option<Instant>,
    saved: Option<PathBuf>,
    lease: Option<Lease>,
    handle: u64,
    discarding: bool,
    ending: bool,
    waiting: Option<Cancel>,
}
impl Ui {
    fn can_save(v: View) -> bool {
        v.phase == Some(Phase::Ready) || (v.phase == Some(Phase::Waiting) && v.failed)
    }
    fn observe(&mut self, s: &Status, stalled: bool) {
        let gone = s.phase == Phase::Idle
            && !self.discarding
            && (self.view.gone || self.view.phase == Some(Phase::Ready));
        let failed = stalled && s.phase == Phase::Waiting;
        let keep_saved = self.handle == s.handle && (s.phase == Phase::Ready || failed);
        if !keep_saved {
            self.saved = None;
            self.lease = None;
        }
        self.discarding = false;
        self.handle = s.handle;
        self.view = View {
            phase: Some(s.phase),
            consent: s.consent,
            elapsed: s.elapsed_ms,
            remaining: s.remaining_ms,
            bytes: s.bytes,
            partial: s.partial,
            host_only: s.host_only,
            gone,
            can_start: true,
            failed,
            ..Default::default()
        };
        self.shown = Some(Instant::now());
    }
    fn current(&self) -> View {
        let mut v = self.view;
        let delta = self.shown.map_or(0, |t| t.elapsed().as_millis() as u32);
        if v.phase == Some(Phase::Recording) {
            v.elapsed = v.elapsed.saturating_add(delta).min(1_800_000);
        }
        v.remaining = v.remaining.saturating_sub(delta);
        if v.phase == Some(Phase::Ready) && v.remaining == 0 {
            return Self::missing(v.local, v.can_start);
        }
        v
    }
    fn missing(local: bool, can_start: bool) -> View {
        View {
            gone: true,
            local,
            can_start,
            phase: Some(Phase::Idle),
            ..Default::default()
        }
    }
    fn forget(&mut self) {
        let view = if self.view.phase == Some(Phase::Ready) || self.view.gone {
            Self::missing(self.view.local, false)
        } else {
            View::default()
        };
        *self = Self {
            view,
            ending: self.ending,
            ..Default::default()
        };
    }
}
enum Command {
    Press(Press),
    Save(PathBuf),
    End,
}
struct Channel {
    tx: SyncSender<Command>,
    ui: Arc<Mutex<Ui>>,
    events: Arc<AtomicU8>,
}
impl Channel {
    fn send(&self, cmd: Command) {
        let mut ui = self.ui.lock().unwrap();
        let end = matches!(cmd, Command::End);
        if end {
            ui.ending = true;
        }
        let discard = matches!(cmd, Command::Press(Press::Discard) | Command::End);
        let save = matches!(cmd, Command::Save(_));
        if save && (ui.view.saving || ui.discarding || !Ui::can_save(ui.current())) {
            return;
        }
        match self.tx.try_send(cmd) {
            Ok(()) => {
                if discard {
                    ui.discarding = true;
                    ui.saved = None;
                    ui.lease = None;
                    self.events.store(0, Ordering::Release);
                }
                if save {
                    ui.view.saving = true;
                }
                if let Some(wait) = ui.waiting.take() {
                    wait.cancel();
                }
            }
            Err(mpsc::TrySendError::Disconnected(_)) => *ui = Ui::default(),
            Err(mpsc::TrySendError::Full(_)) => {
                if end {
                    ui.discarding = true;
                    ui.saved = None;
                    ui.lease = None;
                    self.events.store(0, Ordering::Release);
                    if let Some(wait) = ui.waiting.take() {
                        wait.cancel();
                    }
                } else {
                    ui.view.failed = true;
                }
            }
        }
    }
}

#[derive(Default)]
pub struct Report {
    channel: OnceLock<Channel>,
    pub tap: Arc<Tap>,
}
impl Drop for Report {
    fn drop(&mut self) {
        self.end();
    }
}
impl Report {
    pub fn with_tap(tap: Arc<Tap>) -> Self {
        Self {
            tap,
            channel: OnceLock::new(),
        }
    }
    pub fn connect<P: 'static>(&self, pc: &Client<P>, caps: impl Into<Option<HostCapabilities>>) {
        let caps = caps.into();
        let host = pc.detached();
        self.start(move |tap, shared, notifications, rx| {
            let mut delay = 1;
            let caps = if let Some(caps) = caps {
                caps
            } else {
                loop {
                    match host.server_info_https() {
                        Ok(info) => break info.capabilities,
                        Err(e) if denied(&e) => return,
                        Err(_) => {
                            if !retry(&rx, &mut delay) {
                                return;
                            }
                        }
                    }
                }
            };
            if !caps.has(Feature::NativeApi) {
                local::run(tap, shared, notifications, rx);
                return;
            }
            delay = 1;
            loop {
                match host.timing_capabilities() {
                    Ok(list) => {
                        let caps = caps.with_native(&list);
                        if caps.has(Feature::TimingReport) {
                            run(HttpPeer(host, caps), shared, notifications, rx, tap);
                        } else {
                            local::run(tap, shared, notifications, rx);
                        }
                        return;
                    }
                    Err(e) if denied(&e) => return,
                    Err(e) if unavailable(&e) => {
                        local::run(tap, shared, notifications, rx);
                        return;
                    }
                    Err(_) => {
                        if !retry(&rx, &mut delay) {
                            return;
                        }
                    }
                }
            }
        });
    }
    pub fn local(&self) {
        self.start(local::run);
    }
    fn start(
        &self,
        worker: impl FnOnce(Arc<Tap>, &Arc<Mutex<Ui>>, &AtomicU8, Receiver<Command>) + Send + 'static,
    ) {
        self.channel.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel(4);
            let tap = self.tap.clone();
            let ui = Arc::new(Mutex::new(Ui::default()));
            let shared = ui.clone();
            let events = Arc::new(AtomicU8::default());
            let notifications = events.clone();
            let _ = std::thread::Builder::new()
                .name("timing-client".into())
                .spawn(move || {
                    let _clear = OnExit(&shared);
                    crate::priority::background();
                    worker(tap, &shared, &notifications, rx);
                });
            Channel { tx, ui, events }
        });
    }
    pub fn view(&self) -> View {
        self.channel
            .get()
            .map_or_else(View::default, |c| c.ui.lock().unwrap().current())
    }
    pub fn press(&self, press: Press) {
        if let Some(c) = self.channel.get() {
            c.send(Command::Press(press));
        }
    }
    pub fn save(&self, dir: PathBuf) {
        if let Some(c) = self.channel.get() {
            c.send(Command::Save(dir));
        }
    }
    /// Freeze an active recording when the app enters the background. Leave an
    /// already ready report intact so opening the share sheet never clears it.
    pub fn stop_for_background(&self) {
        let Some(c) = self.channel.get() else {
            return;
        };
        if c.ui.lock().unwrap().current().phase == Some(Phase::Recording) {
            c.send(Command::Press(Press::Stop));
        }
    }
    pub fn end(&self) {
        if let Some(c) = self.channel.get() {
            c.send(Command::End);
        }
    }
    /// Only read the mutex after a notification. Never poll a socket or touch
    /// the file system to find out whether there is something to announce.
    pub fn event(&self) -> Option<Event> {
        let c = self.channel.get()?;
        if c.events.load(Ordering::Relaxed) == 0 {
            return None;
        }
        match c.events.swap(0, Ordering::Acquire) {
            1 => Some(Event::Consent),
            2 => Some(Event::Recording),
            3 => {
                let mut ui = c.ui.lock().unwrap();
                let path = ui.saved.take()?;
                (!ui.discarding && Ui::can_save(ui.current())).then_some(Event::Saved(path))
            }
            4 => Some(Event::Failed),
            _ => None,
        }
    }
}

pub enum Event {
    Consent,
    Recording,
    Saved(PathBuf),
    Failed,
}

struct OnExit<'a>(&'a Mutex<Ui>);
impl Drop for OnExit<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Ui::default();
    }
}
fn denied(error: &crate::http::Error) -> bool {
    use crate::http::Error;
    matches!(
        error,
        Error::NotPaired
            | Error::Status {
                code: 401 | 403,
                ..
            }
            | Error::Api {
                status: 401 | 403,
                ..
            }
    )
}
fn unavailable(error: &crate::http::Error) -> bool {
    use crate::http::Error;
    denied(error)
        || matches!(
            error,
            Error::NotFound(_)
                | Error::Api { status: 404, .. }
                | Error::Status { code: 404, .. }
        )
}
fn backoff(delay: &mut u64) -> Duration {
    let wait = Duration::from_secs(*delay);
    *delay = (*delay * 2).min(15);
    wait
}
fn retry(rx: &Receiver<Command>, delay: &mut u64) -> bool {
    let wait = backoff(delay);
    !matches!(
        rx.recv_timeout(wait),
        Ok(Command::End) | Err(mpsc::RecvTimeoutError::Disconnected)
    )
}
fn retry_delay(delay: &mut u64) -> Duration {
    let wait = backoff(delay);
    #[cfg(test)]
    {
        let _ = wait;
        Duration::from_millis(20)
    }
    #[cfg(not(test))]
    wait
}
fn store_file(
    dir: PathBuf,
    bytes: Option<Vec<u8>>,
    shared: &Mutex<Ui>,
    events: &AtomicU8,
    keep_failed: bool,
) {
    let mobile = cfg!(any(target_os = "android", target_os = "ios"));
    let mut file = bytes.and_then(|b| {
        if mobile {
            publish(dir, &b).ok()
        } else {
            shares::save(dir, &b).ok()
        }
    });
    let mut ui = shared.lock().unwrap();
    ui.view.saving = false;
    if ui.discarding || !Ui::can_save(ui.current()) {
        drop(ui);
        if mobile && let Some(path) = file {
            let _ = std::fs::remove_file(path);
        }
        return;
    }
    if mobile && let Some(path) = &file {
        ui.lease = Lease::new(path.clone(), ui.current().remaining).ok();
        if ui.lease.is_none() {
            file = None;
        }
    }
    ui.view.failed = file.is_none() || keep_failed;
    ui.saved = file;
    events.store(if ui.saved.is_none() { 4 } else { 3 }, Ordering::Release);
}

fn request(s: &Status, action: Action) -> Request {
    Request {
        version: MAJOR,
        stream: s.stream.clone(),
        attachment: s.attachment,
        handle: s.handle,
        action,
    }
}

fn run<P: Peer>(
    host: P,
    shared: &Arc<Mutex<Ui>>,
    events: &AtomicU8,
    rx: Receiver<Command>,
    tap: Arc<Tap>,
) {
    let discover = Request {
        version: MAJOR,
        stream: String::new(),
        attachment: 0,
        handle: 0,
        action: Action::Status,
    };
    let mut delay = 1;
    let mut status = loop {
        match host.timing_report(&discover) {
            Ok(TimingReply::State(s)) => break s,
            Err(e) if unavailable(&e) => return,
            _ => {
                if !retry(&rx, &mut delay) {
                    return;
                }
            }
        }
    };
    delay = 1;
    let observe = |s: &Status, stalled: bool| {
        let mut ui = shared.lock().unwrap();
        let notify = s.phase == Phase::Recording
            && (ui.view.phase != Some(Phase::Recording) || ui.view.consent != s.consent);
        ui.observe(s, stalled);
        if notify {
            let ask = s.consent.is_none() && ui.view.can_start;
            events.store(if ask { 1 } else { 2 }, Ordering::Release);
        }
    };
    let mut transfer = transfer::Transfer::default();
    let wake_ui = shared.clone();
    let on_reset: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Some(wait) = wake_ui.lock().unwrap().waiting.take() {
            wait.cancel();
        }
    });
    let mut ending = false;
    let stream = status.stream.clone();
    let attachment = status.attachment;
    observe(&status, false);
    loop {
        if shared.lock().unwrap().ending {
            ending = true;
        }
        // Never follow a fresh discovery onto another stream after expiry.
        if status.stream != stream || status.attachment != attachment {
            *shared.lock().unwrap() = Ui::default();
            return;
        }
        transfer.observe(&status, &tap, Some(&on_reset));
        if ending
            && !matches!(
                status.phase,
                Phase::Recording | Phase::Draining | Phase::Waiting
            )
        {
            return;
        }
        if transfer.stalled() {
            if ending {
                return;
            }
            shared.lock().unwrap().view.failed = true;
        }
        let wait = host.detached();
        let cmd = {
            let mut ui = shared.lock().unwrap();
            let cmd = if ending {
                Err(mpsc::TryRecvError::Empty)
            } else {
                rx.try_recv()
            };
            if matches!(cmd, Err(mpsc::TryRecvError::Empty)) {
                ui.waiting = Some(wait.canceller());
            }
            cmd
        };
        let response = match cmd {
            Ok(Command::End) | Err(mpsc::TryRecvError::Disconnected) => {
                if status.consent != Some(true)
                    || !matches!(
                        status.phase,
                        Phase::Recording | Phase::Draining | Phase::Waiting
                    )
                {
                    return;
                }
                ending = true;
                if status.phase != Phase::Recording {
                    continue;
                }
                host.timing_report(&request(&status, Action::Stop))
            }
            Err(mpsc::TryRecvError::Empty)
                if status.phase == Phase::Recording
                    && let Some(origin) = status.origins.last()
                    && tap.take_reset() =>
            {
                shared.lock().unwrap().waiting.take();
                host.timing_report(&request(
                    &status,
                    Action::Reset {
                        segment: origin.segment,
                    },
                ))
            }
            Err(mpsc::TryRecvError::Empty) if let Some(chunk) = transfer.pending(&status) => {
                shared.lock().unwrap().waiting.take();
                match host.timing_report(&request(&status, Action::Append(chunk))) {
                    Ok(TimingReply::State(next)) => {
                        transfer.acknowledged(true);
                        delay = 1;
                        status = next;
                        observe(&status, false);
                        continue;
                    }
                    Err(e) if denied(&e) => {
                        shared.lock().unwrap().forget();
                        events.store(0, Ordering::Release);
                        return;
                    }
                    _ => {
                        transfer.acknowledged(false);
                        if transfer.stalled() {
                            if ending {
                                return;
                            }
                            shared.lock().unwrap().view.failed = true;
                            continue;
                        }
                        // Retry the chunk directly without blocking UI commands.
                        match rx.recv_timeout(retry_delay(&mut delay)) {
                            Ok(Command::End) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                                ending = true;
                            }
                            Ok(Command::Save(dir)) => {
                                store_file(
                                    dir,
                                    transfer.local_copy(&status),
                                    shared,
                                    events,
                                    true,
                                );
                            }
                            Ok(Command::Press(Press::Discard)) => {
                                if let Ok(TimingReply::State(next)) =
                                    host.timing_report(&request(&status, Action::Discard))
                                {
                                    status = next;
                                    observe(&status, false);
                                } else {
                                    transfer = transfer::Transfer::default();
                                    shared.lock().unwrap().forget();
                                    events.store(0, Ordering::Release);
                                }
                            }
                            Ok(Command::Press(Press::HostOnly)) => {
                                if let Ok(TimingReply::State(next)) =
                                    host.timing_report(&request(&status, Action::HostOnly))
                                {
                                    status = next;
                                    observe(&status, false);
                                }
                            }
                            _ => {}
                        }
                        continue;
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                if ending && status.phase == Phase::Waiting {
                    return;
                }
                let mut call = discover.clone();
                call.action = Action::Wait {
                    revision: status.revision,
                };
                let answer = wait.timing_report(&call);
                if shared.lock().unwrap().waiting.take().is_none() {
                    continue;
                }
                answer
            }
            Ok(Command::Save(dir)) => {
                let local = status.phase == Phase::Waiting;
                let bytes = if local {
                    transfer.local_copy(&status)
                } else {
                    fetch(&host, &status)
                };
                store_file(dir, bytes, shared, events, local);
                continue;
            }
            Ok(Command::Press(Press::Retry)) if transfer.stalled() => {
                transfer.acknowledged(true);
                delay = 1;
                let mut ui = shared.lock().unwrap();
                ui.view.failed = false;
                ui.saved = None;
                ui.lease = None;
                continue;
            }
            Ok(Command::Press(Press::Download)) => continue,
            Ok(Command::Press(press)) => host.timing_report(&request(&status, press.action())),
        };
        match response {
            Err(e) if denied(&e) => {
                shared.lock().unwrap().forget();
                events.store(0, Ordering::Release);
                return;
            }
            Ok(TimingReply::State(next)) => {
                delay = 1;
                status = next;
                observe(&status, transfer.stalled());
            }
            failed => {
                let mut ui = shared.lock().unwrap();
                if failed.as_ref().is_err_and(unavailable) || ui.current().gone {
                    ui.forget();
                    events.store(0, Ordering::Release);
                } else {
                    ui.view.failed = true;
                }
                drop(ui);
                if ending {
                    return;
                }
                // Wait on commands while polling for the host so Device-only export,
                // Retry, Discard and End never hang while the PC is unreachable.
                let pending = (status.stream.clone(), status.attachment, status.handle);
                loop {
                    if shared.lock().unwrap().ending {
                        return;
                    }
                    match rx.recv_timeout(retry_delay(&mut delay)) {
                        Ok(Command::End) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Ok(Command::Save(dir)) if status.phase == Phase::Waiting => {
                            store_file(dir, transfer.local_copy(&status), shared, events, true);
                            continue;
                        }
                        Ok(Command::Save(_)) => {
                            store_file(PathBuf::new(), None, shared, events, false);
                            continue;
                        }
                        Ok(Command::Press(Press::Retry)) if transfer.stalled() => {
                            transfer.acknowledged(true);
                            delay = 1;
                            let mut ui = shared.lock().unwrap();
                            ui.view.failed = false;
                            ui.saved = None;
                            ui.lease = None;
                            break;
                        }
                        Ok(Command::Press(Press::Discard)) => {
                            if let Ok(TimingReply::State(next)) =
                                host.timing_report(&request(&status, Action::Discard))
                            {
                                status = next;
                                observe(&status, false);
                                break;
                            }
                            transfer = transfer::Transfer::default();
                            shared.lock().unwrap().forget();
                            events.store(0, Ordering::Release);
                            continue;
                        }
                        Ok(Command::Press(_)) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    if shared.lock().unwrap().ending {
                        return;
                    }
                    match host.timing_report(&discover) {
                        Ok(TimingReply::State(next)) => {
                            if (&next.stream, next.attachment) != (&pending.0, pending.1) {
                                *shared.lock().unwrap() = Ui::default();
                                return;
                            }
                            if next.handle != pending.2 {
                                while let Ok(cmd) = rx.try_recv() {
                                    if matches!(cmd, Command::End) {
                                        return;
                                    }
                                }
                            }
                            delay = 1;
                            status = next;
                            observe(&status, transfer.stalled());
                            break;
                        }
                        Err(e) if denied(&e) => {
                            shared.lock().unwrap().forget();
                            events.store(0, Ordering::Release);
                            return;
                        }
                        Err(e) if unavailable(&e) => {
                            shared.lock().unwrap().forget();
                            events.store(0, Ordering::Release);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

fn fetch<P: Peer>(host: &P, s: &Status) -> Option<Vec<u8>> {
    if s.phase != Phase::Ready || !(1..=ZIP_BYTES).contains(&(s.bytes as usize)) {
        return None;
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(s.bytes as usize).ok()?;
    while bytes.len() < s.bytes as usize {
        let call = request(
            s,
            Action::Fetch {
                offset: bytes.len() as u32,
            },
        );
        let TimingReply::Bytes(chunk) = host.timing_report(&call).ok()? else {
            return None;
        };
        if chunk.is_empty() || bytes.len() + chunk.len() > s.bytes as usize {
            return None;
        }
        bytes.extend(chunk);
    }
    Some(bytes)
}

#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;
