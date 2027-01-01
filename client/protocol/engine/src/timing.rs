//! The active player's timing report. Its lifetime follows the stream, never
//! the menu. A single worker owns requests and cursors on both transports.
mod capture;
mod local;
mod transfer;
use crate::http::{Client, Feature, HostCapabilities, HostClientCanceller, TimingReply};
pub use capture::{Sample, Tap};
pub use nightjar_policy::timing::{Phase, Press, View};
use rubylight_native_api::timing_report::{Action, MAJOR, Request, Status, ZIP_BYTES};
use std::path::PathBuf;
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
    waiting: Option<HostClientCanceller>,
}
impl Ui {
    fn observe(&mut self, s: &Status) {
        self.view = View {
            phase: Some(s.phase),
            consent: s.consent,
            elapsed: s.elapsed_ms,
            remaining: s.remaining_ms,
            bytes: s.bytes,
            partial: s.partial,
            host_only: s.host_only,
            ..Default::default()
        };
        if s.phase != Phase::Ready {
            self.saved = None;
        }
        self.shown = Some(Instant::now());
    }
    fn current(&self) -> View {
        let mut v = self.view;
        let delta = self.shown.map_or(0, |t| t.elapsed().as_millis() as u32);
        if v.phase == Some(Phase::Recording) {
            v.elapsed = v.elapsed.saturating_add(delta).min(1_800_000);
        }
        v.remaining = v.remaining.saturating_sub(delta);
        v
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
        if self.tx.try_send(cmd).is_ok()
            && let Some(wait) = ui.waiting.take()
        {
            wait.cancel();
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
        if let Some(c) = self.channel.get() {
            c.send(Command::End);
        }
    }
}
impl Report {
    pub fn with_tap(tap: Arc<Tap>) -> Self {
        Self {
            tap,
            channel: OnceLock::new(),
        }
    }
    pub fn connect<P: 'static>(&self, pc: &Client<P>, caps: HostCapabilities) {
        let host = pc.detached();
        self.start(move |tap, shared, notifications, rx| {
            if caps.has(Feature::NativeApi)
                && let Ok(list) = host.timing_capabilities()
            {
                let caps = caps.with_native(&list);
                if caps.has(Feature::TimingReport) {
                    run(host, caps, shared, notifications, rx, tap);
                    return;
                }
            }
            local::run(tap, shared, notifications, rx)
        });
    }
    pub fn local(&self) {
        self.start(local::run);
    }
    fn start(
        &self,
        run: impl FnOnce(Arc<Tap>, &Mutex<Ui>, &AtomicU8, Receiver<Command>) + Send + 'static,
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
                    crate::priority::background();
                    run(tap, &shared, &notifications, rx);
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
            3 => c.ui.lock().unwrap().saved.take().map(Event::Saved),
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

fn publish(dir: PathBuf, bytes: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(&dir)?;
    for index in 0..1000 {
        let path = dir.join(if index == 0 {
            "stream-timing.zip".to_owned()
        } else {
            format!("stream-timing-{index}.zip")
        });
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(bytes).and_then(|_| file.flush()) {
                    drop(file);
                    let _ = std::fs::remove_file(path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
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

fn run<P>(
    host: Client<P>,
    caps: HostCapabilities,
    shared: &Mutex<Ui>,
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
    let Ok(TimingReply::State(mut status)) = host.timing_report(&caps, &discover) else {
        return;
    };
    let observe = |s: &Status| {
        let mut ui = shared.lock().unwrap();
        if s.phase == Phase::Recording
            && (ui.view.phase != Some(Phase::Recording) || ui.view.consent != s.consent)
        {
            events.store(if s.consent.is_none() { 1 } else { 2 }, Ordering::Release);
        }
        ui.observe(s);
    };
    let mut transfer = transfer::Transfer::default();
    let mut ending = false;
    let stream = status.stream.clone();
    let attachment = status.attachment;
    observe(&status);
    loop {
        // Never follow a fresh discovery onto another stream after expiry.
        if status.stream != stream || status.attachment != attachment {
            *shared.lock().unwrap() = Ui::default();
            return;
        }
        transfer.observe(&status, &tap);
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
                host.timing_report(&caps, &request(&status, Action::Stop))
            }
            Err(mpsc::TryRecvError::Empty)
                if status.phase == Phase::Recording
                    && let Some(origin) = status.origins.last()
                    && tap.take_reset() =>
            {
                shared.lock().unwrap().waiting.take();
                host.timing_report(
                    &caps,
                    &request(
                        &status,
                        Action::Reset {
                            segment: origin.segment,
                        },
                    ),
                )
            }
            Err(mpsc::TryRecvError::Empty) if let Some(chunk) = transfer.pending(&status) => {
                shared.lock().unwrap().waiting.take();
                let answer = host.timing_report(&caps, &request(&status, Action::Append(chunk)));
                transfer.acknowledged(answer.is_ok());
                answer
            }
            Err(mpsc::TryRecvError::Empty) => {
                if ending && status.phase == Phase::Waiting {
                    return;
                }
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
                shared.lock().unwrap().view.saving = true;
                let bytes = if transfer.stalled() {
                    transfer.local_copy(&status)
                } else {
                    fetch(&host, &caps, &status)
                };
                let file = bytes.and_then(|b| publish(dir, &b).ok());
                let mut ui = shared.lock().unwrap();
                ui.view.saving = false;
                ui.view.failed = file.is_none();
                ui.saved = file;
                events.store(if ui.view.failed { 4 } else { 3 }, Ordering::Release);
                continue;
            }
            Ok(Command::Press(Press::Retry)) if transfer.stalled() => {
                transfer.acknowledged(true);
                continue;
            }
            Ok(Command::Press(Press::Download)) => continue,
            Ok(Command::Press(press)) => {
                host.timing_report(&caps, &request(&status, press.action()))
            }
        };
        match response {
            Err(e) if denied(&e) => {
                *shared.lock().unwrap() = Ui::default();
                events.store(0, Ordering::Release);
                return;
            }
            Ok(TimingReply::State(next)) => {
                status = next;
                observe(&status);
            }
            _ => {
                let mut ui = shared.lock().unwrap();
                ui.view.failed = true;
                ui.saved = None;
                drop(ui);
                std::thread::sleep(Duration::from_secs(2));
                match host.timing_report(&caps, &discover) {
                    Ok(TimingReply::State(next)) => {
                        status = next;
                        observe(&status);
                    }
                    Err(e) if denied(&e) => {
                        *shared.lock().unwrap() = Ui::default();
                        events.store(0, Ordering::Release);
                        return;
                    }
                    _ if ending => return,
                    _ => {}
                }
            }
        }
    }
}

fn fetch<P>(host: &Client<P>, caps: &HostCapabilities, s: &Status) -> Option<Vec<u8>> {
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
mod tests;
