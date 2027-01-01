//! Mid-stream bitrate and frame-rate changes a client asks for (control message 0x553C,
//! `rubylight_protocol::rate_change`), for a client that launched with `rlRateChange=1`.
//!
//! The control thread decides each request with [`decide`]. A bitrate is capped by the
//! device's `max_bitrate` and the codec's runtime cap
//! ([`crate::stream_policy::runtime_bitrate_kbps_for`])
//! and reaches the encoder on its next frame, which AMF takes without a keyframe. It is in
//! the unit of the launch: for a client that sent the bitrate its user set, the encoder gets
//! what a launch with that number would have
//! ([`crate::stream_policy::runtime_encoder_kbps`]), and every answer names the stream's
//! bitrate in that unit ([`RateChanges::client_bitrate_kbps`]). A rate is
//! capped by the encoder's measured throughput at the stream's size and becomes a mode
//! switch in [`crate::reconfigure::Reconfiguration`], applied by the session loop like a
//! 0x5532 request. [`RateChanges`] holds a switching rate's answer until the session loop
//! ran it or went back, and every answer until the control thread sends it. The answer to a
//! bitrate also waits a moment for an encoder that may not run at it ([`Settled`]), and then
//! names the one the encoder really runs at. A stream that
//! never launched with `rlRateChange` takes none and answers none.
use crate::extensions::LaunchSwitch;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use crate::reconfigure::{self, Mode, Reconfiguration};
use crate::rtsp::Negotiated;
use butterpollo_config::config::Config;

pub use rubylight_protocol::rate_change::{
    LAUNCH_PARAMETER, MAX_FPS_MILLIHZ, MIN_FPS_MILLIHZ, Outcome, RATE_CHANGE_MESSAGE_TYPE,
    RateChangeRequest, RateChangeResult, Reason, Status,
};

/// A throughput the encoder does not report allows this rate, as WebRTC's offer does.
const UNKNOWN_THROUGHPUT_MILLIHZ: u32 = 60_000;

/// How long the answer to a new bitrate waits for the encoder to take it, or to open again for it
/// ([`RateChanges::settled`]). After that it names the bitrate as set: a client may hold its next
/// change, a step down after a loss included, until it has the answer.
const ENCODER_WAIT: Duration = Duration::from_millis(300);

/// The client's `rlRateChange` launch choice: off when it sent none, an error for a value
/// other than `0` or `1`.
pub fn launch_choice(choice: LaunchSwitch) -> Result<bool> {
    match choice {
        LaunchSwitch::Absent | LaunchSwitch::Off => Ok(false),
        LaunchSwitch::On => Ok(true),
        LaunchSwitch::Invalid => bail!("invalid {LAUNCH_PARAMETER}"),
    }
}

/// The highest rate the encoder takes in real time at `size`, in millihertz:
/// `mb_rate` is its 16x16 macroblocks per second for the stream's codec (0 when the driver
/// reports none). `cap` is the host's `max_stream_resolution`: the display keeps `size`, but the
/// encoder gets no larger picture than that. The rate the stream runs at is always allowed, and
/// so is the launch rate when the throughput is unknown.
pub fn fps_ceiling_millihz(
    mb_rate: u64,
    size: (u32, u32),
    cap: Option<(u32, u32)>,
    current_millihz: u32,
    launch_millihz: u32,
) -> u32 {
    let (width, height) = crate::display_policy::capped_encode_size(size, cap);
    let macroblocks = u64::from(width.div_ceil(16)) * u64::from(height.div_ceil(16));
    let measured = if mb_rate == 0 || macroblocks == 0 {
        UNKNOWN_THROUGHPUT_MILLIHZ.max(launch_millihz)
    } else {
        (u128::from(mb_rate) * 1000 / u128::from(macroblocks)).min(u128::from(u32::MAX)) as u32
    };
    measured.max(current_millihz).min(MAX_FPS_MILLIHZ)
}

/// The stream a request is decided against.
#[derive(Clone, Copy, Debug)]
pub struct Stream<'a> {
    /// The stream's bitrate in the unit its client asks in
    /// ([`RateChanges::client_bitrate_kbps`]).
    pub bitrate_kbps: u32,
    /// The stream as it launched, which says what a bitrate its client asks for is
    /// ([`crate::stream_policy::runtime_encoder_kbps`]).
    pub launched: &'a Negotiated,
    /// The rate the stream runs at, or is switching to ([`Reconfiguration::current`]).
    pub fps_millihz: u32,
    /// The mode it switches to next: the latest one requested, else the current one
    /// ([`Reconfiguration::requested`]). A rate change keeps its size.
    pub requested: Mode,
    /// [`fps_ceiling_millihz`] at `requested`'s size.
    pub fps_ceiling_millihz: u32,
    /// Why the stream does not switch rates ([`crate::reconfigure::refusal`]), if it does not.
    pub fps_refusal: Option<Reason>,
}

