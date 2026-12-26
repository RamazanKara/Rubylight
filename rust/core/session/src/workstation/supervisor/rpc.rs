//! Worker service messages and the authorization fence on each private desktop.
//!
//! The platform must pin the peer before using this protocol. A request on this
//! channel conveys no authority by itself, even after the program was approved.

use super::MAX_APPLICATIONS;
use anyhow::{Result, ensure};
use bulk::{Kind, Payload};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

pub mod bulk;
pub mod media_wire;

#[derive(Serialize, Deserialize)]
pub enum Operation {
    Observe,
    Inventory,
    Resize {
        previous: Vec<u8>,
        desired: Vec<u8>,
        /// Openbox can reject a shrink before the current input socket closes.
        #[cfg(target_os = "linux")]
        preflight: bool,
    },
    First,
    Desktop {
        app: u64,
        generation: u64,
    },
    Terminal {
        app: u64,
        generation: u64,
    },
    Restart {
        generation: u64,
    },
    Clipboard,
    ClearClipboard {
        pending: Option<u32>,
    },
    Read(u32, Kind),
    Write(u32, Payload),
    Playback {
        route: u64,
        limit: u8,
    },
    StopPlayback(u64),
    Close {
        app: u64,
        pid: u32,
        created: u64,
        wait: bool,
    },
    Browser {
        visit: u64,
        app: u64,
        event: [u8; 16],
        wheel: Option<(i16, bool)>,
    },
    ReleaseBrowser(u64),
    Release {
        input: bool,
        media: bool,
    },
    /// Capture and encode a picture of the game worker's own test window.
    GameProbe {
        generation: u64,
    },
    /// What the running game's next stream is encoded as.
    GameVideo {
        app: u32,
        video: Box<butterpollo_media_policy::workstation::app_video::AppVideo>,
    },
    /// What a program in this session reads from its only controller.
    GamePad,
}

impl Operation {
    /// For the log. What a request carries stays out of it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Inventory => "inventory",
            Self::Resize { .. } => "resize",
            Self::First => "first",
            Self::Desktop { .. } => "desktop",
            Self::Terminal { .. } => "terminal",
            Self::Restart { .. } => "restart",
            Self::Close { .. } => "close",
            Self::Release { .. } => "release",
            Self::GameProbe { .. } | Self::GameVideo { .. } | Self::GamePad => "game",
            _ => "other",
        }
    }
    /// A game's worker does nothing for Work, and the other way round. Both
    /// only observe, list what runs, size their own display and let go.
    pub fn serves(&self, game: bool) -> bool {
        match self {
            Self::Observe | Self::Inventory | Self::Resize { .. } | Self::Release { .. } => true,
            Self::GameProbe { .. } | Self::GameVideo { .. } | Self::GamePad => game,
            _ => !game,
        }
    }

    /// Whether the worker's own checks between two pictures are enough around this one. All
    /// others get a full look at the session before and after.
    pub fn checks_as_a_picture(&self, game: bool) -> bool {
        match self {
            Self::Clipboard => true,
            Self::Inventory => game,
            _ => false,
        }
    }
}
#[derive(Serialize, Deserialize)]
pub struct Process {
    pub app: u64,
    pub pid: u32,
    pub created: u64,
    pub size: Option<(u32, u32)>,
    pub additional: Vec<u64>,
}
/// One 5 ms stereo block from a pinned child process mix. The age is
/// measured relative to the start of the worker call, never a wall clock.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackPacket {
    pub age_us: u32,
    pub samples: Vec<i16>,
}
impl Drop for PlaybackPacket {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.samples);
    }
}
#[derive(Serialize, Deserialize)]
pub enum Answer {
    Sample {
        leases: [u64; 5],
        n: u64,
        /// In one sample only.
        first_sound: Option<FirstSound>,
    },
    Inventory {
        displays: Vec<u8>,
        processes: Vec<Process>,
    },
    Frame(u64),
    Revision(u32, Option<Kind>),
    /// A private selection conversion is running. Poll Read again with the same revision.
    Reading,
    Data(Payload),
    Audio(Vec<PlaybackPacket>),
    /// `None` unless the session has exactly one controller.
    Pad(Option<crate::workstation::game::pad::State>),
    Done,
    Denied,
    /// The first program shows no picture, but the session goes on.
    NoPicture(LastWords),
    Authorize,
}

/// Where a helper's work failed. Only these names and a number reach the host's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HelperStep {
    /// Setup and requests on the control pipe.
    Control,
    /// The regular check of the programs that may be heard.
    Sound,
    /// A request, before or after what it asks for.
    Request,
    /// The worker's identity, sound output or clipboard.
    Worker,
    /// The session's display or controllers.
    Routes,
    FirstProgram,
    FirstWindow,
    FirstCapture,
    FirstPicture,
    FirstEncoder,
}

impl std::fmt::Display for HelperStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Name the step of an error that has no name yet. The innermost one counts.
pub fn during<T>(step: HelperStep, result: Result<T>) -> Result<T> {
    result.map_err(|error| match error.downcast_ref::<HelperStep>() {
        Some(_) => error,
        None => error.context(step),
    })
}

/// What a helper still says about an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LastWords {
    pub step: HelperStep,
    /// Platform error code without arguments or user content.
    pub status: Option<i32>,
}

impl LastWords {
    pub fn from_error(error: &anyhow::Error, status: Option<i32>) -> Self {
        Self {
            step: error.downcast_ref().copied().unwrap_or(HelperStep::Control),
            status,
        }
    }
}

