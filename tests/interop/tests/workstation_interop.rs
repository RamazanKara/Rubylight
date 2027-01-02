//! Nightjar's paired native requests and private Work connection against the
//! host runtime. Only the child desktop, its services and window pixels are synthetic.
#[path = "workstation_interop/bulk.rs"]
mod bulk;
mod common;
#[cfg(target_os = "linux")]
#[path = "workstation_interop/linux.rs"]
mod linux;

use anyhow::Result;
use api::{AttachmentTicket, SessionAction, SessionReply, WorkPhase};
use butterpollo_gamestream::reconnect_harness::{Harness, until};
use butterpollo_session::{native::VIEW, workstation as host};
use butterpollo_stream::{
    tls,
    workstation::{
        WorkstationRuntime,
        recovery::{Mutation, Outcome, Recovery},
        runtime::Management,
        worker::{self, Action, Inventory},
    },
};
use host::{
    access::Grant,
    child::{ChildDesktop, ChildSessions},
    provider::{ProviderFrame, ProviderSession},
};
use nightjar_core::{
    http::{
        HostClient,
        native_api::{error::ErrorCode, workstation as api},
    },
    work_clipboard::{Access, Revision},
    work_connection::{self, Channels, ConnectError, Error, Event, Service, WorkTlsConfig},
};
use nightjar_policy::workstation::{
    AttachmentResponse, AttachmentResult, FrameStamp, Phase, PresentationId, Role, Scope,
    WorkOffer,
    windows::{
        Incarnation, Rect, Surface, SurfaceFrame, SurfaceKey, SurfaceKind, SurfaceSnapshot,
        WindowController, WindowId,
    },
};
use serde_json::{Value, json};
use std::{
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn evidence(sample: u64) -> host::IsolationEvidence {
    host::IsolationEvidence {
        sample,
        session: host::SessionEvidence {
            target: host::SessionIdentity {
                provider: "interop".into(),
                session_id: 2,
                account: "test".into(),
                logon_id: 3,
                desktop: "default".into(),
                worker_pid: 4,
                worker_created: 5,
            },
            console_session_id: 1,
            console_account: "test".into(),
            target_active: true,
            console_active: true,
        },
        media: host::MediaBoundary {
            display_lease: 1,
            audio_lease: 2,
            display_bound: true,
            audio_bound: true,
        },
        input: host::InputBoundary {
            desktop_lease: 3,
            targets_worker: true,
            console_isolated: true,
            supported: true,
        },
        clipboard: host::ClipboardBoundary {
            clipboard_lease: 4,
            isolated: true,
        },
        device: host::DeviceBoundary {
            device_lease: 5,
            isolated: true,
        },
    }
}

struct Desktop;
impl ChildDesktop for Desktop {
    fn connect(&mut self, _: u64) -> worker::Result<ChildSessions> {
        Ok(ChildSessions {
            parent: 1,
            child: 2,
        })
    }

    fn recheck(&mut self, generation: u64) -> worker::Result<ChildSessions> {
        self.connect(generation)
    }

    fn pinned_worker(&self, _: u64) -> worker::Result<Option<host::SessionEvidence>> {
        Ok(Some(evidence(1).session))
    }

    fn end(&mut self, _: u64) -> worker::Result<()> {
        Ok(())
    }
}

struct WorkerPause {
    started: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
}

/// What the synthetic windows report about the control that has input.
#[derive(Default)]
struct InputTargetState {
    checks: AtomicU64,
    lost: AtomicBool,
}

#[derive(Clone, Copy, Debug)]
enum FileRefusal {
    NoLongerOffered,
    FolderNotShared,
}

#[derive(Default)]
struct Child {
    sample: AtomicU64,
    terminal: AtomicBool,
    second: AtomicU64,
    image: AtomicBool,
    uploaded: AtomicBool,
    downloaded: AtomicBool,
    pause_stat: std::sync::Mutex<Option<WorkerPause>>,
    browser_approved: AtomicBool,
    interrupted: AtomicBool,
    stopped: AtomicBool,
    /// Holds the sign-out until a test lets it go on.
    slow_end: std::sync::Mutex<Option<WorkerPause>>,
    fail_end: AtomicBool,
    multi_video: AtomicBool,
    /// The windows that are open, if not both.
    open_windows: std::sync::Mutex<Option<Vec<u64>>>,
    /// How often the list of windows still fails.
    failing_lists: AtomicU64,
    pause_second_encode: Arc<std::sync::Mutex<Option<WorkerPause>>>,
    resume_on_bind: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
    only_second_window: AtomicBool,
    fail_first_window: Arc<AtomicBool>,
    /// Window 45 is a dialog of the program with window 42.
    dialog_closes: Arc<AtomicBool>,
    refuse_second_window: AtomicBool,
    refuse_opens: AtomicU64,
    /// How many windows were opened for streaming so far.
    opened: AtomicU64,
    /// What happens in the workstation while the next window is opened.
    while_opening: std::sync::Mutex<Option<Happens>>,
    input_target: Arc<InputTargetState>,
    file_refusal: std::sync::Mutex<Option<FileRefusal>>,
    clip_revision: AtomicU64,
    clipboard_polls: AtomicU64,
    pasted_text: std::sync::Mutex<Vec<String>>,
    /// Text on the workstation's clipboard, once a test uses it.
    copied_text: std::sync::Mutex<Option<String>>,
    /// How often another program still keeps the clipboard from being opened.
    clipboard_busy: AtomicU64,
    delivered_input: Arc<std::sync::Mutex<Vec<host::presentation::feed::input::Event>>>,
    /// Keys down in any window. A window lets go of its keys when its input closes.
    held_keys: HeldKeys,
}

/// The window and code of each held key.
type HeldKeys = Arc<std::sync::Mutex<Vec<(u64, u16)>>>;
type Happens = Box<dyn FnOnce(&Child) + Send>;

impl Child {
    fn clipboard_is_busy(&self) -> bool {
        self.clipboard_busy
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
    }

    fn show_only(&self, windows: &[u64]) {
        *self.open_windows.lock().unwrap() = Some(windows.to_vec());
    }

    /// The next window that is opened takes until the answer lets it go on.
    fn next_window_waits(&self) -> std::sync::mpsc::Sender<()> {
        let (go, wait) = std::sync::mpsc::channel();
        let waits: Happens = Box::new(move |_| {
            let _ = wait.recv_timeout(Duration::from_secs(20));
        });
        *self.while_opening.lock().unwrap() = Some(waits);
        go
    }

    /// Someone copies `text` in the workstation.
    fn copy_in_work(&self, text: String) {
        *self.copied_text.lock().unwrap() = Some(text);
        self.clip_revision.fetch_max(1, Ordering::SeqCst);
        self.clip_revision.fetch_add(1, Ordering::SeqCst);
    }
}

impl Recovery for Child {
    fn restore_if_owned(&self, _: &Mutation) -> Result<Outcome> {
        Ok(Outcome::AlreadyReleased)
    }
}

impl worker::Services for Child {
    fn playback_available(&self) -> bool {
        true
    }
    fn capabilities(&self) -> api::WorkstationCapabilities {
        api::WorkstationCapabilities {
            multi_app: true,
            files_download: true,
            clipboard_image: true,
            wheel_input: true,
            pen_input: true,
            window_end: true,
            ..Default::default()
        }
    }
    fn interrupt(&self) {
        self.interrupted.store(true, Ordering::SeqCst);
    }

    fn approved(&self) -> Option<host::catalog::Approved> {
        Some(
            [(42, Default::default()), (44, Default::default())]
                .into_iter()
                .collect(),
        )
    }

    /// The two programs and the dialog of the first, as the real host allows every window of an
    /// approved program.
    fn can_stream(&self, _: &host::Attachment, id: u64) -> bool {
        matches!(id, 42 | 44 | 45)
    }

    fn provisioned(&self) -> Option<(u64, host::setup::WorkstationProvisioning)> {
        Some((
            9,
            host::setup::WorkstationProvisioning {
                enabled: true,
                shared_folders: vec![host::setup::SharedFolderConfig {
                    id: 7,
                    name: "Documents".into(),
                    path: r"C:\Work".into(),
                    read_only: false,
                }],
                ..Default::default()
            },
        ))
    }
    fn stage_stat(
        &self,
        _: &host::Attachment,
        _: u64,
        _: u64,
    ) -> worker::Result<Option<host::transfer::storage::PinnedSource>> {
        if let Some(pause) = self.pause_stat.lock().unwrap().take() {
            pause.started.send(()).unwrap();
            pause
                .resume
                .recv_timeout(Duration::from_secs(8))
                .expect("revocation blocked on file hashing");
        }
        Ok(None)
    }
    fn browse(
        &self,
        m: &host::Attachment,
        req: &api::FilesRequest,
        _pin: Option<host::transfer::storage::PinnedSource>,
        revision: u64,
        allowed: &dyn Fn() -> bool,
    ) -> worker::Result<api::FilesReply> {
        assert!(allowed());
        let mut reply = api::FilesReply {
            generation: m.generation,
            revision,
            request_id: req.request_id,
            policy_revision: 9,
            shares: vec![],
            entries: vec![],
            entry: None,
            next_cursor: None,
            upload: None,
        };
        let entry = api::FileEntrySummary {
            entry_id: 11,
            name: "abc.txt".into(),
            size: 3,
            is_dir: false,
            version: 17,
            modified_unix_ms: 1,
            sha256: None,
        };
        match &req.operation {
            api::FilesOperation::ListShares {} => reply.shares.push(api::ShareSummary {
                share_id: 7,
                name: "Documents".into(),
                read_only: false,
            }),
            api::FilesOperation::ListDirectory {
                share: 7,
                parent_entry: None,
                cursor: None,
            } => reply.entries.push(entry),
            api::FilesOperation::Stat {
                share: 7,
                entry: 11,
            } => {
                reply.entry = Some(api::FileEntrySummary {
                    sha256: Some(ABC_HEX.into()),
                    ..entry
                })
            }
            api::FilesOperation::PrepareUpload {
                share: 7,
                sha256,
                size: 3,
                ..
            } if sha256 == ABC_HEX => {
                reply.upload = Some(api::PreparedUpload {
                    share_id: 7,
                    source_id: 12,
                    destination_id: 13,
                    version: 18,
                    policy_revision: 9,
                })
            }
            _ => return Err(host::provider::ProviderError::Unavailable),
        }
        Ok(reply)
    }
    fn file(
        &self,
        _: &host::Attachment,
        _: Option<host::transfer::service::Offer>,
        kind: u8,
        download: bool,
    ) -> Option<worker::FileRequest> {
        use host::transfer::{
            service::{DirectFile, Target},
            storage::{PinnedSource, PrivateSlot},
            *,
        };
        use nightjar_core::work_files::Direction;
        assert_eq!(kind, 11);
        let share = match self.file_refusal.lock().unwrap().take() {
            Some(FileRefusal::NoLongerOffered) => return None,
            Some(FileRefusal::FolderNotShared) => ShareId::new(8).ok()?,
            None => ShareId::new(7).ok()?,
        };
        let destination = DestinationId::new(if download { 11 } else { 13 }).ok()?;
        let mut handle = scratch();
        let selection = if download {
            std::io::Write::write_all(&mut handle, b"abc").unwrap();
            std::io::Seek::rewind(&mut handle).unwrap();
            let source = PinnedSource::new(
                handle,
                share,
                SourceId::new(11).ok()?,
                FileVersion::new(17).ok()?,
            )
            .ok()?;
            (
                DirectFile::from_pinned(&source),
                destination,
                Direction::Download,
                Target::Download {
                    source,
                    destination,
                },
            )
        } else {
            let version = FileVersion::new(18).ok()?;
            let staging = PrivateSlot::new(handle, share, destination, version).ok()?;
            (
                DirectFile {
                    share,
                    source: SourceId::new(12).ok()?,
                    version,
                    size: 3,
                    sha256: Sha256Digest::new(abc_digest()),
                },
                destination,
                Direction::Upload,
                Target::Upload {
                    staging,
                    share,
                    destination,
                    version,
                },
            )
        };
        Some(worker::FileRequest::Direct(Box::new(selection)))
    }
    fn downloaded(
        &self,
        _: &host::Attachment,
        _: host::transfer::service::Link,
    ) -> worker::Result<()> {
        assert!(!self.downloaded.swap(true, Ordering::SeqCst));
        Ok(())
    }
    fn committed(&self, _: &host::Attachment, mut file: std::fs::File) -> worker::Result<()> {
        std::io::Seek::rewind(&mut file).unwrap();
        assert_eq!(std::io::read_to_string(file).unwrap(), "abc");
        self.uploaded.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn copy(
        &self,
        _: &ProviderSession,
        revision: Revision,
        format: host::provider::clipboard::Format,
        allowed: &dyn Fn() -> bool,
    ) -> worker::Result<
        std::result::Result<host::provider::clipboard::Item, host::provider::clipboard::Error>,
    > {
        assert!(allowed());
        assert_eq!(format, host::provider::clipboard::Format::Text);
        let text = self.copied_text.lock().unwrap().clone();
        if self.clipboard_is_busy() || self.clip_revision.load(Ordering::SeqCst) != revision.get() {
            return Ok(Err(host::provider::clipboard::Error::Conflict));
        }
        Ok(Ok(nightjar_core::work_clipboard::Item::Text(text.unwrap())))
    }
    fn paste(
        &self,
        _: &ProviderSession,
        revision: Revision,
        item: &mut host::provider::clipboard::Item,
        allowed: &dyn Fn() -> bool,
    ) -> worker::Result<std::result::Result<Revision, host::provider::clipboard::Error>> {
        assert!(allowed());
        if self.clipboard_is_busy()
            || self.clip_revision.load(Ordering::SeqCst).max(1) != revision.get()
        {
            return Ok(Err(host::provider::clipboard::Error::Conflict));
        }
        match &*item {
            nightjar_core::work_clipboard::Item::Image {
                width: 128,
                height: 256,
                rgba,
            } if *rgba == vec![137; 128 * 256 * 4] => {
                self.image.store(true, Ordering::SeqCst);
            }
            nightjar_core::work_clipboard::Item::Text(text) => {
                self.pasted_text.lock().unwrap().push(text.clone());
            }
            other => panic!("unexpected pasted item: {other:?}"),
        }
        let next = Revision::new(revision.get() + 1).unwrap();
        self.clip_revision.store(next.get(), Ordering::SeqCst);
        Ok(Ok(next))
    }

    fn windows(
        &self,
        _: &host::Attachment,
        _: &host::Attachment,
    ) -> worker::Result<Vec<host::supervisor::Application>> {
        if !self.multi_video.load(Ordering::SeqCst) {
            return Ok(vec![]);
        }
        let fails = self
            .failing_lists
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if fails {
            return Err(host::provider::ProviderError::Unavailable);
        }
        let open = self.open_windows.lock().unwrap().clone();
        Ok(open
            .unwrap_or_else(|| vec![42, 44])
            .into_iter()
            .map(|id| host::supervisor::Application { id, reopen: None })
            .collect())
    }

    fn emit(
        &self,
        m: &host::Attachment,
        track: (u64, u64),
        packets: &[Vec<u8>],
        send: &mut dyn FnMut(&[u8]) -> bool,
    ) -> bool {
        if packets.is_empty() {
            return false;
        }
        for packet in packets {
            let Some(record) = worker::video_record(m.generation, track, packet) else {
                return false;
            };
            if !send(&record) {
                return false;
            }
        }
        true
    }

    fn clipboard_status(
        &self,
        _: &host::Attachment,
    ) -> Option<(Revision, Option<host::provider::clipboard::Format>)> {
        self.clipboard_polls.fetch_add(1, Ordering::SeqCst);
        self.copied_text.lock().unwrap().as_ref()?;
        let revision = Revision::new(self.clip_revision.load(Ordering::SeqCst))?;
        Some((revision, Some(host::provider::clipboard::Format::Text)))
    }

    fn test_input_bind_deferred(&self) {
        if let Some(resume) = self.resume_on_bind.lock().unwrap().take() {
            resume.send(()).expect("waiting encoder");
        }
    }

    fn publisher_pinned(&self, _: &host::Attachment, ids: &[u64]) {
        self.only_second_window.store(ids == [44], Ordering::SeqCst);
    }

    fn test_window(
        &self,
        app_id: u64,
    ) -> Option<
        Box<
            dyn host::presentation::feed::WindowSource<
                    Image = (),
                    Encoded = host::presentation::bridge::AccessUnit,
                > + Send,
        >,
    > {
        use host::presentation::{
            bridge::AccessUnit,
            feed::{
                InputTarget, Output, StreamFormat, TargetObservation, TargetPin, WindowSource,
                input::{Endpoint, Event as InputEvent},
                video::WindowFormat,
            },
        };
        use host::provider::ProviderError;

        let refused = self
            .refuse_opens
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if !self.multi_video.load(Ordering::SeqCst)
            || refused
            || (app_id == 44 && self.refuse_second_window.load(Ordering::SeqCst))
        {
            return None;
        }
        self.opened.fetch_add(1, Ordering::SeqCst);
        let happens = self.while_opening.lock().unwrap().take();
        if let Some(happens) = happens {
            happens(self);
        }
        struct RecordingEndpoint {
            app_id: u64,
            held: HeldKeys,
            delivered: Arc<std::sync::Mutex<Vec<InputEvent>>>,
            target: Arc<InputTargetState>,
        }
        impl Drop for RecordingEndpoint {
            fn drop(&mut self) {
                let mut held = self.held.lock().unwrap();
                held.retain(|(app, _)| *app != self.app_id);
            }
        }
        impl Endpoint for RecordingEndpoint {
            fn recheck_input(&mut self) -> Result<bool, ProviderError> {
                self.target.checks.fetch_add(1, Ordering::SeqCst);
                Ok(!self.target.lost.load(Ordering::SeqCst))
            }
            fn deliver(&mut self, event: InputEvent) -> Result<bool, ProviderError> {
                if let InputEvent::Key { code, down } = event {
                    let key = (self.app_id, code);
                    let mut held = self.held.lock().unwrap();
                    held.retain(|other| *other != key);
                    if down {
                        held.push(key);
                    }
                }
                self.delivered.lock().unwrap().push(event);
                Ok(true)
            }
            fn release_pen(&mut self) -> Result<bool, ProviderError> {
                Ok(true)
            }
        }
        struct SyntheticWindow {
            app_id: u64,
            format: StreamFormat,
            slow_encode: Duration,
            pause_second_encode: Arc<std::sync::Mutex<Option<WorkerPause>>>,
            fail: Option<Arc<AtomicBool>>,
            held: HeldKeys,
            delivered: Arc<std::sync::Mutex<Vec<InputEvent>>>,
            input_target: Arc<InputTargetState>,
            last_frame: std::time::Instant,
        }
        impl WindowSource for SyntheticWindow {
            type Image = ();
            type Encoded = AccessUnit;

            fn stream_format(&self) -> Result<StreamFormat, ProviderError> {
                Ok(self.format)
            }
            fn application_id(&self) -> Option<u64> {
                Some(self.app_id)
            }
            fn recheck(&mut self) -> Result<(), ProviderError> {
                if self
                    .fail
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::SeqCst))
                {
                    return Err(ProviderError::Unavailable);
                }
                Ok(())
            }
            fn observe_target(
                &mut self,
                _: InputTarget,
            ) -> Result<TargetObservation, ProviderError> {
                Ok(TargetObservation::Matched)
            }
            fn pin_target(&mut self, _: InputTarget) -> Result<Option<TargetPin>, ProviderError> {
                Ok(Some(Box::new(|_| true)))
            }
            fn open_input(&mut self) -> Result<Option<Box<dyn Endpoint>>, ProviderError> {
                Ok(Some(Box::new(RecordingEndpoint {
                    app_id: self.app_id,
                    held: self.held.clone(),
                    delivered: self.delivered.clone(),
                    target: self.input_target.clone(),
                })))
            }
            fn acquire(&mut self) -> Result<Option<(std::time::Instant, ())>, ProviderError> {
                self.recheck()?;
                let now = std::time::Instant::now();
                if now.saturating_duration_since(self.last_frame) < Duration::from_millis(15) {
                    return Ok(None);
                }
                self.last_frame = now;
                Ok(Some((now, ())))
            }
            fn encode(
                &mut self,
                (): (),
                _: bool,
                _: u32,
            ) -> Result<Output<AccessUnit>, ProviderError> {
                self.recheck()?;
                if self.app_id == 44
                    && let Some(pause) = self.pause_second_encode.lock().unwrap().take()
                {
                    pause.started.send(()).expect("input test listening");
                    pause
                        .resume
                        .recv_timeout(Duration::from_secs(8))
                        .expect("listener did not defer the input bind");
                }
                if !self.slow_encode.is_zero() {
                    std::thread::sleep(self.slow_encode);
                }
                let mut bytes = vec![
                    0, 0, 0, 1, 0x67, 0x42, 0, 0x1e, 0, 0, 0, 1, 0x68, 0xce, 0x38, 0x80, 0, 0, 0,
                    1, 0x65,
                ];
                bytes.resize(2000, 0xab);
                bytes[512..520].fill(self.app_id as u8);
                Ok(Output::Whole {
                    data: AccessUnit { bytes, idr: true },
                    independent: true,
                })
            }
            fn poll(&mut self) -> Result<Output<AccessUnit>, ProviderError> {
                Ok(Output::Pending)
            }
        }
        let x = if app_id == 42 { 0 } else { 640 };
        let format = StreamFormat::new(60_000, 6_000, false)
            .ok()?
            .with_window(WindowFormat {
                x,
                y: 0,
                width: 640,
                height: 480,
                scale_pct: 100,
                video_width: 640,
                video_height: 480,
                format: 1,
                colorspace: 0,
                hdr: false,
                packing: 0,
                full_range: false,
                instance: None,
            })
            .ok()?;
        Some(Box::new(SyntheticWindow {
            app_id,
            format,
            pause_second_encode: self.pause_second_encode.clone(),
            slow_encode: if app_id == 42 {
                Duration::from_millis(25)
            } else {
                Duration::ZERO
            },
            fail: match app_id {
                42 => Some(self.fail_first_window.clone()),
                45 => Some(self.dialog_closes.clone()),
                _ => None,
            },
            held: self.held_keys.clone(),
            delivered: self.delivered_input.clone(),
            input_target: self.input_target.clone(),
            last_frame: std::time::Instant::now() - Duration::from_secs(1),
        }))
    }

    fn browser_control(&self, _: &host::Attachment, _: u64) -> bool {
        self.browser_approved.load(Ordering::SeqCst)
    }

    fn observe(&self, _: &ProviderSession) -> worker::Result<host::IsolationEvidence> {
        Ok(evidence(self.sample.fetch_add(1, Ordering::Relaxed) + 2))
    }

    fn first_frame(
        &self,
        s: &ProviderSession,
        presentation: host::PresentationId,
    ) -> worker::Result<ProviderFrame> {
        Ok(ProviderFrame {
            identity: s.identity.clone(),
            presentation,
            sequence: self.sample.fetch_add(1, Ordering::Relaxed) + 2,
        })
    }

    fn effects(&self, _: u64, _: host::Effects) -> worker::Result<()> {
        Ok(())
    }

    fn hung(&self) -> bool {
        false
    }
    fn shutdown(&self, _: u64) -> worker::Result<()> {
        if let Some(pause) = self.slow_end.lock().unwrap().take() {
            pause.started.send(()).unwrap();
            pause.resume.recv_timeout(Duration::from_secs(20)).unwrap();
        }
        if self.fail_end.load(Ordering::SeqCst) {
            return Err(host::provider::ProviderError::Unavailable);
        }
        self.stopped.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn revision(&self, _: &ProviderSession) -> worker::Result<Revision> {
        Ok(Revision::new(self.clip_revision.load(Ordering::SeqCst).max(1)).unwrap())
    }

    fn inventory(&self, _: &ProviderSession) -> worker::Result<Inventory> {
        Ok(Inventory {
            displays: vec![api::WorkDisplay {
                id: 1,
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
                scale_pct: 100,
                orientation: api::WorkOrientation::Landscape,
                primary: true,
            }],
            apps: vec![
                api::WorkApp {
                    app_id: 42,
                    state: api::AppState::Running,
                    presentation: Some(1),
                },
                api::WorkApp {
                    app_id: 44,
                    state: if self.second.load(Ordering::SeqCst) == 0 {
                        api::AppState::Closed
                    } else {
                        api::AppState::Running
                    },
                    presentation: std::num::NonZeroU64::new(self.second.load(Ordering::SeqCst))
                        .map(|n| n.get()),
                },
            ],
            terminal: self
                .terminal
                .load(Ordering::SeqCst)
                .then_some(api::TerminalSummary {
                    app_id: 43,
                    since_unix_ms: 123,
                }),
            ..Default::default()
        })
    }

    fn plan(&self, _: u64, _: &Action) -> worker::Result<Vec<Mutation>> {
        Ok(vec![])
    }

    fn execute(
        &self,
        _: &ProviderSession,
        action: &Action,
        authorized: &dyn Fn() -> bool,
    ) -> worker::Result<()> {
        assert!(authorized());
        match action {
            Action::Manage(api::ManageOperation::OpenTerminal {}) => {
                self.terminal.store(true, Ordering::SeqCst)
            }
            Action::Apps(api::AppsOperation::Launch { app_id: 44 }) => {
                self.second.store(1, Ordering::SeqCst)
            }
            Action::Apps(api::AppsOperation::Transfer {
                app_id: 44,
                presentation,
            }) => self.second.store(*presentation, Ordering::SeqCst),
            Action::Apps(api::AppsOperation::CloseWindow { app_id: 44 }) => {
                self.second.store(0, Ordering::SeqCst)
            }
            _ => return Err(host::provider::ProviderError::Unavailable),
        }
        Ok(())
    }
}

struct Work {
    h: Harness,
    client: HostClient,
    child: Arc<Child>,
    port: u16,
}

impl Work {
    async fn new() -> Result<Self> {
        let h =
            Harness::configured_with(10_000, 1, "", Some(butterpollo_web::native_api::router()))
                .await?;
        let client = common::device(&h, VIEW, &[])?;
        let child = Arc::new(Child::default());
        let socket = TcpListener::bind("127.0.0.1:0")?;
        let port = socket.local_addr()?.port();
        WorkstationRuntime::register_test(&h.h, &evidence(1), child.clone(), socket, Desktop)?;
        let work = Self {
            h,
            client,
            child,
            port,
        };
        work.grant(false);
        Ok(work)
    }

    fn manage(&self, op: Management) -> Value {
        let host = &self.h.h;
        host.work_runtime
            .get()
            .unwrap()
            .management(host, op)
            .unwrap()
    }

    fn access(&self) -> host::access::Snapshot {
        let host = &self.h.h;
        host.work_access
            .snapshot(&host.paired.read().unwrap().clients)
            .unwrap()
    }

    fn grant(&self, terminal: bool) {
        self.grant_to("Nightjar", terminal);
    }

    fn grant_to(&self, name: &str, terminal: bool) {
        let access = self.access();
        let device = access.devices.iter().find(|d| d.name == name).unwrap();
        self.manage(Management::Grant {
            expected_revision: access.revision,
            id: device.id.clone(),
            grant: Grant {
                view: true,
                control: true,
                clipboard_read: true,
                files_write: true,
                playback: true,
                terminal,
                ..Default::default()
            },
        });
    }

    fn session(
        &self,
        request_id: u64,
        action: SessionAction,
        current: Option<&AttachmentTicket>,
    ) -> SessionReply {
        Self::request(&self.client, request_id, action, current)
    }

    fn request(
        client: &HostClient,
        request_id: u64,
        action: SessionAction,
        current: Option<&AttachmentTicket>,
    ) -> SessionReply {
        let status = client.workstation_status().unwrap();
        client
            .workstation_session(&api::SessionRequest {
                attachment: current
                    .map(|t| t.attachment_token.clone())
                    .unwrap_or_default(),
                generation: current.map_or(status.generation.max(1), |t| t.generation),
                request_id,
                expected_generation: status.generation,
                expected_revision: status.revision,
                action,
            })
            .unwrap()
    }

    fn attach(&self, id: u64, action: SessionAction) -> AttachmentTicket {
        let reply = self.session(id, action, None);
        let SessionReply::Ticket { request_id, ticket } = reply else {
            panic!("expected an attachment, got {reply:?}");
        };
        assert_eq!(request_id, id);
        assert_eq!(ticket.scope, "apps");
        assert_eq!(ticket.role, api::WorkRole::Control);
        assert_eq!(ticket.work_port, self.port);
        assert_eq!(ticket.work_alpn, "rubylight-work/1");
        assert_eq!(ticket.work_alpn.as_bytes(), work_connection::ALPN);
        assert!(ticket.generation > 0 && !ticket.attachment_token.is_empty());
        ticket
    }

    fn release(&self, id: u64, action: SessionAction, current: &AttachmentTicket) {
        let reply = self.session(id, action, Some(current));
        let SessionReply::Ticket { request_id, ticket } = reply else {
            panic!("expected a release acknowledgement, got {reply:?}");
        };
        assert_eq!(request_id, id);
        assert_eq!(ticket.scope, "released");
        assert_eq!(ticket.generation, current.generation);
        assert!(ticket.attachment_token == current.attachment_token);
    }

    /// End, and the sign-out that goes on after its answer.
    fn end(&self, id: u64, current: &AttachmentTicket) {
        self.release(id, SessionAction::End { confirm_end: true }, current);
        self.until_signed_out();
    }

    fn until_signed_out(&self) {
        let start = std::time::Instant::now();
        while self.client.workstation_status().unwrap().ending {
            assert!(start.elapsed() < Duration::from_secs(10), "still ending");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Makes the next sign-out wait; returns "it started" and "go on".
    fn hold_end(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (started, waiting) = std::sync::mpsc::channel();
        let (go, resume) = std::sync::mpsc::channel();
        *self.child.slow_end.lock().unwrap() = Some(WorkerPause { started, resume });
        (waiting, go)
    }
}

/// End answers at once, and nothing about Work waits for the sign-out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn end_answers_at_once_and_signs_out_beside_it() -> Result<()> {
    let work = Work::new().await?;
    let ticket = work.attach(1, SessionAction::Start {});
    let current = work.client.workstation_status()?;
    let end = |request_id| api::SessionRequest {
        attachment: ticket.attachment_token.clone(),
        generation: ticket.generation,
        request_id,
        expected_generation: current.generation,
        expected_revision: current.revision,
        action: SessionAction::End { confirm_end: true },
    };
    let (started, go) = work.hold_end();
    let first = work.client.workstation_session(&end(2))?;
    assert!(matches!(&first, SessionReply::Ticket { ticket, .. } if ticket.scope == "released"));
    started.recv_timeout(Duration::from_secs(5))?;
    // Everything below is answered while the sign-out is held.
    let status = work.client.workstation_status()?;
    assert!(status.ending && !status.ready);
    assert_eq!(status.phase, WorkPhase::Ended);
    assert_eq!(
        work.manage(Management::Status)["session"]["phase"],
        "ending"
    );
    // A retry gets the first answer; another End or a start is told to wait.
    assert_eq!(work.client.workstation_session(&end(2))?, first);
    for reply in [
        work.client.workstation_session(&end(3))?,
        work.session(4, SessionAction::Start {}, None),
    ] {
        assert!(
            matches!(&reply, SessionReply::Refused { code: Some(code), .. } if code == "ending"),
            "{reply:?}"
        );
    }
    // Permissions can still be taken away, and given again.
    work.manage(Management::RevokeAll {
        expected_revision: work.access().revision,
    });
    work.grant(false);
    assert!(work.h.h.work_runtime.get().unwrap().is_busy());
    assert!(!work.child.stopped.load(Ordering::SeqCst));
    go.send(())?;
    work.until_signed_out();
    assert!(work.child.stopped.load(Ordering::SeqCst));
    assert!(work.client.workstation_status()?.ready);
    work.attach(5, SessionAction::Start {});
    Ok(())
}

/// A sign-out that fails after its answer shows on the device and in the console.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_that_fails_is_shown() -> Result<()> {
    let work = Work::new().await?;
    let ticket = work.attach(1, SessionAction::Start {});
    work.child.fail_end.store(true, Ordering::SeqCst);
    work.end(2, &ticket);
    assert_eq!(work.client.workstation_status()?.phase, WorkPhase::Blocked);
    let console = work.manage(Management::Status);
    assert_eq!(console["session"]["phase"], "blocked");
    assert_eq!(console["repair"]["id"], "retry_cleanup");
    Ok(())
}

fn permission_required(error: nightjar_core::http::Error) {
    assert_eq!(error.http_status(), Some(403));
    assert_eq!(
        error.api_error().unwrap().code,
        ErrorCode::PermissionRequired
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn controller_reads_child_inventory_and_must_confirm_end_after_handoff() -> Result<()> {
    let work = Work::new().await?;
    let client = &work.client;
    let features = client.native_capabilities()?.features;
    assert!(features.iter().any(|key| key == "workstation.control.v1"));
    assert!(
        !features
            .iter()
            .any(|key| key == "workstation.workspaces.v1")
    );
    let idle = client.workstation_status()?;
    assert_eq!(idle.phase, WorkPhase::Ended);
    assert!(idle.ready);
    assert!(idle.caller.control && !idle.caller.terminal);

    let ticket = work.attach(1, SessionAction::Start {});
    let status = client.workstation_status()?;
    assert_eq!(status.phase, WorkPhase::Active);
    assert!(status.ready);
    assert_eq!(status.controller.unwrap().device, "Nightjar");
    assert_eq!(status.generation, ticket.generation);
    assert!(
        client
            .native_capabilities()?
            .features
            .iter()
            .any(|key| key == "workstation.workspaces.v1")
    );

    let viewers = client.workstation_viewers(&api::ViewersRequest {
        request_id: 2,
        generation: ticket.generation,
        attachment: ticket.attachment_token.clone(),
        operation: api::ViewersOperation::List {},
    })?;
    assert_eq!(
        (viewers.request_id, viewers.generation),
        (2, ticket.generation)
    );
    assert!(viewers.viewers.is_empty());
    let displays = client.workstation_displays(&api::DisplaysRequest {
        request_id: 3,
        generation: ticket.generation,
        attachment: ticket.attachment_token.clone(),
        operation: api::DisplaysOperation::Get {},
    })?;
    assert_eq!(displays.displays.len(), status.displays as usize);
    assert_eq!(displays.displays[0].width, 1280);
    let list = |t: &AttachmentTicket, request_id| {
        client.workstation_apps(&api::AppsRequest {
            request_id,
            generation: t.generation,
            attachment: t.attachment_token.clone(),
            operation: api::AppsOperation::List {},
        })
    };
    let apps = list(&ticket, 4)?;
    assert_eq!(apps.apps.len(), status.apps as usize);
    assert_eq!(
        (apps.apps[0].app_id, apps.apps[0].state),
        (42, api::AppState::Running)
    );

    let open_terminal = |t: &AttachmentTicket, request_id| {
        client.workstation_manage(&api::ManageRequest {
            request_id,
            generation: t.generation,
            attachment: t.attachment_token.clone(),
            operation: api::ManageOperation::OpenTerminal {},
        })
    };
    permission_required(open_terminal(&ticket, 5).unwrap_err());
    assert!(!work.child.terminal.load(Ordering::SeqCst));

    work.release(6, SessionAction::Handoff {}, &ticket);
    let detached = client.workstation_status()?;
    assert_eq!(detached.phase, WorkPhase::Detached);
    assert!(detached.ready);
    assert!(detached.controller.is_none());

    work.grant(true);
    let resumed = work.attach(7, SessionAction::Resume {});
    assert!(resumed.attachment_token != ticket.attachment_token);
    let stale = list(&ticket, 8).unwrap_err();
    assert_eq!(stale.api_error().unwrap().code, ErrorCode::NotSessionOwner);
    assert!(client.workstation_status()?.caller.terminal);
    assert_eq!(open_terminal(&resumed, 9)?.terminal.unwrap().app_id, 43);
    assert!(work.child.terminal.load(Ordering::SeqCst));

    assert!(matches!(
        work.session(
            10,
            SessionAction::End { confirm_end: false },
            Some(&resumed)
        ),
        SessionReply::Refused {
            request_id: 10,
            reason: api::RefusalReason::ConfirmRequired,
            ..
        }
    ));
    assert_eq!(client.workstation_status()?.phase, WorkPhase::Active);
    assert!(!work.child.stopped.load(Ordering::SeqCst));
    work.end(11, &resumed);
    assert!(work.child.stopped.load(Ordering::SeqCst));
    let ended = client.workstation_status()?;
    assert_eq!(ended.phase, WorkPhase::Ended);
    assert!(ended.controller.is_none() && ended.ready);

    // Cleanly ended sessions advertise ready: true and must accept a fresh Start
    // at a strictly newer generation.
    let restarted = work.attach(12, SessionAction::Start {});
    assert!(restarted.generation > ended.generation);
    assert!(restarted.attachment_token != resumed.attachment_token);
    let active_again = client.workstation_status()?;
    assert_eq!(active_again.phase, WorkPhase::Active);
    assert!(active_again.ready);
    assert_eq!(active_again.generation, restarted.generation);
    assert_eq!(active_again.controller.unwrap().device, "Nightjar");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_exchanges_only_the_expiring_work_code_once() -> Result<()> {
    let mut work = Work::new().await?;
    // The guest HTTPS listener has its own admission boundary. It never asks
    // the browser for the device certificate used on the native listener.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let local = listener.local_addr()?;
    let router = butterpollo_web::web::guest_router(work.h.h.clone());
    let acceptor = tls::acceptor(&work.h.h.identity, false)?;
    work.h.listeners.push(tokio::spawn(async move {
        loop {
            let (socket, peer) = listener.accept().await?;
            tls::serve_connection(socket, peer, local, router.clone(), Some(acceptor.clone()))
                .await;
        }
    }));
    let origin = format!("https://{local}");
    let public_key = butterpollo_crypto::pairing_seal::PairingEphemeralKey::generate()
        .unwrap()
        .public_key_hex()
        .unwrap();
    let request = |code: &str, role: &str| {
        work.h.clients[0]
            .post(format!("{origin}/work/auth"))
            .header("origin", &origin)
            .header("connection", "close")
            .json(&json!({"code":code, "device_name":"Test tab", "requested_role":role, "public_key":public_key}))
    };
    let exchange = |code: &str| request(code, "viewer");

    let ticket = work.attach(1, SessionAction::Start {});
    let issue = api::BrowserRequest {
        request_id: 2,
        generation: ticket.generation,
        attachment: ticket.attachment_token.clone(),
        operation: api::BrowserOperation::Issue { seconds: 60 },
    };
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let earliest = now() + 60_000;
    let issued = work.client.workstation_browser(&issue)?;
    let grant = issued.issued.unwrap();
    assert!((earliest..=now() + 60_000).contains(&grant.expires_unix_ms));
    assert_eq!(issued.grants[0].expires_unix_ms, grant.expires_unix_ms);
    assert!(work.client.workstation_browser(&issue)?.issued.is_none());

    let (cookie, _, _, _) = work.h.h.new_web_session(
        "admin".into(),
        false,
        "Test tab".into(),
        "127.0.0.1".into(),
        None,
    )?;
    let console = format!("__Host-apollo_session={cookie}");
    let root = work.h.h.assets.join("work");
    std::fs::create_dir_all(&root)?;
    std::fs::write(root.join("index.html"), "Work only")?;
    let get = |path: &str| {
        work.h.clients[0]
            .get(format!("{origin}{path}"))
            .header("origin", &origin)
            .header("cookie", &console)
    };
    let page = get("/work/").send().await?;
    assert_eq!(page.status(), 200);
    assert_eq!(page.text().await?, "Work only");
    assert_eq!(get("/work/signal").send().await?.status(), 403);
    // A browser guest link carries a 128-bit hex token, never a Work code.
    let guest = uuid::Uuid::new_v4().simple().to_string();
    for request in [
        exchange("").header("cookie", &console),
        exchange(&grant.token).bearer_auth(&guest),
        exchange(&guest),
        exchange(&cookie),
    ] {
        assert_eq!(request.send().await?.status(), 403);
    }
    let response = exchange(&grant.token)
        .header("cookie", &console)
        .send()
        .await?;
    assert_eq!(response.status(), 200);
    let answer: Value = response.json().await?;
    assert_eq!(answer["role"], "viewer");
    assert_eq!(answer["generation"], ticket.generation);
    assert_eq!(answer["expires_at_ms"], grant.expires_unix_ms);
    assert!(
        answer["grant_token"]
            .as_str()
            .is_some_and(|t| !t.is_empty() && t != grant.token)
    );
    assert_eq!(exchange(&grant.token).send().await?.status(), 403);
    let revoked = work.client.workstation_browser(&api::BrowserRequest {
        request_id: 3,
        operation: api::BrowserOperation::Revoke { token: grant.token },
        ..issue.clone()
    })?;
    assert!(revoked.issued.is_none() && revoked.grants.is_empty());

    let issued = work.client.workstation_browser(&api::BrowserRequest {
        request_id: 4,
        ..issue.clone()
    })?;
    let grant = issued.issued.unwrap();
    let control = || request(&grant.token, "controller").send();
    assert_eq!(control().await?.status(), 403);
    work.child.browser_approved.store(true, Ordering::SeqCst);
    // A No pauses just this visit. A separate invitation can still ask the PC.
    assert_eq!(control().await?.status(), 403);
    let next = work.client.workstation_browser(&api::BrowserRequest {
        request_id: 5,
        ..issue
    })?;
    let response = request(&next.issued.unwrap().token, "controller")
        .send()
        .await?;
    assert_eq!(response.status(), 200);
    let controller: Value = response.json().await?;
    assert_eq!(controller["role"], "controller");
    // The delegate inherits only the issuer's live, verified permissions.
    // The viewer receives no controller services, even with the same issuer.
    for (key, granted) in [
        ("control", true),
        ("handoff", true),
        ("manage_audience", true),
        ("restart_workstation", true),
        ("end_workstation", true),
        ("clipboard_read", true),
        ("clipboard_image", true),
        ("clipboard_write", false),
        ("files_read", false),
        ("files_write", true),
        ("playback", true),
        ("microphone", false),
    ] {
        assert_eq!(answer["permissions"][key], false, "viewer {key}");
        assert_eq!(controller["permissions"][key], granted, "controller {key}");
    }
    Ok(())
}

// The test desktop has one application surface. Present its metadata to
// Nightjar so that the local user can consent to a clipboard binding.
fn controller(ticket: &AttachmentTicket) -> (WindowController, FrameStamp) {
    let mut windows = WindowController::new();
    windows.negotiate(WorkOffer::Compatible);
    let scope = Scope {
        presentation: PresentationId::new(1),
        role: Role::Control,
    };
    let request = windows.begin_attach(scope).unwrap().request;
    let accepted = windows
        .receive_attachment(AttachmentResponse {
            request: request.request,
            selection_revision: request.selection_revision,
            result: AttachmentResult::Affirmative {
                generation: ticket.generation,
                isolation_verified: true,
                scope,
            },
        })
        .unwrap();
    let stamp = FrameStamp {
        generation: accepted.generation,
        selection_revision: accepted.selection_revision,
        presentation: accepted.scope.presentation,
    };
    let key = SurfaceKey::new(WindowId::new(42), Incarnation::new(1));
    windows
        .apply_snapshot(SurfaceSnapshot {
            stamp,
            revision: 1,
            surfaces: vec![Surface {
                key,
                kind: SurfaceKind::Application,
                parent: None,
                modal: false,
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: 1280,
                    height: 720,
                },
                scale_pct: 100,
            }],
            focused: Some(key),
        })
        .unwrap();
    windows
        .accept_surface_frame(SurfaceFrame {
            stamp,
            snapshot_revision: 1,
            surface: key,
            revision: 1,
        })
        .unwrap();
    (windows, stamp)
}

fn config(client: &HostClient, ticket: &AttachmentTicket) -> WorkTlsConfig {
    let mut config = WorkTlsConfig::new(
        "127.0.0.1",
        ticket.work_port,
        client.server_certificate_der().unwrap(),
        client.identity().unwrap().clone(),
        &ticket.attachment_token,
        ticket.generation,
        Role::Control,
    );
    // The apps poll and never wait for an answer. These tests wait, and an upload
    // is flushed to the disk before the host confirms it.
    config.record_timeout = work_connection::MAX_RECORD_TIME;
    config
}

struct Connection {
    stamp: FrameStamp,
    channels: Channels,
    windows: WindowController,
}

impl Connection {
    fn dial(ticket: &AttachmentTicket, config: &WorkTlsConfig) -> Result<Self, ConnectError> {
        let (windows, stamp) = controller(ticket);
        let channels = work_connection::connect(config, &windows, stamp)?;
        Ok(Self {
            channels,
            windows,
            stamp,
        })
    }

    fn request_clipboard(&mut self) {
        self.channels
            .begin_clipboard(
                &mut self.windows,
                Access {
                    read: true,
                    ..Default::default()
                },
                Revision::MIN,
            )
            .unwrap();
    }

    fn bound(client: &HostClient, ticket: &AttachmentTicket) -> Result<Self> {
        // Both endpoints require a full TLS 1.3 handshake with the ticket's
        // ALPN. The first authenticated service reply also proves they used
        // the same TLS exporter, attachment token and generation.
        let mut connection = Self::dial(ticket, &config(client, ticket))?;
        connection.request_clipboard();
        let event = connection
            .channels
            .receive(&mut connection.windows, None, |r, _| Ok(r), true)
            .unwrap();
        assert!(
            matches!(event, Some(Event::Bound(route)) if route.service() == Service::Clipboard)
        );
        assert_eq!(connection.windows.session().phase(), Phase::Attached);
        Ok(connection)
    }

    async fn expect_closed(mut self) {
        // Poll without starting a blocking record read. A local I/O timeout
        // would otherwise be indistinguishable from the host closing the socket.
        let id = self.channels.transport().connection_id();
        until(
            "Work listener closed the connection",
            Duration::from_secs(2),
            || match self
                .channels
                .receive(&mut self.windows, None, |r, _| Ok(r), false)
            {
                Ok(None) => false,
                Err(Error::Unavailable) => true,
                Ok(Some(_)) => panic!("unexpected Work traffic after rejection or release"),
                Err(e) => panic!("expected socket closure, got {e:?}"),
            },
        )
        .await;
        assert_eq!(id.strong_count(), 0);
        assert!(
            self.channels
                .transport()
                .route(Service::Clipboard)
                .is_none()
        );
        assert_eq!(self.windows.session().phase(), Phase::Detached);
        assert!(self.windows.snapshot().is_none());
    }
}

async fn host_detached(work: &Work) {
    let endpoint = work.h.h.workspaces.get().unwrap();
    let local = endpoint.local_control().unwrap();
    until(
        "controller has left the workstation",
        Duration::from_secs(2),
        || {
            !local.disconnect_pending()
                && local
                    .try_state()
                    .is_some_and(|s| !s.controller && !s.pending)
        },
    )
    .await;
    let state = work.manage(Management::Status);
    assert_eq!(state["session"]["phase"], "detached");
    assert!(state["session"]["controller"].is_null());
    assert!(!work.child.stopped.load(Ordering::SeqCst));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webauthn_requires_a_verified_child_bridge_even_with_a_control_grant() -> Result<()> {
    for security_key in [false, true] {
        let work = Work::new().await?;
        let access = work.access();
        let device = access
            .devices
            .iter()
            .find(|d| d.name == "Nightjar")
            .unwrap();
        if security_key {
            work.manage(Management::Grant {
                expected_revision: access.revision,
                id: device.id.clone(),
                grant: Grant {
                    security_key,
                    ..device.grant
                },
            });
        }
        let ticket = work.attach(1, SessionAction::Start {});
        assert!(!work.client.workstation_status()?.capabilities.security_key);
        let mut live = Connection::bound(&work.client, &ticket)?;
        live.channels.begin_webauthn(&mut live.windows).unwrap();
        let reply = live
            .channels
            .receive(&mut live.windows, None, |r, _| Ok(r), true)
            .unwrap();
        assert!(matches!(reply, Some(Event::Refused(Service::WebAuthn))));
        assert!(live.channels.transport().route(Service::WebAuthn).is_none());
        assert!(
            live.channels
                .transport()
                .route(Service::Clipboard)
                .is_some()
        );
        work.release(2, SessionAction::Handoff {}, &ticket);
        live.expect_closed().await;
        host_detached(&work).await;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_mtls_rejects_the_wrong_host_pin_client_certificate_and_attachment_token() -> Result<()>
{
    let work = Work::new().await?;
    let ticket = work.attach(1, SessionAction::Start {});
    let mut wrong_pin = config(&work.client, &ticket);
    wrong_pin.pinned_host_cert_der = common::client_identity().certificate_der().to_vec();
    assert!(matches!(
        Connection::dial(&ticket, &wrong_pin),
        Err(ConnectError::CertificateMismatch)
    ));

    // With TLS 1.3 the client can finish its handshake before the server
    // verifies the client certificate and returns a fatal alert.
    let mut unpaired = config(&work.client, &ticket);
    unpaired.identity = (*common::client_identity()).clone();
    match Connection::dial(&ticket, &unpaired) {
        Ok(connection) => connection.expect_closed().await,
        Err(ConnectError::Tls(_)) => {}
        Err(e) => panic!("unexpected client certificate error: {e:?}"),
    }
    assert_eq!(work.client.workstation_status()?.phase, WorkPhase::Active);

    // A valid client certificate alone completes TLS. A well-formed but
    // unrelated token must fail on the very first channel request.
    let mut wrong = ticket;
    wrong.attachment_token = uuid::Uuid::new_v4().to_string();
    let mut connection = Connection::dial(&wrong, &config(&work.client, &wrong))?;
    connection.request_clipboard();
    connection.expect_closed().await;
    host_detached(&work).await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoking_work_closes_the_live_route_and_rejects_the_same_ticket() -> Result<()> {
    let work = Work::new().await?;
    let ticket = work.attach(1, SessionAction::Start {});
    let live = Connection::bound(&work.client, &ticket)?;
    work.manage(Management::RevokeAll {
        expected_revision: work.access().revision,
    });
    live.expect_closed().await;
    host_detached(&work).await;
    permission_required(work.client.workstation_status().unwrap_err());
    let features = work.client.native_capabilities()?.features;
    for key in ["workstation.control.v1", "workstation.workspaces.v1"] {
        assert!(!features.iter().any(|feature| feature == key), "{key}");
    }
    // Pairing survived, but the revoked attachment must not admit a socket.
    Connection::dial(&ticket, &config(&work.client, &ticket))?
        .expect_closed()
        .await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handoff_disconnect_and_emergency_disconnect_close_the_work_channel() -> Result<()> {
    let work = Work::new().await?;
    let mut ticket = work.attach(1, SessionAction::Start {});
    for (id, action) in [
        (2, SessionAction::Handoff {}),
        (4, SessionAction::Disconnect {}),
    ] {
        let live = Connection::bound(&work.client, &ticket)?;
        work.release(id, action, &ticket);
        live.expect_closed().await;
        host_detached(&work).await;
        let next = work.attach(id + 1, SessionAction::Resume {});
        assert!(next.attachment_token != ticket.attachment_token);
        ticket = next;
    }

    let live = Connection::bound(&work.client, &ticket)?;
    work.manage(Management::EmergencyDisconnect {
        expected_revision: work.access().revision,
    });
    assert!(work.child.interrupted.load(Ordering::SeqCst));
    live.expect_closed().await;
    host_detached(&work).await;
    assert!(
        work.h
            .h
            .workspaces
            .get()
            .unwrap()
            .local_control()
            .unwrap()
            .requires_local_approval()
    );
    Ok(())
}

const ABC_HEX: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
fn abc_digest() -> [u8; 32] {
    std::array::from_fn(|i| u8::from_str_radix(&ABC_HEX[2 * i..2 * i + 2], 16).unwrap())
}
fn scratch() -> std::fs::File {
    let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let mut options = std::fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0).custom_flags(0x04000000);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .create_new(true)
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    #[cfg(unix)]
    std::fs::remove_file(path).unwrap();
    file
}
impl Connection {
    fn other(&mut self) -> Vec<u8> {
        loop {
            let Some(Event::Other(bytes)) = self
                .channels
                .receive(
                    &mut self.windows,
                    None,
                    |_, _| panic!("unexpected clipboard"),
                    true,
                )
                .unwrap()
            else {
                panic!("expected a file record")
            };
            if !bytes.starts_with(b"RWVD") {
                return bytes;
            }
        }
    }
    fn transfer(&mut self, file: nightjar_core::work_files::File, policy: u64) {
        let started = self.start_transfer(file, policy);
        self.finish_transfer(file.direction, started);
    }

    fn start_transfer(
        &mut self,
        file: nightjar_core::work_files::File,
        policy: u64,
    ) -> nightjar_core::work_files::Transfer {
        use nightjar_core::work_files::{Direction, Pending};
        let mut handle = scratch();
        if file.direction == Direction::Upload {
            std::io::Write::write_all(&mut handle, b"abc").unwrap();
            std::io::Seek::rewind(&mut handle).unwrap();
        }
        let pending = Pending::new(self.windows.session(), self.stamp, file, handle).unwrap();
        let pending = self
            .channels
            .begin_direct_file(&mut self.windows, pending, policy)
            .unwrap();
        let reply = self.other();
        self.channels
            .finish_direct_file(&mut self.windows, pending, &reply)
            .unwrap()
    }

    fn finish_transfer(
        &mut self,
        direction: nightjar_core::work_files::Direction,
        mut tx: nightjar_core::work_files::Transfer,
    ) {
        use nightjar_core::work_files::Direction;
        match direction {
            Direction::Download => {
                let data = self.other();
                let ack = tx.download(self.windows.session(), &data).unwrap();
                self.channels.transport().send(&ack).unwrap();
            }
            Direction::Upload => {
                let data = tx.upload(self.windows.session()).unwrap();
                self.channels.transport().send(&data).unwrap();
                let ack = self.other();
                tx.acknowledge(self.windows.session(), &ack).unwrap();
            }
        }
        let finish = tx.finish(self.windows.session()).unwrap();
        self.channels.transport().send(&finish).unwrap();
        let confirmation = self.other();
        let file = tx.commit(self.windows.session(), &confirmation).unwrap();
        if let Some(file) = file {
            assert_eq!(std::io::read_to_string(file).unwrap(), "abc");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_apps_image_and_direct_files_require_live_controller_grants() -> Result<()> {
    use nightjar_core::{
        work_clipboard::{Format, Item},
        work_files::{Direction, File},
    };
    let work = Work::new().await?;
    let access = work.access();
    let device = access
        .devices
        .iter()
        .find(|d| d.name == "Nightjar")
        .unwrap();
    work.manage(Management::Grant {
        expected_revision: access.revision,
        id: device.id.clone(),
        grant: Grant {
            files_read: true,
            clipboard_write: true,
            ..device.grant
        },
    });
    let t = work.attach(1, SessionAction::Start {});
    let caps = work.client.workstation_status()?.capabilities;
    assert!(caps.multi_app && caps.wheel_input && caps.files_download && caps.clipboard_image);
    let apps = |id, operation| {
        work.client.workstation_apps(&api::AppsRequest {
            request_id: id,
            attachment: t.attachment_token.clone(),
            generation: t.generation,
            operation,
        })
    };
    let launched = apps(2, api::AppsOperation::Launch { app_id: 44 })?;
    assert_eq!(
        launched
            .apps
            .iter()
            .filter(|a| a.state == api::AppState::Running)
            .count(),
        2
    );
    assert_eq!(
        apps(
            3,
            api::AppsOperation::Transfer {
                app_id: 44,
                presentation: 3
            }
        )?
        .apps[1]
            .presentation,
        Some(3)
    );
    assert_eq!(
        apps(4, api::AppsOperation::CloseWindow { app_id: 44 })?.apps[1].state,
        api::AppState::Closed
    );
    permission_required(apps(5, api::AppsOperation::Launch { app_id: 43 }).unwrap_err());
    let mut live = Connection::dial(&t, &config(&work.client, &t))?;
    live.channels.set_capabilities(caps);
    live.channels
        .begin_clipboard(
            &mut live.windows,
            Access {
                read: true,
                write: true,
                ..Default::default()
            },
            Revision::MIN,
        )
        .unwrap();
    let Some(Event::Bound(route)) = live
        .channels
        .receive(
            &mut live.windows,
            None,
            |_, _| panic!("unexpected paste"),
            true,
        )
        .unwrap()
    else {
        panic!("missing clipboard approval")
    };
    live.channels
        .copy(
            &mut live.windows,
            &route,
            Revision::new(2).unwrap(),
            Format::Image,
            |_, _| {
                Ok(Item::Image {
                    width: 128,
                    height: 256,
                    rgba: vec![137; 128 * 256 * 4],
                })
            },
        )
        .unwrap();
    until("child received image", Duration::from_secs(3), || {
        work.child.image.load(Ordering::SeqCst)
    })
    .await;
    let files = |id, operation| {
        work.client.workstation_files(&api::FilesRequest {
            request_id: id,
            attachment: t.attachment_token.clone(),
            generation: t.generation,
            operation,
        })
    };
    let shares = files(6, api::FilesOperation::ListShares {})?;
    assert_eq!(shares.shares[0].share_id, 7);
    let entries = files(
        7,
        api::FilesOperation::ListDirectory {
            share: 7,
            parent_entry: None,
            cursor: None,
        },
    )?;
    let stat = files(
        8,
        api::FilesOperation::Stat {
            share: 7,
            entry: entries.entries[0].entry_id,
        },
    )?;
    let item = stat.entry.unwrap();
    assert_eq!(item.sha256.as_deref(), Some(ABC_HEX));
    live.transfer(
        File {
            direction: Direction::Download,
            share: 7,
            source: item.entry_id,
            version: item.version,
            destination: item.entry_id,
            size: item.size,
            sha256: abc_digest(),
        },
        stat.policy_revision,
    );
    assert!(work.child.downloaded.load(Ordering::SeqCst));
    let upload = files(
        9,
        api::FilesOperation::PrepareUpload {
            share: 7,
            parent_entry: None,
            name: "upload.txt".into(),
            size: 3,
            sha256: ABC_HEX.into(),
        },
    )?
    .upload
    .unwrap();
    live.transfer(
        File {
            direction: Direction::Upload,
            share: upload.share_id,
            source: upload.source_id,
            version: upload.version,
            destination: upload.destination_id,
            size: 3,
            sha256: abc_digest(),
        },
        upload.policy_revision,
    );
    assert!(work.child.uploaded.load(Ordering::SeqCst));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoke_during_stat_prevents_registration_without_waiting_for_hashing() -> Result<()> {
    let work = Work::new().await?;
    let access = work.access();
    let device = access
        .devices
        .iter()
        .find(|d| d.name == "Nightjar")
        .unwrap();
    work.manage(Management::Grant {
        expected_revision: access.revision,
        id: device.id.clone(),
        grant: Grant {
            files_read: true,
            ..device.grant
        },
    });
    let t = work.attach(1, SessionAction::Start {});
    let request = api::FilesRequest {
        request_id: 2,
        attachment: t.attachment_token,
        generation: t.generation,
        operation: api::FilesOperation::Stat {
            share: 7,
            entry: 11,
        },
    };
    let (started, waiting) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    *work.child.pause_stat.lock().unwrap() = Some(WorkerPause { started, resume });
    let client = &work.client;
    std::thread::scope(|scope| {
        let stat = scope.spawn(|| client.workstation_files(&request));
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        work.manage(Management::RevokeAll {
            expected_revision: work.access().revision,
        });
        release.send(()).unwrap();
        assert!(stat.join().unwrap().is_err());
    });
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_window_serve_prioritizes_input_and_clipboard_and_isolates_single_feed_failure()
-> Result<()> {
    use nightjar_core::{
        work_clipboard::{Format, Item},
        work_input::{PEN_BUTTON_TIP, PEN_FLAG_IN_RANGE, PenSample},
        work_video,
    };
    use nightjar_policy::workstation::windows::{PointerAction, ViewSize};

    let work = Work::new().await?;
    let status = work.client.workstation_status()?;
    assert!(
        status.capabilities.pen_input,
        "Workstation capabilities must advertise native pen_input"
    );
    work.child.multi_video.store(true, Ordering::SeqCst);
    let access = work.access();
    let device = access
        .devices
        .iter()
        .find(|d| d.name == "Nightjar")
        .unwrap();
    work.manage(Management::Grant {
        expected_revision: access.revision,
        id: device.id.clone(),
        grant: Grant {
            clipboard_read: true,
            clipboard_write: true,
            tablet: true,
            ..device.grant
        },
    });
    let ticket = work.attach(1, SessionAction::Start {});
    let mut live = Connection::dial(&ticket, &config(&work.client, &ticket))?;
    live.channels.set_capabilities(status.capabilities);

    // Subscribe to both windows (APP_A with slow encode + APP_B interactive).
    let pending = work_video::Pending::new(&mut live.windows, live.stamp, 2).unwrap();
    let (negotiation, req_bytes) = pending
        .negotiate(
            &live.windows,
            live.channels.transport().binding().unwrap(),
            false,
        )
        .unwrap();
    live.channels.transport().send(&req_bytes).unwrap();
    let reply = live.channels.transport().receive().unwrap();
    let (mut video, _) = negotiation
        .accept(
            &mut live.windows,
            live.channels.transport().binding().unwrap(),
            &reply,
        )
        .unwrap();
    let surfaces = live.windows.snapshot().unwrap().surfaces.clone();
    assert_eq!(surfaces.len(), 2);
    let key_a = surfaces[0].key;
    let key_b = surfaces[1].key;

    let mut clip_route = None;
    let mut input_route = None;
    let mut frames_a = 0usize;
    let mut frames_b = 0usize;
    let mut now_us = 1_000u64;
    let drain_once = |live: &mut Connection,
                      video: &mut work_video::Video,
                      clip_route: &mut Option<_>,
                      input_route: &mut Option<_>,
                      frames_a: &mut usize,
                      frames_b: &mut usize,
                      now_us: &mut u64|
     -> Result<bool> {
        let Some(event) = live
            .channels
            .receive(&mut live.windows, None, |r, _| Ok(r), false)
            .map_err(|e| anyhow::anyhow!("receive failed: {e:?}"))?
        else {
            return Ok(false);
        };
        match event {
            Event::Bound(route) if route.service() == Service::Clipboard => {
                *clip_route = Some(route);
            }
            Event::Bound(route) if route.service() == Service::Input => {
                *input_route = Some(route);
            }
            Event::Refused(service) => anyhow::bail!("unexpected refusal of {service:?}"),
            Event::Stopped(route) => anyhow::bail!("unexpected stop of {:?}", route.service()),
            Event::Other(bytes) if bytes.starts_with(b"RWVD") && bytes.len() > 32 => {
                let win = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
                let inc = u64::from_le_bytes(bytes[24..32].try_into().unwrap());
                let key = SurfaceKey::new(WindowId::new(win), Incarnation::new(inc));
                *now_us += 16_000;
                let got = video
                    .receive(&live.windows, key, &bytes[32..], *now_us)
                    .map_err(|e| anyhow::anyhow!("video receive failed: {e:?}"))?;
                if let Some(pic) = got.picture {
                    video
                        .present(&mut live.windows, pic, |_, _| true)
                        .map_err(|e| anyhow::anyhow!("video present failed: {e:?}"))?;
                    if key == key_a {
                        *frames_a += 1;
                    } else if key == key_b {
                        *frames_b += 1;
                    }
                }
            }
            _ => {}
        }
        Ok(true)
    };

    // Wait for both subscribed windows to present at least one frame first.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while (frames_a == 0 || frames_b == 0) && std::time::Instant::now() < deadline {
        if drain_once(
            &mut live,
            &mut video,
            &mut clip_route,
            &mut input_route,
            &mut frames_a,
            &mut frames_b,
            &mut now_us,
        )? {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    assert!(
        frames_a >= 1 && frames_b >= 1,
        "both windows delivered frames (frames_a={frames_a}, frames_b={frames_b})"
    );

    // Bind clipboard (read+write) while both video tracks are actively streaming.
    live.channels
        .begin_clipboard(
            &mut live.windows,
            Access {
                read: true,
                write: true,
                ..Default::default()
            },
            Revision::MIN,
        )
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while clip_route.is_none() && std::time::Instant::now() < deadline {
        if drain_once(
            &mut live,
            &mut video,
            &mut clip_route,
            &mut input_route,
            &mut frames_a,
            &mut frames_b,
            &mut now_us,
        )? {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    assert!(clip_route.is_some(), "clipboard route bound");

    // Bind to the displayed APP_B picture while its next encode is in flight.
    // The listener must deliver that result before validating the bind.
    let (started, encoding) = std::sync::mpsc::channel();
    let (deferred, resume) = std::sync::mpsc::channel();
    *work.child.resume_on_bind.lock().unwrap() = Some(deferred);
    *work.child.pause_second_encode.lock().unwrap() = Some(WorkerPause { started, resume });
    encoding
        .recv_timeout(Duration::from_secs(5))
        .expect("APP_B encode started");
    let _ = live.windows.focus_surface(key_b).unwrap();
    live.channels.begin_input(&mut live.windows, key_b).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while input_route.is_none() && std::time::Instant::now() < deadline {
        if drain_once(
            &mut live,
            &mut video,
            &mut clip_route,
            &mut input_route,
            &mut frames_a,
            &mut frames_b,
            &mut now_us,
        )? {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let input_route = input_route.expect("input route bound on APP_B");
    let clip_route = clip_route.expect("clipboard route");

    // Queue a rapid burst of lbuttondown + keydown + wheel + hwheel + pen + RWCL paste
    // while APP_A is actively running slow video encodes.
    let view = ViewSize {
        width: 640,
        height: 480,
    };
    let down = live
        .windows
        .queue_pointer(key_b, view, 102.0, 88.0, PointerAction::Down(1))
        .unwrap();
    let up = live
        .windows
        .queue_pointer(key_b, view, 102.0, 88.0, PointerAction::Up(1))
        .unwrap();
    let key_down = live.windows.queue_key(0x04, true).unwrap();
    let key_up = live.windows.queue_key(0x04, false).unwrap();
    live.channels
        .dispatch(&mut live.windows, &input_route, down)
        .unwrap();
    live.channels
        .dispatch(&mut live.windows, &input_route, up)
        .unwrap();
    live.channels
        .dispatch(&mut live.windows, &input_route, key_down)
        .unwrap();
    live.channels
        .dispatch(&mut live.windows, &input_route, key_up)
        .unwrap();
    live.channels
        .send_wheel(&mut live.windows, &input_route, 102, 88, 0, 120)
        .unwrap();
    live.channels
        .send_wheel(&mut live.windows, &input_route, 102, 88, 120, 0)
        .unwrap();
    live.channels
        .send_pen(
            &mut live.windows,
            &input_route,
            PenSample {
                x: 110,
                y: 95,
                pressure: 512,
                tilt_x: 10,
                tilt_y: -15,
                buttons: PEN_BUTTON_TIP,
                flags: PEN_FLAG_IN_RANGE,
            },
        )
        .unwrap();
    live.channels
        .send_pen(
            &mut live.windows,
            &input_route,
            PenSample {
                x: 110,
                y: 95,
                pressure: 0,
                tilt_x: 0,
                tilt_y: 0,
                buttons: 0,
                flags: 0,
            },
        )
        .unwrap();
    live.channels
        .copy(
            &mut live.windows,
            &clip_route,
            Revision::new(2).unwrap(),
            Format::Text,
            |_, _| Ok(Item::Text("burst-ok".into())),
        )
        .unwrap();

    until(
        "all queued RWIP + RWCL records delivered ahead of slow video",
        Duration::from_secs(5),
        || {
            drain_once(
                &mut live,
                &mut video,
                &mut None,
                &mut None,
                &mut frames_a,
                &mut frames_b,
                &mut now_us,
            )
            .expect("input and clipboard remain active during the burst");
            work.child.delivered_input.lock().unwrap().len() >= 8
                && work
                    .child
                    .pasted_text
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|s| s == "burst-ok")
        },
    )
    .await;

    // Now fail ONLY APP_A's capture while session isolation remains healthy.
    // The host must retire only APP_A and keep mTLS, APP_B input, and RWCL alive!
    work.child.fail_first_window.store(true, Ordering::SeqCst);
    until(
        "only APP_B remains subscribed",
        Duration::from_secs(5),
        || work.child.only_second_window.load(Ordering::SeqCst),
    )
    .await;
    let frames_b_before = frames_b;
    live.channels
        .send_wheel(&mut live.windows, &input_route, 102, 88, 0, -120)
        .unwrap();
    live.channels
        .copy(
            &mut live.windows,
            &clip_route,
            Revision::new(3).unwrap(),
            Format::Text,
            |_, _| Ok(Item::Text("after-app-a-loss".into())),
        )
        .unwrap();
    until(
        "healthy APP_B input, video, and RWCL survive single-window APP_A failure",
        Duration::from_secs(5),
        || {
            assert!(
                drain_once(
                    &mut live,
                    &mut video,
                    &mut None,
                    &mut None,
                    &mut frames_a,
                    &mut frames_b,
                    &mut now_us,
                )
                .is_ok(),
                "mTLS connection must not drop on isolated single-window feed failure"
            );
            frames_b > frames_b_before
                && work.child.delivered_input.lock().unwrap().len() >= 9
                && work
                    .child
                    .pasted_text
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|s| s == "after-app-a-loss")
        },
    )
    .await;
    Ok(())
}

/// Ask for the current windows. Pictures of the last layout are skipped.
fn subscribe(
    live: &mut Connection,
    revision: u64,
) -> (nightjar_core::work_video::Video, Vec<SurfaceKey>) {
    ask_for_windows(live, revision).unwrap()
}

/// Like [`subscribe`], for a request that the host may refuse.
fn ask_for_windows(
    live: &mut Connection,
    revision: u64,
) -> Result<(nightjar_core::work_video::Video, Vec<SurfaceKey>), nightjar_core::work_video::Error> {
    let asked = request_windows(live, revision);
    let reply = loop {
        let record = live
            .channels
            .transport()
            .receive()
            .expect("the Work connection stays open");
        if record.starts_with(b"RWBN") {
            break record;
        }
    };
    take_windows(live, asked, &reply)
}

/// The first half of [`ask_for_windows`]. Whatever streams goes on until the answer.
fn request_windows(live: &mut Connection, revision: u64) -> nightjar_core::work_video::Negotiation {
    let (negotiation, request) =
        nightjar_core::work_video::Pending::new(&mut live.windows, live.stamp, revision)
            .unwrap()
            .with_window_end(live.channels.capabilities().window_end)
            .negotiate(
                &live.windows,
                live.channels.transport().binding().unwrap(),
                false,
            )
            .unwrap();
    live.channels.transport().send(&request).unwrap();
    negotiation
}

fn take_windows(
    live: &mut Connection,
    asked: nightjar_core::work_video::Negotiation,
    reply: &[u8],
) -> Result<(nightjar_core::work_video::Video, Vec<SurfaceKey>), nightjar_core::work_video::Error> {
    let (video, _) = asked.accept(
        &mut live.windows,
        live.channels.transport().binding().unwrap(),
        reply,
    )?;
    let surfaces = &live.windows.snapshot().unwrap().surfaces;
    Ok((video, surfaces.iter().map(|surface| surface.key).collect()))
}

/// Nightjar's side of one subscription to `N` synthetic windows.
struct Windows<const N: usize> {
    live: Connection,
    video: nightjar_core::work_video::Video,
    keys: [SurfaceKey; N],
    frames: [usize; N],
    ended: Vec<SurfaceKey>,
    now_us: u64,
}

type TwoWindows = Windows<2>;

impl<const N: usize> Windows<N> {
    async fn subscribed(work: &Work) -> Result<Self> {
        work.child.multi_video.store(true, Ordering::SeqCst);
        let ticket = work.attach(1, SessionAction::Start {});
        let mut live = Connection::dial(&ticket, &config(&work.client, &ticket))?;
        live.channels
            .set_capabilities(work.client.workstation_status()?.capabilities);
        Ok(Self::shown_on(live).await)
    }

    async fn shown_on(mut live: Connection) -> Self {
        let (video, keys) = subscribe(&mut live, 2);
        let keys = keys.try_into().expect("every window is open");
        let mut windows = Self {
            live,
            video,
            keys,
            frames: [0; N],
            ended: vec![],
            now_us: 1_000,
        };
        windows.show_pictures().await;
        windows
    }

    /// Ask again, as Nightjar does after the host stopped a window.
    fn renew(&mut self, revision: u64) -> Result<(), nightjar_core::work_video::Error> {
        let (video, keys) = ask_for_windows(&mut self.live, revision)?;
        self.video = video;
        self.keys = keys.try_into().expect("every window is open");
        self.ended.clear();
        Ok(())
    }

    /// Wait for new pictures in every window.
    async fn show_pictures(&mut self) {
        self.frames = [0; N];
        until(
            "every window shows a picture",
            Duration::from_secs(10),
            || {
                self.event();
                self.frames.iter().all(|&frames| frames > 0)
            },
        )
        .await;
    }

    /// Nightjar asks for the clipboard after the first picture of each layout: a new layout
    /// withdraws the consent given on the one before.
    async fn share_clipboard(&mut self) {
        self.live.request_clipboard();
        until("clipboard bound", Duration::from_secs(10), || {
            matches!(
                self.event(),
                Some(Event::Bound(route)) if route.service() == Service::Clipboard
            )
        })
        .await;
    }

    /// Present waiting pictures and return the first other event, if any.
    fn event(&mut self) -> Option<Event> {
        loop {
            let event = self
                .live
                .channels
                .receive(&mut self.live.windows, None, |r, _| Ok(r), false)
                .expect("the Work connection stays open")?;
            let bytes = match event {
                Event::Other(bytes) if bytes.starts_with(b"RWVD") => bytes,
                event => return Some(event),
            };
            let field = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
            let key = SurfaceKey::new(WindowId::new(field(16)), Incarnation::new(field(24)));
            self.now_us += 16_000;
            let received = self
                .video
                .receive(&self.live.windows, key, &bytes[32..], self.now_us)
                .unwrap();
            if received.ended {
                self.ended.push(key);
            }
            if let Some(picture) = received.picture {
                self.video
                    .present(&mut self.live.windows, picture, |_, _| true)
                    .unwrap();
                let index = self.keys.iter().position(|&k| k == key).unwrap();
                self.frames[index] += 1;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_that_does_not_open_leaves_the_others_running() -> Result<()> {
    let work = Work::new().await?;
    work.child.multi_video.store(true, Ordering::SeqCst);
    let refuse = &work.child.refuse_second_window;
    refuse.store(true, Ordering::SeqCst);
    let ticket = work.attach(1, SessionAction::Start {});
    let mut live = Connection::dial(&ticket, &config(&work.client, &ticket))?;
    let (_, keys) = subscribe(&mut live, 2);
    assert_eq!(keys.len(), 1);

    // The next layout tries again.
    refuse.store(false, Ordering::SeqCst);
    let (_, keys) = subscribe(&mut live, 3);
    assert_eq!(keys.len(), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_layout_waits_for_windows_that_are_just_changing() -> Result<()> {
    let work = Work::new().await?;
    work.child.multi_video.store(true, Ordering::SeqCst);
    // Neither window opens in the first two tries.
    work.child.refuse_opens.store(4, Ordering::SeqCst);
    let ticket = work.attach(1, SessionAction::Start {});
    let mut live = Connection::dial(&ticket, &config(&work.client, &ticket))?;
    let (_, keys) = subscribe(&mut live, 2);
    assert_eq!(keys.len(), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nightjar_hears_that_a_window_ended_and_can_get_it_back() -> Result<()> {
    let work = Work::new().await?;
    let mut windows = TwoWindows::subscribed(&work).await?;
    let [first, _] = windows.keys;
    work.child.fail_first_window.store(true, Ordering::SeqCst);
    until("the end of the window", Duration::from_secs(5), || {
        assert!(windows.event().is_none());
        !windows.ended.is_empty()
    })
    .await;
    assert_eq!(windows.ended, [first]);

    work.child.fail_first_window.store(false, Ordering::SeqCst);
    let (_, keys) = subscribe(&mut windows.live, 3);
    assert_eq!(keys.len(), 2);
    Ok(())
}

impl<const N: usize> Windows<N> {
    /// Wait until the host says that `gone` ended, while `goes_on` keeps getting pictures.
    async fn only_ends(&mut self, gone: &[usize], goes_on: usize) {
        let mut gone = gone.iter().map(|&at| self.keys[at]).collect::<Vec<_>>();
        gone.sort();
        until("the end of the windows", Duration::from_secs(5), || {
            self.event();
            self.ended.sort();
            self.ended == gone
        })
        .await;
        let before = self.frames[goes_on];
        until("the other program goes on", Duration::from_secs(5), || {
            self.event();
            self.frames[goes_on] >= before + 5
        })
        .await;
    }

    /// As Nightjar does then: ask for the windows, of which there are `M` now.
    async fn asked_again<const M: usize>(mut self, revision: u64) -> Windows<M> {
        let (video, keys) = subscribe(&mut self.live, revision);
        self.now_shows(video, keys).await
    }

    /// The answer to [`request_windows`].
    async fn answered<const M: usize>(
        mut self,
        asked: nightjar_core::work_video::Negotiation,
    ) -> Windows<M> {
        let mut reply = None;
        until("the answer", Duration::from_secs(10), || {
            if let Some(Event::Other(bytes)) = self.event() {
                reply = Some(bytes);
            }
            reply.is_some()
        })
        .await;
        let (video, keys) = take_windows(&mut self.live, asked, &reply.unwrap()).unwrap();
        self.now_shows(video, keys).await
    }

    async fn now_shows<const M: usize>(
        self,
        video: nightjar_core::work_video::Video,
        keys: Vec<SurfaceKey>,
    ) -> Windows<M> {
        let mut windows = Windows {
            live: self.live,
            video,
            keys: keys.try_into().expect("every window is listed"),
            frames: [0; M],
            ended: vec![],
            now_us: self.now_us,
        };
        windows.show_pictures().await;
        windows
    }

    async fn bind_input(&mut self, at: usize) -> work_connection::Route {
        self.live.windows.focus_surface(self.keys[at]).unwrap();
        self.live
            .channels
            .begin_input(&mut self.live.windows, self.keys[at])
            .unwrap();
        let mut input = None;
        until("input bound", Duration::from_secs(10), || {
            if let Some(Event::Bound(route)) = self.event() {
                input = Some(route);
            }
            input.is_some()
        })
        .await;
        input.unwrap()
    }

    /// Type a letter into one window and see in which one it arrives.
    async fn type_into(&mut self, work: &Work, at: usize) -> Vec<(u64, u16)> {
        let input = self.bind_input(at).await;
        let key = self.live.windows.queue_key(0x04, true).unwrap();
        self.live
            .channels
            .dispatch(&mut self.live.windows, &input, key)
            .unwrap();
        let held = &work.child.held_keys;
        until("the key arrives", Duration::from_secs(5), || {
            self.event();
            !held.lock().unwrap().is_empty()
        })
        .await;
        held.lock().unwrap().clone()
    }
}

/// "Save as" beside another program. The host lists the dialog as a window of its own, and the
/// picture of the window behind it ends once, so that the device asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialog_comes_and_goes_and_another_program_never_stops() -> Result<()> {
    // The dialog closes, or the whole program ends with it open.
    for program_ends in [false, true] {
        let work = Work::new().await?;
        let child = &work.child;
        let mut windows = TwoWindows::subscribed(&work).await?;
        let opened = |count: u64, why: &str| {
            assert_eq!(child.opened.load(Ordering::SeqCst), count, "{why}");
        };
        opened(2, "both programs");

        child.show_only(&[42, 45, 44]);
        child.fail_first_window.store(true, Ordering::SeqCst);
        windows.only_ends(&[0], 1).await;
        child.fail_first_window.store(false, Ordering::SeqCst);
        let mut three = windows.asked_again::<3>(3).await;
        opened(
            4,
            "the window behind the dialog and the dialog, not the other program",
        );
        assert_eq!(three.type_into(&work, 1).await, [(45, 0x04)]);

        child.dialog_closes.store(true, Ordering::SeqCst);
        if program_ends {
            child.show_only(&[44]);
            child.fail_first_window.store(true, Ordering::SeqCst);
            three.only_ends(&[0, 1], 2).await;
            assert!(child.held_keys.lock().unwrap().is_empty());
            let mut one = three.asked_again::<1>(4).await;
            opened(4, "nothing new");
            assert_eq!(one.type_into(&work, 0).await, [(44, 0x04)]);
        } else {
            child.show_only(&[42, 44]);
            three.only_ends(&[1], 2).await;
            assert!(child.held_keys.lock().unwrap().is_empty());
            let mut two = three.asked_again::<2>(4).await;
            opened(4, "nothing new");
            // The keyboard is back in the window that was behind the dialog.
            assert_eq!(two.type_into(&work, 0).await, [(42, 0x04)]);
        }
    }
    Ok(())
}

/// The host has made its list, and a program ends while the window of another one is opened.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_that_closes_while_another_opens_takes_no_other_along() -> Result<()> {
    // Its window is gone, or it stays in the list and gives no more pictures.
    for gone in [true, false] {
        let work = Work::new().await?;
        let windows = TwoWindows::subscribed(&work).await?;
        work.child.show_only(&[42, 44, 45]);
        let closes: Happens = Box::new(move |child| {
            child.fail_first_window.store(true, Ordering::SeqCst);
            if gone {
                child.show_only(&[44, 45]);
            }
        });
        *work.child.while_opening.lock().unwrap() = Some(closes);

        let mut others = windows.asked_again::<2>(3).await;
        assert_eq!(others.type_into(&work, 0).await, [(44, 0x04)]);
        assert_eq!(
            work.child.opened.load(Ordering::SeqCst),
            if gone { 3 } else { 4 },
            "only the one that stays in the list is tried again"
        );
    }
    Ok(())
}

/// A program takes its time to open its window. Whatever streams already goes on meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_that_opens_slowly_stops_no_other_one() -> Result<()> {
    let work = Work::new().await?;
    let mut windows = TwoWindows::subscribed(&work).await?;
    work.child.show_only(&[42, 44, 45]);
    let go = work.child.next_window_waits();
    let asked = request_windows(&mut windows.live, 3);
    until("it is being opened", Duration::from_secs(5), || {
        windows.event();
        work.child.opened.load(Ordering::SeqCst) == 3
    })
    .await;
    windows.show_pictures().await;
    go.send(()).unwrap();
    let mut three = windows.answered::<3>(asked).await;
    assert_eq!(three.type_into(&work, 2).await, [(45, 0x04)]);
    Ok(())
}

/// Its picture ends, for example because its size changed, and it is still in the list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_that_stops_while_another_opens_begins_again() -> Result<()> {
    let work = Work::new().await?;
    let mut windows = TwoWindows::subscribed(&work).await?;
    work.child.show_only(&[42, 44, 45]);
    let go = work.child.next_window_waits();
    let asked = request_windows(&mut windows.live, 3);
    work.child.fail_first_window.store(true, Ordering::SeqCst);
    windows.only_ends(&[0], 1).await;
    work.child.fail_first_window.store(false, Ordering::SeqCst);
    go.send(()).unwrap();
    let mut three = windows.answered::<3>(asked).await;
    assert_eq!(three.type_into(&work, 0).await, [(42, 0x04)]);
    Ok(())
}

/// The connection ends while the first of two new windows is being opened.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_more_opens_for_a_device_that_left() -> Result<()> {
    let work = Work::new().await?;
    let child = &work.child;
    child.show_only(&[42]);
    let mut windows = Windows::<1>::subscribed(&work).await?;
    child.show_only(&[42, 44, 45]);
    let go = child.next_window_waits();
    let _asked = request_windows(&mut windows.live, 3);
    let opened = || child.opened.load(Ordering::SeqCst);
    until(
        "the first one is being opened",
        Duration::from_secs(5),
        || {
            windows.event();
            opened() == 2
        },
    )
    .await;
    drop(windows);
    // The host finds out with the next picture.
    tokio::time::sleep(Duration::from_millis(500)).await;
    go.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(opened(), 2);
    Ok(())
}

/// Nightjar with one window, half an upload done and a shared clipboard. All of it has to
/// outlast the window.
struct OneWindow {
    work: Work,
    windows: Windows<1>,
    upload: nightjar_core::work_files::Transfer,
}

impl OneWindow {
    async fn new() -> Result<Self> {
        use nightjar_core::work_files::{Direction, File};
        let work = Work::new().await?;
        work.child.show_only(&[42]);
        work.child.multi_video.store(true, Ordering::SeqCst);
        let ticket = work.attach(1, SessionAction::Start {});
        let mut live = Connection::dial(&ticket, &config(&work.client, &ticket))?;
        live.channels
            .set_capabilities(work.client.workstation_status()?.capabilities);
        let file = File {
            direction: Direction::Upload,
            share: 7,
            source: 12,
            version: 18,
            destination: 13,
            size: 3,
            sha256: abc_digest(),
        };
        let upload = live.start_transfer(file, 9);
        let mut windows = Windows::shown_on(live).await;
        windows.share_clipboard().await;
        Ok(Self {
            work,
            windows,
            upload,
        })
    }

    /// The only window closes or is minimized, and Nightjar hears of it.
    async fn window_goes_away(&mut self) {
        let child = &self.work.child;
        child.show_only(&[]);
        child.fail_first_window.store(true, Ordering::SeqCst);
        let windows = &mut self.windows;
        until("the end of the window", Duration::from_secs(5), || {
            assert!(windows.event().is_none());
            windows.ended == windows.keys
        })
        .await;
        child.fail_first_window.store(false, Ordering::SeqCst);
    }

    /// The upload ends well and a new copy still arrives.
    async fn everything_else_goes_on(mut self) {
        let live = &mut self.windows.live;
        live.finish_transfer(nightjar_core::work_files::Direction::Upload, self.upload);
        assert!(self.work.child.uploaded.load(Ordering::SeqCst));
        self.windows.share_clipboard().await;
        let live = &mut self.windows.live;
        self.work.child.copy_in_work("still shared".into());
        let mut copied = false;
        until("the copy", Duration::from_secs(5), || {
            let apply = |expected: Revision, item| {
                copied = matches!(
                    item,
                    nightjar_core::work_clipboard::Item::Text(ref text) if text == "still shared"
                );
                Ok(Revision::new(expected.get() + 1).unwrap())
            };
            live.channels
                .receive(&mut live.windows, Some(Revision::MIN), apply, false)
                .expect("the Work connection stays open");
            copied
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_goes_on_without_a_window_until_the_next_one_opens() -> Result<()> {
    use nightjar_core::work_video::Error::Denied;
    // The next one is another program's, or the same one that was only minimized.
    for next in [44, 42] {
        let mut session = OneWindow::new().await?;
        session.window_goes_away().await;
        let polls = &session.work.child.clipboard_polls;
        let before = polls.load(Ordering::SeqCst);
        assert_eq!(session.windows.renew(3).unwrap_err(), Denied);
        assert!(
            polls.load(Ordering::SeqCst) >= before + 5,
            "the clipboard is looked after while the host waits for a window"
        );
        for revision in 4..8 {
            assert_eq!(session.windows.renew(revision).unwrap_err(), Denied);
        }
        session.work.child.show_only(&[next]);
        session.windows.renew(8).unwrap();
        session.windows.show_pictures().await;
        session.everything_else_goes_on().await;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_main_window_that_follows_its_splash_window_is_shown_at_once() -> Result<()> {
    let mut session = OneWindow::new().await?;
    session.window_goes_away().await;
    let child = session.work.child.clone();
    let splash = child.opened.load(Ordering::SeqCst);
    let opens = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        child.show_only(&[42]);
    });
    session.windows.renew(3).unwrap();
    opens.join().unwrap();
    let opened = session.work.child.opened.load(Ordering::SeqCst);
    assert!(
        opened > splash,
        "the main window is opened, not the splash window kept"
    );
    session.windows.show_pictures().await;
    session.everything_else_goes_on().await;
    Ok(())
}

impl Work {
    /// What Windows tells the host when the PC is locked or unlocked `idle` after the last input.
    fn lock(&self, locked: bool, idle: Option<u64>) {
        let host = &self.h.h;
        let idle = idle.map(Duration::from_secs);
        host.work_runtime
            .get()
            .unwrap()
            .pretend_lock(locked, false, idle);
    }

    fn disconnect_on_lock(&self, on: bool) {
        let op = json!({
            "op": "idle_policy",
            "expected_revision": self.access().revision,
            "idle_policy": {
                "mode": "preserve", "timeout_minutes": null, "disconnect_on_lock": on
            },
        });
        self.manage(serde_json::from_value(op).unwrap());
    }

    /// Who is connected, and what the status says about the end of the last visit.
    fn visit(&self) -> (WorkPhase, Option<api::Disconnected>) {
        let status = self.client.workstation_status().unwrap();
        (status.phase, status.disconnected)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_who_locks_the_pc_disconnects_work_and_can_open_it_from_elsewhere() -> Result<()> {
    let work = Work::new().await?;
    work.child.multi_video.store(true, Ordering::SeqCst);
    // The build machine itself may be locked.
    work.lock(false, None);
    let mut ticket = work.attach(1, SessionAction::Start {});
    // A second after the last input, and when Windows doesn't say when that was.
    for (round, idle) in [(2, Some(1)), (3, None)] {
        let mut live = Connection::dial(&ticket, &config(&work.client, &ticket))?;
        let (_, keys) = subscribe(&mut live, round);
        assert_eq!(work.visit(), (WorkPhase::Active, None));

        work.lock(true, idle);
        let locked = (WorkPhase::Detached, Some(api::Disconnected::PcLocked));
        assert_eq!(work.visit(), locked);
        until("the end of the connection", Duration::from_secs(5), || {
            live.channels
                .receive(&mut live.windows, None, |r, _| Ok(r), false)
                .is_err()
        })
        .await;
        assert!(!keys.is_empty());

        // The PC is still locked. Work itself never stopped, or there would be nothing to resume.
        ticket = work.attach(round, SessionAction::Resume {});
        assert_eq!(work.visit(), (WorkPhase::Active, None));
        work.lock(false, idle);
        assert_eq!(work.visit(), (WorkPhase::Active, None));
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_that_came_back_after_somebody_locks_the_pc_is_told_of_it_no_more() -> Result<()> {
    let mut work = Work::new().await?;
    let other = common::second_device(&work.h, "Second", VIEW)?;
    work.grant_to("Second", false);
    work.lock(false, None);
    work.attach(1, SessionAction::Start {});
    work.lock(true, Some(1));
    work.attach(2, SessionAction::Resume {});
    // Another device takes over, so Work goes on without a break.
    let first = std::mem::replace(&mut work.client, other);
    work.attach(3, SessionAction::Handoff {});
    assert_eq!(work.visit(), (WorkPhase::Active, None));
    work.client = first;
    assert_eq!(work.visit(), (WorkPhase::Active, None));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pc_that_locks_itself_disconnects_nobody_and_neither_does_the_switch_turned_off()
-> Result<()> {
    let work = Work::new().await?;
    work.child.multi_video.store(true, Ordering::SeqCst);
    let ticket = work.attach(1, SessionAction::Start {});
    let mut live = Connection::dial(&ticket, &config(&work.client, &ticket))?;
    let _ = subscribe(&mut live, 2);
    let connected = (WorkPhase::Active, None);
    // The build machine itself may be locked.
    work.lock(false, None);
    work.lock(true, Some(15 * 60));
    assert_eq!(work.visit(), connected, "nobody was at the PC");
    work.lock(false, Some(0));

    let host = &work.h.h;
    let runtime = host.work_runtime.get().unwrap();
    runtime.pretend_lock(true, true, Some(Duration::ZERO));
    assert_eq!(
        work.visit(),
        connected,
        "the lock of somebody else's session"
    );

    work.disconnect_on_lock(false);
    work.lock(true, Some(0));
    assert_eq!(work.visit(), connected, "the switch is off");
    // Turning it on is no lock.
    work.disconnect_on_lock(true);
    assert_eq!(work.visit(), connected, "nobody locked the PC since");
    work.lock(false, Some(0));
    work.lock(true, Some(0));
    assert_eq!(work.visit().0, WorkPhase::Detached);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pc_stays_awake_while_a_device_has_work_in_front() -> Result<()> {
    let work = Work::new().await?;
    let pc = butterpollo_stream::wake::fake::Fake::new().on(&work.h.h);
    let held = || pc.held.load(Ordering::SeqCst);
    work.child.show_only(&[42]);
    let mut windows = Windows::<1>::subscribed(&work).await?;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(held(), 0, "Work is only open");

    windows.type_into(&work, 0).await;
    until("the PC is kept awake", Duration::from_secs(5), || {
        windows.event();
        held() == 1
    })
    .await;
    pc.battery.store(true, Ordering::SeqCst);
    until("Windows' own rules", Duration::from_secs(5), || held() == 0).await;
    pc.battery.store(false, Ordering::SeqCst);
    until("the power cord", Duration::from_secs(5), || held() == 1).await;
    drop(windows);
    until("the device is gone", Duration::from_secs(5), || held() == 0).await;
    assert!(!work.child.stopped.load(Ordering::SeqCst));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_list_that_fails_leaves_the_open_windows_alone() -> Result<()> {
    let mut session = OneWindow::new().await?;
    let opened = &session.work.child.opened;
    let before = opened.load(Ordering::SeqCst);
    let failing = &session.work.child.failing_lists;
    failing.store(1, Ordering::SeqCst);
    session.windows.renew(3).unwrap();
    let same = "the same window goes on";
    assert_eq!(opened.load(Ordering::SeqCst), before, "{same}");
    session.windows.show_pictures().await;

    // For longer than the host waits: only the request is refused.
    failing.store(u64::MAX, Ordering::SeqCst);
    assert_eq!(
        session.windows.renew(4).unwrap_err(),
        nightjar_core::work_video::Error::Denied
    );
    failing.store(0, Ordering::SeqCst);
    session.windows.renew(5).unwrap();
    assert_eq!(opened.load(Ordering::SeqCst), before, "{same}");
    session.windows.show_pictures().await;
    session.everything_else_goes_on().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn losing_the_input_window_with_input_still_queued_keeps_the_other_window_updating()
-> Result<()> {
    let work = Work::new().await?;
    let mut windows = TwoWindows::subscribed(&work).await?;
    let [_, second] = windows.keys;
    windows.live.windows.focus_surface(second).unwrap();
    windows
        .live
        .channels
        .begin_input(&mut windows.live.windows, second)
        .unwrap();
    let mut input = None;
    until("input bound", Duration::from_secs(10), || {
        if let Some(event) = windows.event() {
            let Event::Bound(route) = event else {
                panic!("input was not accepted");
            };
            input = Some(route);
        }
        input.is_some()
    })
    .await;
    let input = input.unwrap();

    // Hold the window's encoder, so the host has to queue the key.
    let (started, encoding) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    *work.child.pause_second_encode.lock().unwrap() = Some(WorkerPause { started, resume });
    encoding
        .recv_timeout(Duration::from_secs(5))
        .expect("second window started encoding");
    let key = windows.live.windows.queue_key(0x04, true).unwrap();
    windows
        .live
        .channels
        .dispatch(&mut windows.live.windows, &input, key)
        .unwrap();
    // The host checks the input target every 500 ms and reads the connection in
    // between, so after two more checks the key is queued.
    let target = work.child.input_target.clone();
    let queued = target.checks.load(Ordering::SeqCst) + 2;
    until("the key is queued", Duration::from_secs(4), || {
        assert!(windows.event().is_none());
        target.checks.load(Ordering::SeqCst) >= queued
    })
    .await;
    target.lost.store(true, Ordering::SeqCst);
    until("the host stops input", Duration::from_secs(3), || {
        matches!(windows.event(), Some(Event::Stopped(route)) if route.service() == Service::Input)
    })
    .await;

    let before = windows.frames;
    until(
        "the first window keeps updating",
        Duration::from_secs(3),
        || {
            windows.event();
            windows.frames[0] >= before[0] + 3
        },
    )
    .await;
    release.send(()).unwrap();
    until(
        "the second window keeps updating",
        Duration::from_secs(5),
        || {
            windows.event();
            windows.frames[1] >= before[1] + 2
        },
    )
    .await;
    assert!(
        work.child.delivered_input.lock().unwrap().is_empty(),
        "a key queued for the lost target must never be delivered"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_encoder_of_another_window_does_not_hold_up_the_connection() -> Result<()> {
    let work = Work::new().await?;
    let mut windows = TwoWindows::subscribed(&work).await?;
    let [first, _] = windows.keys;
    windows.live.request_clipboard();
    until("clipboard bound", Duration::from_secs(10), || {
        matches!(windows.event(), Some(Event::Bound(route)) if route.service() == Service::Clipboard)
    })
    .await;

    // Hold the second window's encoder, so the host has to put off binding input
    // to the first one.
    let (started, encoding) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let (deferred, waiting) = std::sync::mpsc::channel();
    *work.child.resume_on_bind.lock().unwrap() = Some(deferred);
    *work.child.pause_second_encode.lock().unwrap() = Some(WorkerPause { started, resume });
    encoding
        .recv_timeout(Duration::from_secs(5))
        .expect("second window started encoding");
    windows.live.windows.focus_surface(first).unwrap();
    windows
        .live
        .channels
        .begin_input(&mut windows.live.windows, first)
        .unwrap();
    waiting
        .recv_timeout(Duration::from_secs(2))
        .expect("the host puts off the input binding");

    // The host looks at the clipboard every 25 ms, unless it waits for the encoder.
    let polls = &work.child.clipboard_polls;
    let before = polls.load(Ordering::SeqCst);
    until(
        "the host keeps serving the connection",
        Duration::from_secs(3),
        || {
            assert!(windows.event().is_none(), "input waits for the encoder");
            polls.load(Ordering::SeqCst) >= before + 3
        },
    )
    .await;

    release.send(()).unwrap();
    until("input bound", Duration::from_secs(5), || {
        matches!(windows.event(), Some(Event::Bound(route)) if route.service() == Service::Input)
    })
    .await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keys_typed_right_before_a_window_switch_still_arrive() -> Result<()> {
    use host::presentation::feed::input::Event as Delivered;
    let work = Work::new().await?;
    let mut windows = TwoWindows::subscribed(&work).await?;
    let [first, second] = windows.keys;
    windows.live.request_clipboard();
    until("clipboard bound", Duration::from_secs(10), || {
        matches!(windows.event(), Some(Event::Bound(route)) if route.service() == Service::Clipboard)
    })
    .await;
    windows.live.windows.focus_surface(second).unwrap();
    windows
        .live
        .channels
        .begin_input(&mut windows.live.windows, second)
        .unwrap();
    let mut input = None;
    until("input bound", Duration::from_secs(10), || {
        if let Some(Event::Bound(route)) = windows.event() {
            input = Some(route);
        }
        input.is_some()
    })
    .await;
    let input = input.unwrap();

    // Hold the window's encoder, so the host has to queue what is typed.
    let (started, encoding) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    *work.child.pause_second_encode.lock().unwrap() = Some(WorkerPause { started, resume });
    encoding
        .recv_timeout(Duration::from_secs(5))
        .expect("second window started encoding");
    let live = &mut windows.live;
    for down in [true, false] {
        let key = live.windows.queue_key(0x04, down).unwrap();
        live.channels
            .dispatch(&mut live.windows, &input, key)
            .unwrap();
    }
    live.channels.stop(&mut live.windows, &input).unwrap();
    live.windows.focus_surface(first).unwrap();
    live.channels.begin_input(&mut live.windows, first).unwrap();

    // Every look at the clipboard comes after a read of the connection.
    let polls = &work.child.clipboard_polls;
    let read = polls.load(Ordering::SeqCst) + 5;
    until("the host read it all", Duration::from_secs(3), || {
        assert!(windows.event().is_none(), "the switch waits for the keys");
        polls.load(Ordering::SeqCst) >= read
    })
    .await;
    assert!(work.child.delivered_input.lock().unwrap().is_empty());

    release.send(()).unwrap();
    until("input switched", Duration::from_secs(5), || {
        matches!(windows.event(), Some(Event::Bound(route)) if route.service() == Service::Input)
    })
    .await;
    let delivered = work.child.delivered_input.lock().unwrap();
    assert!(
        matches!(
            delivered[..],
            [
                Delivered::Key {
                    code: 4,
                    down: true
                },
                Delivered::Key {
                    code: 4,
                    down: false
                },
            ]
        ),
        "{} events arrived, not one press and one release",
        delivered.len()
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_key_stays_held_after_a_window_switch() -> Result<()> {
    use host::presentation::feed::input::Event as Delivered;
    let work = Work::new().await?;
    let mut windows = TwoWindows::subscribed(&work).await?;
    let mut input = None;
    // The host numbers its windows at random. The first key held shows whose window it is.
    let mut apps = [None; 2];
    for switch in 0..30u16 {
        let key = windows.keys[usize::from(switch % 2)];
        if let Some(old) = input.take() {
            windows
                .live
                .channels
                .stop(&mut windows.live.windows, &old)
                .unwrap();
        }
        windows.live.windows.focus_surface(key).unwrap();
        windows
            .live
            .channels
            .begin_input(&mut windows.live.windows, key)
            .unwrap();
        until("input bound", Duration::from_secs(10), || {
            if let Some(Event::Bound(route)) = windows.event() {
                input = Some(route);
            }
            input.is_some()
        })
        .await;
        let held = &work.child.held_keys;
        assert!(held.lock().unwrap().is_empty(), "switch {switch}");

        // Hold a key. In every third window it is still on its way when the focus moves.
        let code = 4 + switch % 20;
        let live = &mut windows.live;
        let press = live.windows.queue_key(code.into(), true).unwrap();
        live.channels
            .dispatch(&mut live.windows, input.as_ref().unwrap(), press)
            .unwrap();
        if switch % 3 != 0 {
            let mut app = 0;
            until("the key is held", Duration::from_secs(5), || {
                windows.event();
                match held.lock().unwrap()[..] {
                    [(holder, pressed)] if pressed == code => app = holder,
                    _ => return false,
                }
                true
            })
            .await;
            let known = *apps[usize::from(switch % 2)].get_or_insert(app);
            assert_eq!(known, app, "switch {switch} typed into the other window");
        }
    }
    windows
        .live
        .channels
        .stop(&mut windows.live.windows, &input.unwrap())
        .unwrap();
    until("the last key is let go", Duration::from_secs(5), || {
        windows.event();
        work.child.held_keys.lock().unwrap().is_empty()
            && work
                .child
                .delivered_input
                .lock()
                .unwrap()
                .iter()
                .filter(|event| matches!(event, Delivered::Key { down: true, .. }))
                .count()
                == 30
    })
    .await;
    assert!(apps[0].is_some() && apps[1].is_some() && apps[0] != apps[1]);
    Ok(())
}

/// Work with one window that has the keyboard.
struct Typist {
    windows: TwoWindows,
    input: work_connection::Route,
    typed: usize,
}

impl Typist {
    async fn at(work: &Work) -> Result<Self> {
        let mut windows = TwoWindows::subscribed(work).await?;
        let key = windows.keys[1];
        let live = &mut windows.live;
        live.windows.focus_surface(key).unwrap();
        live.channels.begin_input(&mut live.windows, key).unwrap();
        let mut input = None;
        until("input bound", common::LOADED, || {
            if let Some(Event::Bound(route)) = windows.event() {
                input = Some(route);
            }
            input.is_some()
        })
        .await;
        Ok(Self {
            windows,
            input: input.unwrap(),
            typed: 0,
        })
    }

    /// Both windows show new pictures, and a key reaches its window and is let go.
    async fn goes_on(&mut self, work: &Work) {
        self.windows.show_pictures().await;
        let live = &mut self.windows.live;
        for down in [true, false] {
            let key = live.windows.queue_key(0x04, down).unwrap();
            live.channels
                .dispatch(&mut live.windows, &self.input, key)
                .unwrap();
        }
        self.typed += 2;
        until("the key in Work", common::LOADED, || {
            assert!(self.windows.event().is_none());
            work.child.delivered_input.lock().unwrap().len() >= self.typed
        })
        .await;
        assert_eq!(work.child.delivered_input.lock().unwrap().len(), self.typed);
        assert!(work.child.held_keys.lock().unwrap().is_empty());
    }
}

/// An ordinary stream of the PC's own session.
enum Game {
    /// Nightjar's second window, on the device that also has Work open.
    SameDevice(
        Arc<butterpollo_stream::state::Session>,
        Box<nightjar_core::session::Session>,
        common::Recorder,
    ),
    /// Moonlight on another paired device.
    OtherDevice(
        Arc<butterpollo_stream::state::Session>,
        Box<butterpollo_gamestream::reconnect_harness::Client>,
    ),
}

impl Game {
    async fn start(work: &Work, same_device: bool) -> Result<Self> {
        Ok(if same_device {
            let (_, session, stream, recorder) = common::stream(&work.h, &work.client).await?;
            Self::SameDevice(session, Box::new(stream), recorder)
        } else {
            let launch = work.h.launch(0, false).await?;
            let (session, client) = work.h.play(&launch).await?;
            Self::OtherDevice(session, Box::new(client))
        })
    }

    fn frames(&self) -> usize {
        match self {
            Self::SameDevice(_, _, recorder) => recorder.frames(),
            Self::OtherDevice(_, client) => client.frames.load(Ordering::Acquire),
        }
    }

    async fn goes_on(&self) {
        let before = self.frames();
        until("new pictures of the game", common::LOADED, || {
            self.frames() > before + 5
        })
        .await;
        let (Self::SameDevice(session, ..) | Self::OtherDevice(session, _)) = self;
        assert!(!session.stopping());
    }

    async fn stop(self, work: &Work) -> Result<()> {
        match self {
            Self::SameDevice(session, stream, recorder) => {
                stream.stop();
                until("the game stream ended", common::LOADED, || {
                    session.stopping()
                })
                .await;
                assert_eq!(recorder.seen(|seen| seen.terminated), None);
            }
            Self::OtherDevice(session, client) => work.h.end(&session, *client).await?,
        }
        until("the game stream was released", common::LOADED, || {
            work.h.h.sessions.lock().unwrap().idle()
        })
        .await;
        Ok(())
    }
}

/// Private work and a game at the same time: Work beside an ordinary stream of the PC's own
/// session, from two devices and from two Nightjar windows on one device. Windows' own part,
/// the child session's sound and controllers, needs a real PC.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_and_a_game_stream_run_side_by_side() -> Result<()> {
    for same_device in [true, false] {
        // The game starts and ends while Work is in use.
        let work = Work::new().await?;
        common::paired(&work.h, |device| device.perm = u32::MAX);
        let mut typist = Typist::at(&work).await?;
        typist.goes_on(&work).await;
        let game = Game::start(&work, same_device).await?;
        for _ in 0..3 {
            typist.goes_on(&work).await;
            game.goes_on().await;
        }
        game.stop(&work).await?;
        typist.goes_on(&work).await;

        // Work starts and is left while the game runs.
        let work = Work::new().await?;
        common::paired(&work.h, |device| device.perm = u32::MAX);
        let game = Game::start(&work, same_device).await?;
        game.goes_on().await;
        let mut typist = Typist::at(&work).await?;
        for _ in 0..3 {
            typist.goes_on(&work).await;
            game.goes_on().await;
        }
        drop(typist);
        host_detached(&work).await;
        game.goes_on().await;
        game.stop(&work).await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_hundred_copies_in_both_directions_all_arrive() -> Result<()> {
    use nightjar_core::work_clipboard::{Format, Item};
    let work = Work::new().await?;
    let access = work.access();
    let device = access
        .devices
        .iter()
        .find(|d| d.name == "Nightjar")
        .unwrap();
    work.manage(Management::Grant {
        expected_revision: access.revision,
        id: device.id.clone(),
        grant: Grant {
            clipboard_read: true,
            clipboard_write: true,
            ..device.grant
        },
    });
    // What was copied before the two are connected stays where it is.
    work.child.copy_in_work("from before".into());
    let ticket = work.attach(1, SessionAction::Start {});
    let mut live = Connection::dial(&ticket, &config(&work.client, &ticket))?;
    live.channels
        .set_capabilities(work.client.workstation_status()?.capabilities);
    // Nightjar's own clipboard: its revision and the last text from the workstation.
    let mut local = Revision::MIN;
    let mut received = Vec::new();
    let both = Access {
        read: true,
        write: true,
        ..Default::default()
    };
    live.channels
        .begin_interleaved_clipboard(&mut live.windows, both, local)
        .unwrap();
    let mut route = None;
    let step = |live: &mut Connection, local: &mut Revision, received: &mut Vec<String>| {
        let apply = |expected: Revision, item: Item| {
            let Item::Text(text) = &item else {
                panic!("expected text");
            };
            received.push(text.clone());
            Ok(Revision::new(expected.get() + 1).unwrap())
        };
        match live
            .channels
            .receive(&mut live.windows, Some(*local), apply, false)
            .expect("the Work connection stays open")
        {
            Some(Event::Bound(bound)) => return Some(bound),
            Some(Event::Received(_)) => *local = Revision::new(local.get() + 1).unwrap(),
            Some(_) => panic!("the clipboard stays shared"),
            None => {}
        }
        None
    };
    until("clipboard bound", Duration::from_secs(10), || {
        route = route.take().or(step(&mut live, &mut local, &mut received));
        route.is_some()
    })
    .await;
    let route = route.unwrap();
    for i in 0..200u64 {
        // Another program has the clipboard open during every fifth copy, and longer
        // during every fiftieth.
        let busy = if i % 50 == 49 {
            3
        } else {
            u64::from(i % 5 == 4)
        };
        work.child.clipboard_busy.store(busy, Ordering::SeqCst);
        let copy = format!("copy {i}");
        // Runs of the same direction and changes of direction both occur.
        if i / 3 % 2 == 0 {
            work.child.copy_in_work(copy.clone());
            until(&copy, Duration::from_secs(5), || {
                step(&mut live, &mut local, &mut received);
                received.last() == Some(&copy)
            })
            .await;
        } else {
            local = Revision::new(local.get() + 1).unwrap();
            live.channels
                .queue_copy(&mut live.windows, &route, local, Format::Text, |_, _| {
                    Ok(Item::Text(copy.clone()))
                })
                .unwrap();
            until(&copy, Duration::from_secs(5), || {
                if live.channels.clipboard_copy_pending(&route) {
                    live.channels
                        .flush_clipboard(&mut live.windows, &route)
                        .unwrap();
                }
                step(&mut live, &mut local, &mut received);
                work.child.pasted_text.lock().unwrap().last() == Some(&copy)
            })
            .await;
        }
    }
    // Each one arrived once, and nothing was sent back.
    let pasted = work.child.pasted_text.lock().unwrap();
    assert_eq!(
        received.len() + pasted.len(),
        200,
        "{received:?} {pasted:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_file_request_leaves_the_session_usable() -> Result<()> {
    use nightjar_core::work_files::{self, Direction, File, Pending};
    let work = Work::new().await?;
    let access = work.access();
    let device = access
        .devices
        .iter()
        .find(|d| d.name == "Nightjar")
        .unwrap();
    work.manage(Management::Grant {
        expected_revision: access.revision,
        id: device.id.clone(),
        grant: Grant {
            files_read: true,
            ..device.grant
        },
    });
    let ticket = work.attach(1, SessionAction::Start {});
    let mut live = Connection::dial(&ticket, &config(&work.client, &ticket))?;
    live.channels
        .set_capabilities(work.client.workstation_status()?.capabilities);
    let file = File {
        direction: Direction::Download,
        share: 7,
        source: 11,
        version: 17,
        destination: 11,
        size: 3,
        sha256: abc_digest(),
    };
    for refusal in [FileRefusal::NoLongerOffered, FileRefusal::FolderNotShared] {
        *work.child.file_refusal.lock().unwrap() = Some(refusal);
        let pending = Pending::new(live.windows.session(), live.stamp, file, scratch()).unwrap();
        let pending = live
            .channels
            .begin_direct_file(&mut live.windows, pending, 9)
            .unwrap();
        let reply = live.other();
        assert!(
            matches!(
                live.channels
                    .finish_direct_file(&mut live.windows, pending, &reply),
                Err(work_files::Error::Denied)
            ),
            "{refusal:?}"
        );
    }
    live.transfer(file, 9);
    assert!(work.child.downloaded.load(Ordering::SeqCst));
    Ok(())
}