/// What the control thread does with one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    /// The encoder's bitrate to set now. The answer's is the one the client asked for, as
    /// the host caps it.
    pub bitrate_kbps: Option<u32>,
    /// The mode to run at, the requested size at the asked rate, when the rate is to
    /// change; [`RateChanges::record`] queues the switch to it.
    pub switch_to: Option<Mode>,
    /// The answer, which [`RateChanges`] holds until a switch ends. Its rate is the
    /// stream's until then.
    pub result: RateChangeResult,
}

/// Decides `request` for `stream` under `config`, the device's effective configuration.
/// An invalid request changes nothing.
pub fn decide(request: &RateChangeRequest, stream: &Stream<'_>, config: &Config) -> Decision {
    let mut result = RateChangeResult {
        serial: request.serial,
        bitrate_kbps: stream.bitrate_kbps,
        fps_millihz: stream.fps_millihz,
        bitrate: Outcome::UNCHANGED,
        fps: Outcome::UNCHANGED,
        own_kbps: 0,
    };
    if !request.valid() {
        let invalid = Outcome::refused(Reason::Invalid);
        result.bitrate = if request.bitrate_kbps == 0 {
            Outcome::UNCHANGED
        } else {
            invalid
        };
        result.fps = if request.fps_millihz == 0 && request.bitrate_kbps != 0 {
            Outcome::UNCHANGED
        } else {
            invalid
        };
        return Decision {
            bitrate_kbps: None,
            switch_to: None,
            result,
        };
    }
    let mut bitrate_kbps = None;
    if request.bitrate_kbps != 0 {
        let applied = crate::stream_policy::runtime_bitrate_kbps_for(
            config,
            stream.launched.codec,
            request.bitrate_kbps,
        );
        result.bitrate = if applied < request.bitrate_kbps {
            Outcome::clamped(Reason::HostLimit)
        } else {
            Outcome::APPLIED
        };
        result.bitrate_kbps = applied;
        bitrate_kbps = Some(crate::stream_policy::runtime_encoder_kbps(
            stream.launched,
            applied,
            config,
        ));
    }
    let mut switch_to = None;
    if request.fps_millihz != 0 {
        if let Some(reason) = stream.fps_refusal {
            result.fps = Outcome::refused(reason);
        } else {
            let target = request.fps_millihz.min(stream.fps_ceiling_millihz);
            result.fps = if target < request.fps_millihz {
                Outcome::clamped(Reason::EncoderLimit)
            } else {
                Outcome::APPLIED
            };
            switch_to = Some(Mode {
                fps_millihz: target,
                ..stream.requested
            });
        }
    }
    Decision {
        bitrate_kbps,
        switch_to,
        result,
    }
}

/// The answer to `request` when the host cannot decide it: each value asked for is refused
/// with `reason`, and the stream keeps `bitrate_kbps` and `fps_millihz`.
pub fn refuse(
    request: &RateChangeRequest,
    bitrate_kbps: u32,
    fps_millihz: u32,
    reason: Reason,
) -> Decision {
    let refused = |asked: u32| {
        if asked == 0 {
            Outcome::UNCHANGED
        } else {
            Outcome::refused(reason)
        }
    };
    Decision {
        bitrate_kbps: None,
        switch_to: None,
        result: RateChangeResult {
            serial: request.serial,
            bitrate_kbps,
            fps_millihz,
            bitrate: refused(request.bitrate_kbps),
            fps: refused(request.fps_millihz),
            own_kbps: 0,
        },
    }
}

/// The reason for a [`crate::reconfigure::refusal`]: `enabled` is `stream_reconfigure`.
pub fn refusal_reason(enabled: bool) -> Reason {
    if enabled {
        Reason::Codec
    } else {
        Reason::Disabled
    }
}

/// A rate change whose answer waits for its switch.
#[derive(Clone, Copy, Debug)]
struct Pending {
    mode: Mode,
    result: RateChangeResult,
}

/// A new bitrate whose answer waits for the encoder to run at it.
#[derive(Clone, Copy, Debug)]
struct Unsettled {
    encoder_kbps: u32,
    result: RateChangeResult,
    since: Instant,
}