/// How a session's speakers opened for the first time, for the host's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstSound {
    /// What became of the question to the client.
    pub client: Step,
    /// What became of the opening after it.
    pub speakers: Step,
    /// How long the opening took: ten seconds if it had to wait for the client.
    pub ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Done,
    /// A program had its sound open before.
    TooLate,
    /// Left out, because the step before it failed.
    NotTried,
    /// With Windows' error number, if there is one.
    Refused(Option<i32>),
}

#[derive(Serialize, Deserialize)]
pub struct Envelope<T> {
    pub generation: u64,
    pub sequence: u64,
    pub body: T,
}

type FenceCheck = Box<dyn Fn() -> bool>;

thread_local! {
    static ACTIVE_FENCE: std::cell::RefCell<Option<FenceCheck>> = const { std::cell::RefCell::new(None) };
}

/// Scoped thread-local fence probe installed by the helper service loop while
/// dispatching child commands so wait loops can detect worker cancellation
/// without consuming IPC authorization exchanges.
pub struct FenceScope(Option<FenceCheck>);

impl FenceScope {
    pub fn enter(check: impl Fn() -> bool + 'static) -> Self {
        let prev = ACTIVE_FENCE.with(|slot| slot.borrow_mut().replace(Box::new(check)));
        Self(prev)
    }
}

impl Drop for FenceScope {
    fn drop(&mut self) {
        let prev = self.0.take();
        ACTIVE_FENCE.with(|slot| *slot.borrow_mut() = prev);
    }
}

/// Returns `true` if the active helper service dispatch has observed a worker
/// fence/cancellation signal, without issuing an IPC authorization exchange.
pub fn fenced() -> bool {
    ACTIVE_FENCE.with(|slot| slot.borrow().as_ref().is_some_and(|check| check()))
}

pub fn authorization_limit(op: &Operation) -> usize {
    match op {
        Operation::Restart { .. } => 2 * MAX_APPLICATIONS,
        // Initial and rebound browser input authorizes once before creating
        // private input and a second time immediately before dispatching the event.
        Operation::Browser { .. } => 2,
        _ => 1,
    }
}

pub trait CallChannel {
    fn send_frame(&mut self, bytes: &[u8]) -> Result<()>;
    fn recv_frame(&mut self) -> Result<Vec<u8>>;
    fn send_payload(&mut self, data: &Payload) -> Result<()>;
    fn recv_payload(&mut self, data: &mut Payload) -> Result<()>;
}

pub fn drive_call_exchange(
    channel: &mut impl CallChannel,
    generation: u64,
    seq: u64,
    op: &Operation,
    lost: &AtomicBool,
    mut authorize: impl FnMut() -> Result<bool>,
    mut recheck_pin: impl FnMut() -> Result<()>,
) -> Result<Answer> {
    let limit = authorization_limit(op);
    let request = serde_json::to_vec(&Envelope {
        generation,
        sequence: seq,
        body: op,
    })?;
    ensure!(request.len() <= 65536);
    channel.send_frame(&request)?;
    if let Operation::Write(_, data) = op {
        channel.send_payload(data)?;
    }
    let mut asked = 0usize;
    loop {
        let raw = channel.recv_frame()?;
        let mut r: Envelope<Answer> = serde_json::from_slice(&raw)?;
        ensure!(r.sequence == seq && generation == r.generation);
        if matches!(r.body, Answer::Authorize) {
            ensure!(asked < limit);
            asked += 1;
            let authorized = !lost.load(Ordering::Acquire) && authorize()?;
            let reply = serde_json::to_vec(&Envelope {
                generation,
                sequence: seq,
                body: authorized,
            })?;
            ensure!(reply.len() <= 65536);
            channel.send_frame(&reply)?;
            continue;
        }
        if let Answer::Data(data) = &mut r.body {
            channel.recv_payload(data)?;
        }
        recheck_pin()?;
        ensure!(!lost.load(Ordering::Acquire));
        return Ok(r.body);
    }
}

/// The worker's answer to [`Operation::Inventory`].
///
/// A window that opens, closes or shows a message while the worker looks fails the whole list.
/// That alone says nothing about the session. `prove` checks everything else again: if it still
/// holds, only this request is refused and the next one looks again. If it doesn't, the worker
/// ends, as after every other failed check.
pub fn inventory_answer(
    displays: Vec<u8>,
    listed: Result<Vec<Process>>,
    prove: impl FnOnce() -> Result<()>,
) -> Result<Answer> {
    match listed {
        Ok(processes) => Ok(Answer::Inventory {
            displays,
            processes,
        }),
        Err(_) => prove().map(|()| Answer::Denied),
    }
}

/// Keep service observations bound to the independently verified session.
/// Each nonzero lease must come from a live route check inside the worker.
pub fn verified_sample(
    session: crate::workstation::SessionEvidence,
    [display, audio, desktop, clipboard, device]: [u64; 5],
    n: u64,
) -> Result<crate::workstation::IsolationEvidence> {
    use crate::workstation::{
        ClipboardBoundary, DeviceBoundary, InputBoundary, IsolationEvidence, MediaBoundary,
    };
    let isolated = session.console_session_id != session.target.session_id;
    let proof = IsolationEvidence {
        session,
        sample: n,
        media: MediaBoundary {
            display_lease: display,
            audio_lease: audio,
            display_bound: display != 0,
            audio_bound: audio != 0,
        },
        input: InputBoundary {
            desktop_lease: desktop,
            targets_worker: desktop != 0,
            console_isolated: isolated,
            supported: desktop != 0,
        },
        clipboard: ClipboardBoundary {
            clipboard_lease: clipboard,
            isolated: clipboard != 0,
        },
        device: DeviceBoundary {
            device_lease: device,
            isolated: device != 0,
        },
    };
    proof
        .verify()
        .map_err(|_| anyhow::anyhow!("unverified Work routes"))?;
    Ok(proof)
}
