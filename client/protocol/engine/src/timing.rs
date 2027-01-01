//! The active player's timing report. Its lifetime follows the stream, never
//! the menu. A single worker owns requests and cursors on both transports.
use crate::http::{Client, Feature, HostCapabilities, HostClientCanceller, TimingReply};
pub use nightjar_policy::timing::{Phase, Press, View};
use rubylight_native_api::timing_report::{Action, MAJOR, Request, Status, ZIP_BYTES};
use std::path::PathBuf;
mod shares;
use shares::{Lease, publish};
#[cfg(target_os = "ios")]
pub use shares::{clean_previous_shares, share_directory};
use std::sync::atomic::{AtomicU8, Ordering};
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
struct Ui {
    view: View,
    shown: Option<Instant>,
    saved: Option<PathBuf>,
    lease: Option<Lease>,
    handle: u64,
    discarding: bool,
    ending: bool,
    waiting: Option<HostClientCanceller>,
}
impl Ui {
    fn observe(&mut self, s: &Status) {
        let gone = s.phase == Phase::Idle
            && !self.discarding
            && (self.view.gone || self.view.phase == Some(Phase::Ready));
        if s.phase != Phase::Ready || self.handle != s.handle {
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
            // Enable with the collector. Without it a start would promise
            // device data and leave the PC waiting for an upload.
            can_start: false,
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
            return Self::missing();
        }
        v
    }
    fn missing() -> View {
        View {
            gone: true,
            phase: Some(Phase::Idle),
            ..Default::default()
        }
    }
    fn forget(&mut self) {
        let view = if self.view.phase == Some(Phase::Ready) || self.view.gone {
            Self::missing()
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
        if matches!(cmd, Command::End) {
            ui.ending = true;
        }
        let discard = matches!(cmd, Command::Press(Press::Discard) | Command::End);
        let save = matches!(cmd, Command::Save(_));
        if save && (ui.view.saving || ui.discarding || ui.current().phase != Some(Phase::Ready)) {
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
            Err(mpsc::TrySendError::Full(_)) => ui.view.failed = true,
        }
    }
}

#[derive(Default)]
pub struct Report {
    channel: OnceLock<Channel>,
}
impl Drop for Report {
    fn drop(&mut self) {
        if let Some(c) = self.channel.get() {
            c.send(Command::End);
        }
    }
}
impl Report {
    pub fn connect<P: 'static>(&self, pc: &Client<P>, caps: impl Into<Option<HostCapabilities>>) {
        let caps = caps.into();
        self.channel.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel(4);
            let host = pc.detached();
            let ui = Arc::new(Mutex::new(Ui::default()));
            let shared = ui.clone();
            let events = Arc::new(AtomicU8::default());
            let notifications = events.clone();
            let _ = std::thread::Builder::new()
                .name("timing-client".into())
                .spawn(move || {
                    let _clear = OnExit(&shared);
                    let mut delay = 1;
                    let caps = if let Some(caps) = caps {
                        caps
                    } else {
                        loop {
                            if let Ok(info) = host.server_info_https() {
                                break info.capabilities;
                            }
                            if !retry(&rx, &mut delay) {
                                return;
                            }
                        }
                    };
                    if !caps.has(Feature::NativeApi) {
                        return;
                    }
                    delay = 1;
                    loop {
                        match host.timing_capabilities() {
                            Ok(list) => {
                                let caps = caps.with_native(&list);
                                if caps.has(Feature::TimingReport) {
                                    run(host, caps, &shared, &notifications, rx);
                                }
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
                (!ui.discarding && ui.current().phase == Some(Phase::Ready))
                    .then_some(Event::Saved(path))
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
fn unavailable(error: &crate::http::Error) -> bool {
    use crate::http::Error;
    matches!(
        error,
        Error::NotPaired
            | Error::NotFound(_)
            | Error::Api {
                status: 401 | 403 | 404,
                ..
            }
            | Error::Status {
                code: 401 | 403 | 404,
                ..
            }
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

fn request(s: &Status, action: Action) -> Request {
    Request {
        version: MAJOR,
        stream: s.stream.clone(),
        attachment: s.attachment,
        handle: s.handle,
        action,
    }
}

fn run<P>(
    host: Client<P>,
    caps: HostCapabilities,
    shared: &Mutex<Ui>,
    events: &AtomicU8,
    rx: Receiver<Command>,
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
        if let Ok(TimingReply::State(s)) = host.timing_report(&caps, &discover) {
            break s;
        }
        if !retry(&rx, &mut delay) {
            return;
        }
    };
    delay = 1;
    let observe = |s: &Status| {
        let mut ui = shared.lock().unwrap();
        if s.phase == Phase::Recording
            && (ui.view.phase != Some(Phase::Recording) || ui.view.consent != s.consent)
        {
            let ask = s.consent.is_none() && ui.view.can_start;
            events.store(if ask { 1 } else { 2 }, Ordering::Release);
        }
        ui.observe(s);
    };
    observe(&status);
    loop {
        let wait = host.detached();
        let cmd = {
            let mut ui = shared.lock().unwrap();
            let cmd = rx.try_recv();
            if matches!(cmd, Err(mpsc::TryRecvError::Empty)) {
                ui.waiting = Some(wait.canceller());
            }
            cmd
        };
        let response = match cmd {
            Ok(Command::End) | Err(mpsc::TryRecvError::Disconnected) => return,
            Err(mpsc::TryRecvError::Empty) => {
                let mut call = discover.clone();
                call.action = Action::Wait {
                    revision: status.revision,
                };
                let answer = wait.timing_report(&caps, &call);
                if shared.lock().unwrap().waiting.take().is_none() {
                    continue;
                }
                answer
            }
            Ok(Command::Save(dir)) => {
                let mobile = cfg!(any(target_os = "android", target_os = "ios"));
                let mut file = fetch(&host, &caps, &status).and_then(|b| {
                    if mobile {
                        publish(dir, &b).ok()
                    } else {
                        shares::save(dir, &b).ok()
                    }
                });
                let mut ui = shared.lock().unwrap();
                ui.view.saving = false;
                if ui.discarding || ui.current().phase != Some(Phase::Ready) {
                    drop(ui);
                    if mobile && let Some(path) = file {
                        let _ = std::fs::remove_file(path);
                    }
                    continue;
                }
                if mobile && let Some(path) = &file {
                    ui.lease = Lease::new(path.clone(), ui.current().remaining).ok();
                    if ui.lease.is_none() {
                        file = None;
                    }
                }
                ui.view.failed = file.is_none();
                ui.saved = file;
                events.store(if ui.view.failed { 4 } else { 3 }, Ordering::Release);
                continue;
            }
            Ok(Command::Press(Press::Download)) => continue,
            Ok(Command::Press(press)) => {
                host.timing_report(&caps, &request(&status, press.action()))
            }
        };
        match response {
            Ok(TimingReply::State(next)) => {
                delay = 1;
                status = next;
                observe(&status);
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
                // Commands arriving during rediscovery are kept in the bounded
                // queue. Only replay them against the very same attachment.
                let pending = (status.stream.clone(), status.attachment, status.handle);
                loop {
                    std::thread::sleep(backoff(&mut delay));
                    if shared.lock().unwrap().ending {
                        return;
                    }
                    match host.timing_report(&caps, &discover) {
                        Ok(TimingReply::State(next)) => {
                            if (&next.stream, next.attachment, next.handle)
                                != (&pending.0, pending.1, pending.2)
                            {
                                while let Ok(cmd) = rx.try_recv() {
                                    if matches!(cmd, Command::End) {
                                        return;
                                    }
                                }
                            }
                            status = next;
                            observe(&status);
                            break;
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

fn fetch<P>(host: &Client<P>, caps: &HostCapabilities, s: &Status) -> Option<Vec<u8>> {
    if s.phase != Phase::Ready || !(1..=ZIP_BYTES).contains(&(s.bytes as usize)) {
        return None;
    }
    let mut bytes = Vec::with_capacity(s.bytes as usize);
    while bytes.len() < s.bytes as usize {
        let call = request(
            s,
            Action::Fetch {
                offset: bytes.len() as u32,
            },
        );
        let TimingReply::Bytes(chunk) = host.timing_report(caps, &call).ok()? else {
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