/// What an encoder made of a bitrate, once it has dealt with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    /// It runs at it.
    AsAsked,
    /// It runs at the lowest it has, which is more: this, in Kbps.
    Raised(u32),
    /// It runs at the highest its pictures can hold, which is less: this, in Kbps.
    Lowered(u32),
    /// It did not take it and stays at the one before: this, in Kbps.
    Refused(u32),
}
impl Settled {
    /// For an encoder that takes a bitrate with a picture and none above a highest one: it was
    /// asked for `asked`, may take `held` of it and runs at `applied`. `tried`: the driver was
    /// given it; a small rise waits before that. `raised`: this picture alone runs higher than
    /// the stream ([`crate::stream_policy::BitrateShare`]).
    pub fn with_picture(
        asked: u32,
        held: u32,
        applied: u32,
        tried: bool,
        raised: bool,
    ) -> Option<Self> {
        if applied == held || raised && applied > held {
            Some(if held < asked {
                Self::Lowered(held)
            } else {
                Self::AsAsked
            })
        } else {
            tried.then_some(Self::Refused(applied))
        }
    }
}

/// One session's rate changes: the switch a request queued, the one the session loop runs,
/// and the answers to send. The control thread records requests and 0x5532 requests; the
/// session loop reports what it took and how each switch ended.
#[derive(Debug, Default)]
pub struct RateChanges {
    /// Whether an answer may wait, read without the lock: the control loop
    /// takes the lock only when this says so. Set under the lock with every
    /// change, and cleared under it by `take` when the last answer is taken,
    /// so an answer cannot land behind the clear.
    queued: AtomicBool,
    /// The encoder may not run at a new bitrate: its answer waits for [`RateChanges::settled`].
    encoder_settles: AtomicBool,
    /// The encoder's part of the bitrate that [`RateChanges::settled`] was last told about; 0 for
    /// none in this mode.
    settled_kbps: AtomicU32,
    /// See [`RateChanges::lowest_kbps`].
    lowest_kbps: AtomicU32,
    inner: Mutex<Changes>,
}

#[derive(Debug, Default)]
struct Changes {
    queued: Option<Pending>,
    switching: Option<Pending>,
    unsettled: Option<Unsettled>,
    answers: VecDeque<RateChangeResult>,
    /// The last bitrate a request set: what the client asked for, as capped, and the
    /// encoder's bitrate for it.
    client: Option<(u32, u32)>,
}

impl RateChanges {
    /// The stream's bitrate in the unit its client asks in, while the encoder runs at
    /// `live_kbps`: the number the client asked for last while the encoder still runs at
    /// what that set, else the number that stands for the encoder's bitrate
    /// ([`crate::stream_policy::runtime_client_kbps`]): the launch's own, or a lower one
    /// when `max_bitrate` capped the launch or the host or another route has moved the
    /// encoder since. A stream launched without the bitrate its user set is asked for the
    /// encoder's own.
    pub fn client_bitrate_kbps(&self, live_kbps: u32, launched: &Negotiated) -> u32 {
        self.inner
            .lock()
            .unwrap()
            .client_bitrate_kbps(live_kbps, launched)
    }

    /// Records a decided request, queueing its switch in `reconfigure`. A rate the stream
    /// will run at replaces one still queued, which is answered as superseded; a bitrate
    /// alone, or a refused or invalid rate, leaves it queued.
    pub fn record(&self, decision: &Decision, reconfigure: &mut Reconfiguration, now: Instant) {
        let settles = self.encoder_settles.load(Ordering::Acquire);
        let mut inner = self.inner.lock().unwrap();
        inner.record(decision, reconfigure, now, settles);
        self.queued.store(true, Ordering::Release);
    }

    /// A 0x5532 request came. One for another rate replaces the queued one, and so does one
    /// for the current mode, which withdrew the switch; one for another size takes it along.
    pub fn on_reconfigure(&self, outcome: reconfigure::Outcome) {
        let mut inner = self.inner.lock().unwrap();
        inner.on_reconfigure(outcome);
        self.queued.store(true, Ordering::Release);
    }

    /// The session loop took `mode` to switch to. A queued rate it carries now switches; a
    /// queued rate it does not carry was replaced by a later 0x5532 request, and a switch
    /// still running by this one. True for a rate it carries: one somebody picked in the menu.
    pub fn taken(&self, mode: Mode) -> bool {
        let mut inner = self.inner.lock().unwrap();
        inner.taken(mode);
        self.queued.store(true, Ordering::Release);
        inner.switching.is_some()
    }

    /// The session loop's switch ended: the stream now runs at `now`, which is the mode it
    /// had before when `refused` says why it went back. A queued request for that mode was
    /// withdrawn with it (`Reconfiguration::refused`) and is answered as running.
    pub fn switched(&self, now: Mode, refused: Option<Reason>) {
        let mut inner = self.inner.lock().unwrap();
        inner.switched(now, refused);
        self.queued.store(true, Ordering::Release);
    }

    /// The session loop's encoder settles each new bitrate ([`Self::settled`]), or takes it
    /// without more ado.
    pub fn encoder_settles(&self, settles: bool) {
        self.encoder_settles.store(settles, Ordering::Release);
    }

    /// Whether [`Self::settled`] has something to say about the encoder's bitrate: an answer waits,
    /// or the encoder was never told to run at this one. Read for every picture.
    pub fn unsettled(&self, encoder_kbps: u32) -> bool {
        self.queued() || self.settled_kbps.load(Ordering::Acquire) != encoder_kbps
    }

    /// The lowest bitrate the encoder has in this mode, as the whole stream's in Kbps, once it was
    /// asked for less and stayed there; 0 while none is known. The host's own controllers stop
    /// there and pictures are paced for it, as that is what the encoder writes.
    pub fn lowest_kbps(&self) -> u32 {
        self.lowest_kbps.load(Ordering::Acquire)
    }

    /// The stream's mode or path changed: the encoder's lowest bitrate is another one, or is found
    /// out again.
    pub fn forget_lowest(&self) {
        self.lowest_kbps.store(0, Ordering::Release);
        self.settled_kbps.store(0, Ordering::Release);
    }

    /// The encoder has dealt with its part, `encoder_kbps`, of the stream's `bitrate_kbps`. The
    /// answer that waited for that goes out with what the stream runs at.
    pub fn settled(
        &self,
        bitrate_kbps: u32,
        encoder_kbps: u32,
        settled: Settled,
        launched: &Negotiated,
    ) {
        let whole = |real: u32| {
            let whole = u64::from(real) * u64::from(bitrate_kbps);
            (whole / u64::from(encoder_kbps.max(1))).min(u64::from(u32::MAX)) as u32
        };
        let settled = match settled {
            Settled::AsAsked => settled,
            Settled::Raised(real) => Settled::Raised(whole(real)),
            Settled::Lowered(real) => Settled::Lowered(whole(real)),
            Settled::Refused(real) => Settled::Refused(whole(real)),
        };
        match settled {
            Settled::Raised(real) => self.lowest_kbps.store(real, Ordering::Release),
            // It does run lower than that.
            Settled::AsAsked if bitrate_kbps < self.lowest_kbps() => {
                self.lowest_kbps.store(0, Ordering::Release);
            }
            _ => {}
        }
        self.settled_kbps.store(encoder_kbps, Ordering::Release);
        self.inner
            .lock()
            .unwrap()
            .settled(bitrate_kbps, settled, launched);
    }

    /// The next answer to send.
    pub fn take(&self) -> Option<RateChangeResult> {
        let mut inner = self.inner.lock().unwrap();
        let result = inner.take(Instant::now());
        if result.is_none() && inner.unsettled.is_none() {
            self.queued.store(false, Ordering::Release);
        }
        result
    }

    /// Whether the control loop should look for an answer.
    pub fn queued(&self) -> bool {
        self.queued.load(Ordering::Acquire)
    }
}

impl Changes {
    /// The stream's bitrate in the unit its client asks in; see
    /// [`RateChanges::client_bitrate_kbps`].
    fn client_bitrate_kbps(&self, live_kbps: u32, launched: &Negotiated) -> u32 {
        match self.client {
            Some((client, encoder))
                if encoder == live_kbps && launched.configured_bitrate_kbps != 0 =>
            {
                client
            }
            _ => crate::stream_policy::runtime_client_kbps(launched, live_kbps),
        }
    }

    /// Records a decided request; see [`RateChanges::record`].
    fn record(
        &mut self,
        decision: &Decision,
        reconfigure: &mut Reconfiguration,
        now: Instant,
        encoder_settles: bool,
    ) {
        let mut result = decision.result;
        if let Some(encoder) = decision.bitrate_kbps {
            self.client = Some((result.bitrate_kbps, encoder));
            // The encoder goes for the newest one.
            self.answers
                .extend(self.unsettled.take().map(|before| before.result));
        }
        let Some(mode) = decision.switch_to else {
            match decision.bitrate_kbps {
                Some(encoder_kbps) if encoder_settles => {
                    self.unsettled = Some(Unsettled {
                        encoder_kbps,
                        result,
                        since: now,
                    });
                }
                _ => self.answers.push_back(result),
            }
            return;
        };
        if let Some(previous) = self.queued.take() {
            self.superseded(previous);
        }
        match reconfigure.on_request(now, mode) {
            reconfigure::Outcome::Queued(_) => self.queued = Some(Pending { mode, result }),
            // The stream runs at it, and asking for it withdrew any queued switch.
            _ => {
                result.fps_millihz = mode.fps_millihz;
                self.answers.push_back(result);
            }
        }
    }

    /// A 0x5532 request came; see [`RateChanges::on_reconfigure`].
    fn on_reconfigure(&mut self, outcome: reconfigure::Outcome) {
        let Some(mut pending) = self.queued.take() else {
            return;
        };
        match outcome {
            reconfigure::Outcome::Invalid => {}
            reconfigure::Outcome::Queued(mode) if mode.fps_millihz == pending.mode.fps_millihz => {
                pending.mode = mode
            }
            reconfigure::Outcome::Unchanged | reconfigure::Outcome::Queued(_) => {
                return self.superseded(pending);
            }
        }
        self.queued = Some(pending);
    }

    /// The session loop took `mode` to switch to; see [`RateChanges::taken`].
    fn taken(&mut self, mode: Mode) {
        if let Some(previous) = self.switching.take() {
            self.superseded(previous);
        }
        if let Some(pending) = self.queued.take() {
            if pending.mode.fps_millihz == mode.fps_millihz {
                self.switching = Some(pending);
            } else {
                self.superseded(pending);
            }
        }
    }

    /// The session loop's switch ended; see [`RateChanges::switched`].
    fn switched(&mut self, now: Mode, refused: Option<Reason>) {
        if let Some(mut pending) = self.switching.take() {
            pending.result.fps_millihz = now.fps_millihz;
            if let Some(reason) = refused {
                pending.result.fps = Outcome::refused(reason);
            }
            self.answers.push_back(pending.result);
        }
        if refused.is_some()
            && let Some(mut pending) = self.queued.take_if(|pending| pending.mode == now)
        {
            pending.result.fps_millihz = now.fps_millihz;
            self.answers.push_back(pending.result);
        }
    }

    /// The encoder has dealt with a bitrate; see [`RateChanges::settled`].
    fn settled(&mut self, bitrate_kbps: u32, settled: Settled, launched: &Negotiated) {
        let (real, outcome) = match settled {
            Settled::AsAsked => (None, None),
            Settled::Raised(real) => (Some(real), None),
            Settled::Lowered(real) => (Some(real), Some(Outcome::clamped(Reason::EncoderLimit))),
            // Not `refused`: Nightjar's automatic bitrate would stop for the rest of the stream,
            // and the host's own has already stood back for it. Above the wish it is like a raise.
            Settled::Refused(real) if real >= bitrate_kbps => (Some(real), None),
            Settled::Refused(real) => (Some(real), Some(Outcome::clamped(Reason::EncoderFailed))),
        };
        let real = real.map(|real| crate::stream_policy::runtime_client_kbps(launched, real));
        // A later question is answered the same, though the host still asks for the other.
        if let Some(real) = real {
            self.client = Some((real, bitrate_kbps));
        }
        let waits = |unsettled: &mut Unsettled| unsettled.encoder_kbps == bitrate_kbps;
        if let Some(Unsettled { mut result, .. }) = self.unsettled.take_if(waits) {
            result.bitrate_kbps = real.unwrap_or(result.bitrate_kbps);
            result.bitrate = outcome.unwrap_or(result.bitrate);
            self.answers.push_back(result);
        }
    }

    /// The next answer to send.
    fn take(&mut self, now: Instant) -> Option<RateChangeResult> {
        let late = |unsettled: &mut Unsettled| now.duration_since(unsettled.since) >= ENCODER_WAIT;
        self.answers
            .extend(self.unsettled.take_if(late).map(|late| late.result));
        self.answers.pop_front()
    }

    fn superseded(&mut self, mut pending: Pending) {
        pending.result.fps = Outcome::refused(Reason::Superseded);
        self.answers.push_back(pending.result);
    }
}

#[cfg(test)]
mod tests;
