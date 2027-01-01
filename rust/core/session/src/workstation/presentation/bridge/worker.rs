//! Limited worker end. GPU images never leave this thread. At most one
//! captured image or one asynchronous encoder submission may be outstanding.

use super::{
    Binding, CAPTURE_MAX_AGE, ENCODE_WAIT, Port, ProviderError, Reply, Request, Result,
    SoundPacket, Topology, WAIT, decode, encode, fragments, require, send,
};
use crate::workstation::{
    presentation::feed::{Output, StreamFormat, WindowSource},
    supervisor::Refusal,
};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

enum Phase<I> {
    Empty,
    Captured(u64, I),
    Encoding(u64, Instant),
}

/// A single authenticated pipe and an already verified local window.
/// Dropping the worker releases the native image, encoder and capture.
pub struct Worker<P, S: WindowSource> {
    active: Option<Active<P, S>>,
    released: Option<Released<P>>,
}

// The out-of-band emergency fence can arrive before CloseInput. Keep
// only enough state to acknowledge that exact released stream once. No
// window, capture, input endpoint or image can be recovered from this state.
struct Released<P> {
    port: P,
    key: [u8; 16],
    sequence: u64,
    /// None: this window had no input, so there is nothing left to acknowledge.
    stream: Option<u64>,
    deadline: Instant,
}

impl<P: Port> Released<P> {
    fn pump(&mut self) -> Result<bool> {
        require(Instant::now() < self.deadline)?;
        let Some(message) = self.port.try_receive()? else {
            return Ok(false);
        };
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or(ProviderError::Unavailable)?;
        let reply = match decode(self.key, sequence, &message)? {
            Request::CloseInput { stream } if Some(stream) == self.stream => {
                Reply::InputClosed { stream }
            }
            Request::CheckInput { stream } if Some(stream) == self.stream => Reply::InputStatus {
                stream,
                active: false,
                // The host asked for the end itself, or has its reason already.
                stop: None,
            },
            _ => return Err(ProviderError::Unavailable),
        };
        send(
            &mut self.port,
            &encode(self.key, sequence, reply)?,
            self.deadline,
        )?;
        Ok(true)
    }
}

struct Active<P, S: WindowSource> {
    input: Option<super::input::Route>,
    application: Option<u64>,
    topology: Option<Topology>,
    format: StreamFormat,
    phase: Phase<S::Image>,
    source: S,
    port: P,
    key: [u8; 16],
    sequence: u64,
    // The host waits for the reply to this sequence and has received none of it.
    unanswered: bool,
    // The input stream that this request has closed, with a confirmed release.
    closed: Option<u64>,
    last: Option<Instant>,
    last_picture: Option<u64>,
    /// The host has seen what was there and hears of the next picture once.
    announce: bool,
    activity: Instant,
}

impl<P: Port, S: WindowSource> Worker<P, S>
where
    S::Encoded: AsRef<[u8]>,
{
    pub fn new(port: P, binding: Binding, mut source: S) -> Result<Self> {
        source.recheck()?;
        let format = source.stream_format()?;
        Ok(Self {
            released: None,
            active: Some(Active {
                input: None,
                application: binding.selection().application_id(),
                topology: None,
                format,
                phase: Phase::Empty,
                source,
                port,
                key: binding.key(),
                sequence: 0,
                unanswered: false,
                closed: None,
                last: None,
                last_picture: None,
                announce: false,
                activity: Instant::now(),
            }),
        })
    }

    /// A native event loop only needs to watch for display damage while
    /// the host is waiting for an arrival notice on this exact feed.
    pub fn awaiting_picture(&self) -> Option<&S> {
        self.active
            .as_ref()
            .filter(|feed| feed.announce)
            .map(|feed| &feed.source)
    }

    /// Local emergency fence, independent of the coordinator's media loop.
    pub fn release_input(&mut self) -> Result<()> {
        if let Some(active) = self.active.as_mut()
            && let Some(input) = active.input.take()
        {
            input.interrupt()?;
        }
        Ok(())
    }

    /// Immediately release held controls and discard capture on a local
    /// emergency stop. A racing close must still obtain proof of release.
    pub fn fence(&mut self) -> Result<()> {
        if let Some(mut active) = self.active.take()
            && let Some(input) = active.input.take()
        {
            let stream = input.interrupt()?;
            self.released = Some(Released {
                port: active.port,
                key: active.key,
                sequence: active.sequence,
                stream: Some(stream),
                deadline: Instant::now() + WAIT,
            });
        }
        Ok(())
    }

    /// Drop the matching capture before acknowledging a local withdrawal,
    /// even if the host never asks for another picture.
    pub fn withdraw_application(&mut self, id: u64) -> bool {
        if self
            .active
            .as_ref()
            .is_some_and(|feed| feed.application == Some(id))
        {
            self.active = None;
            return true;
        }
        false
    }

    /// Process one message, yielding to the lifecycle and heartbeat loop
    /// between requests. A refusal permanently closes this source.
    pub fn pump(&mut self) -> Result<bool> {
        if let Some(mut released) = self.released.take() {
            if released.pump()? {
                return Ok(true);
            }
            self.released = Some(released);
            return Ok(false);
        }
        let active = self.active.as_mut().ok_or(ProviderError::Unavailable)?;
        let result = active.pump();
        if let Err(error) = &result {
            self.released = self.active.take().and_then(|active| active.end(error));
            if self.released.is_some() {
                return Ok(true);
            }
        }
        result
    }
}

const ACTIVITY_TIMEOUT: Duration = Duration::from_secs(30);

impl<P: Port, S: WindowSource> Active<P, S>
where
    S::Encoded: AsRef<[u8]>,
{
    /// The window ended, usually because it was closed or resized. A waiting host
    /// can keep its other windows only if it knows that input was released here, so
    /// answer its request with exactly that. Stay silent whenever it isn't certain.
    /// Silence makes the host fence the whole session. Without any input to release
    /// the answer only names the failed step, if the source named one: the host still
    /// refuses the request.
    fn end(mut self, error: &ProviderError) -> Option<Released<P>> {
        if !self.unanswered {
            return None;
        }
        let mut stop = None;
        let stream = match self.input.take() {
            Some(route) => {
                stop = route.stopped_by(&self.source);
                Some(route.interrupt().ok()?)
            }
            // This request closed it just before the window ended.
            None => self.closed,
        };
        let deadline = Instant::now() + WAIT;
        let reply = match stream {
            Some(stream) => Reply::InputReleased {
                stream,
                refusal: Refusal::from_error(error),
                stop,
            },
            None => Reply::Ended {
                refusal: Refusal::from_error(error)?,
            },
        };
        let reply = encode(self.key, self.sequence, reply).ok()?;
        send(&mut self.port, &reply, deadline).ok()?;
        // Keep the pipe until the host has read the reply and closed its end.
        Some(Released {
            port: self.port,
            key: self.key,
            sequence: self.sequence,
            stream,
            deadline,
        })
    }

    /// The reply acknowledges the release. Until then `end` may have to.
    fn close_input(&mut self, stream: u64) -> Result<()> {
        self.input
            .take()
            .ok_or(ProviderError::Unavailable)?
            .close(stream)?;
        self.source.input_closed();
        self.closed = Some(stream);
        Ok(())
    }

    fn workspace_displays(&mut self) -> Result<&Topology> {
        require(self.application.is_some() && self.format.window().is_some())?;
        let observed = self.source.workspace_displays()?;
        if let Some(first) = &self.topology {
            require(first == &observed)?;
        }
        Ok(self.topology.get_or_insert(observed))
    }

    fn verify_workspace(&mut self) -> Result<()> {
        if self.topology.is_some() {
            self.workspace_displays()?;
        }
        Ok(())
    }

    fn pump(&mut self) -> Result<bool> {
        // Abandoned hosts must not leave a native capture running indefinitely,
        // while surviving cold hardware encoder init across sibling windows.
        require(self.activity.elapsed() < ACTIVITY_TIMEOUT)?;
        if let Phase::Encoding(_, started) = self.phase {
            require(started.elapsed() < ENCODE_WAIT)?;
        }
        if let Some(route) = &mut self.input {
            route.check_held(Instant::now())?;
        }
        let Some(message) = self.port.try_receive()? else {
            return self.announce();
        };
        self.activity = Instant::now();
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or(ProviderError::Unavailable)?;
        let request = decode(self.key, self.sequence, &message)?;
        self.unanswered = true;
        self.closed = None;
        require(matches!(request, Request::Describe {}) == (self.sequence == 1))?;
        // A Check request is itself the read-only full check: verify any pinned
        // workspace topology and the source once before replying, instead of
        // bracketing that no-op with a second duplicate pre/post pair.
        let check_only = matches!(request, Request::Check {});
        let poll_request = matches!(request, Request::Poll { .. });
        // SendInput acknowledges both the exact target and the post-delivery
        // workspace/source check, including when a refusal closed the route.
        let checks_workspace_after = matches!(
            request,
            Request::Encode { .. } | Request::Poll { .. } | Request::SendInput { .. }
        );
        if !check_only {
            if poll_request {
                self.verify_workspace()?;
            }
            self.source.recheck()?;
        }
        let (reply, picture) = match request {
            Request::GameAudio {
                image,
                packet_ms,
                high_quality,
            } => {
                require(self.application.is_some() && self.last_picture == Some(image))?;
                let format = super::audio::Format::new(packet_ms, high_quality)?;
                let sound = self.source.game_audio(format)?;
                let news = self.source.game_sound_news();
                self.source.recheck()?;
                require(sound.len() <= super::sound::KEPT)?;
                let mut bytes = Zeroizing::new(Vec::new());
                let mut packets = Vec::with_capacity(sound.len());
                for packet in &sound {
                    require(packet.format == format)?;
                    packets.push(SoundPacket(
                        packet.bytes.len() as u16,
                        packet.captured.elapsed().as_nanos() as u64,
                        packet.skipped.as_nanos() as u64,
                    ));
                    bytes.extend_from_slice(&packet.bytes);
                }
                let deadline = self.activity + WAIT;
                let reply = Reply::GameAudio {
                    image,
                    packets,
                    news,
                };
                self.unanswered = false;
                send(
                    &mut self.port,
                    &encode(self.key, self.sequence, reply)?,
                    deadline,
                )?;
                if !bytes.is_empty() {
                    fragments::send(self.key, self.sequence, &bytes, |part| {
                        send(&mut self.port, part, deadline)
                    })?;
                }
                return Ok(true);
            }
            Request::Describe {} => {
                let format = self.format;
                (
                    Reply::Format {
                        rate_millihz: format.rate_millihz(),
                        bitrate_kbps: format.bitrate_kbps(),
                        full_chroma: format.full_chroma(),
                        capture_lead_ns: self
                            .source
                            .capture_lead()
                            .as_nanos()
                            .try_into()
                            .map_err(|_| ProviderError::Unavailable)?,
                        announces: self.source.arrived()?.is_some(),
                        window: format.window(),
                    },
                    None,
                )
            }
            Request::OpenInput {
                image,
                whole_desktop,
            } => {
                require(self.last_picture == Some(image) && self.input.is_none())?;
                self.input =
                    super::input::Route::open(self.sequence, &mut self.source, whole_desktop)?;
                (
                    Reply::InputOpened {
                        stream: self.sequence,
                        supported: self.input.is_some(),
                        stop: self
                            .input
                            .is_none()
                            .then(|| self.source.input_refused_by())
                            .flatten(),
                    },
                    None,
                )
            }
            Request::SendInput {
                stream,
                image,
                event,
            } => {
                require(self.last_picture == Some(image))?;
                let route = self.input.as_mut().ok_or(ProviderError::Unavailable)?;
                let delivered = route.deliver(stream, &mut self.source, event)?;
                let stop = if delivered {
                    route.missed()
                } else {
                    route.stopped_by(&self.source)
                };
                if !delivered {
                    // A refusal also acknowledges release of prior held
                    // controls. Do not send it if cleanup is uncertain.
                    self.close_input(stream)?;
                }
                let result = Reply::InputResult {
                    stream,
                    delivered,
                    stop,
                };
                (result, None)
            }
            Request::CheckInput { stream } => {
                let route = self.input.as_mut().ok_or(ProviderError::Unavailable)?;
                let active = route.status(stream)?;
                let stop = (!active).then(|| route.stopped_by(&self.source)).flatten();
                if !active {
                    // This reply acknowledges the release. A new endpoint
                    // is possible only with a fresh OpenInput sequence.
                    self.close_input(stream)?;
                }
                let status = Reply::InputStatus {
                    stream,
                    active,
                    stop,
                };
                (status, None)
            }
            Request::CloseInput { stream } => {
                self.close_input(stream)?;
                (Reply::InputClosed { stream }, None)
            }
            Request::ObserveTarget { image, target } => {
                require(self.last_picture == Some(image))?;
                let observation = self.source.observe_target(target)?;
                (Reply::TargetObserved { image, observation }, None)
            }
            Request::WorkspaceDisplays {} => (
                Reply::WorkspaceDisplays {
                    topology: hex::encode(self.workspace_displays()?.encode()),
                },
                None,
            ),
            Request::Check {} => {
                self.verify_workspace()?;
                self.source.recheck()?;
                (Reply::Checked {}, None)
            }
            Request::RefreshCapture {} => {
                require(!matches!(self.phase, Phase::Encoding(..)))?;
                self.phase = Phase::Empty;
                // Preserve the timestamp floor and the original source pins.
                // Refreshing must never re-authorize a discarded image.
                self.source.refresh_capture()?;
                self.announce = true;
                (Reply::Refreshed {}, None)
            }
            Request::Acquire {} => {
                require(!matches!(self.phase, Phase::Encoding(..)))?;
                self.phase = Phase::Empty;
                self.announce = true;
                match self.source.acquire()? {
                    Some((stamp, image)) => {
                        let age = Instant::now()
                            .checked_duration_since(stamp)
                            .ok_or(ProviderError::Unavailable)?;
                        if self.last.is_some_and(|last| stamp <= last) || age >= CAPTURE_MAX_AGE {
                            (Reply::Idle {}, None)
                        } else {
                            self.last = Some(stamp);
                            self.phase = Phase::Captured(self.sequence, image);
                            (
                                Reply::Captured {
                                    age_ns: age.as_nanos() as u64,
                                    windows_updates: self.source.windows_updates(),
                                },
                                None,
                            )
                        }
                    }
                    None => (Reply::Idle {}, None),
                }
            }
            Request::Encode {
                image,
                keyframe,
                bitrate_kbps,
            } => {
                let Phase::Captured(id, pixels) = std::mem::replace(&mut self.phase, Phase::Empty)
                else {
                    return Err(ProviderError::Unavailable);
                };
                require(id == image && (1..=self.format.bitrate_kbps()).contains(&bitrate_kbps))?;
                require(self.last.is_some_and(|stamp| stamp.elapsed() < WAIT))?;
                let started = Instant::now();
                let output = self.source.encode(pixels, keyframe, bitrate_kbps)?;
                self.output(id, started, output)?
            }
            Request::Poll { image } => {
                let Phase::Encoding(id, started) = self.phase else {
                    return Err(ProviderError::Unavailable);
                };
                require(id == image)?;
                let output = self.source.poll()?;
                self.output(id, started, output)?
            }
        };
        if !check_only {
            if checks_workspace_after {
                self.verify_workspace()?;
            }
            self.source.recheck()?;
        }
        let deadline = Instant::now() + WAIT;
        self.unanswered = false;
        send(
            &mut self.port,
            &encode(self.key, self.sequence, reply)?,
            deadline,
        )?;
        if let Some(data) = picture {
            fragments::send(self.key, self.sequence, data.as_ref(), |part| {
                send(&mut self.port, part, deadline)
            })?;
        }
        Ok(true)
    }

    /// Between two requests: tell the host once that a picture came since it looked last. It
    /// asks for it when the window's turn and its load allow that.
    fn announce(&mut self) -> Result<bool> {
        if !self.announce || self.source.arrived()? != Some(true) {
            return Ok(false);
        }
        let word = encode(self.key, self.sequence, Reply::Arrived {})?;
        // A full pipe means that the host is behind. The word can wait.
        if self.port.try_send(&word)? {
            self.announce = false;
        }
        Ok(false)
    }

    fn output(
        &mut self,
        image: u64,
        started: Instant,
        output: Output<S::Encoded>,
    ) -> Result<(Reply, Option<S::Encoded>)> {
        require(started.elapsed() < ENCODE_WAIT)?;
        match output {
            Output::Pending => {
                self.phase = Phase::Encoding(image, started);
                Ok((Reply::Pending { image }, None))
            }
            Output::Whole { data, independent } => {
                let len = data.as_ref().len();
                require((1..=fragments::MAX_FRAME).contains(&len))?;
                self.phase = Phase::Empty;
                // A failed send permanently retires the pipe before it can
                // answer any query about this picture.
                self.last_picture = Some(image);
                Ok((
                    Reply::Picture {
                        image,
                        length: len as u32,
                        independent,
                    },
                    Some(data),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Pipe {
        request: Option<Vec<u8>>,
        reply: Option<Vec<u8>>,
    }
    impl Port for Pipe {
        fn try_send(&mut self, data: &[u8]) -> Result<bool> {
            self.reply = Some(data.to_vec());
            Ok(true)
        }
        fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
            Ok(self.request.take())
        }
    }

    #[test]
    fn input_acknowledgement_requires_post_delivery_topology_and_source() {
        use super::super::{
            ApprovalScope, Selection,
            tests::{counting_stream, counting_topology},
        };
        use crate::workstation::presentation::feed::{
            InputTarget, TargetPin,
            input::{Endpoint, Event},
        };
        use crate::workstation::supervisor::InputStop;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        struct Sink(Arc<AtomicBool>, &'static str);
        impl Endpoint for Sink {
            fn recheck_input(&mut self) -> Result<bool> {
                Ok(true)
            }
            fn deliver(&mut self, _: Event) -> Result<bool> {
                self.0.store(true, Ordering::SeqCst);
                Ok(self.1 != "refused")
            }
            fn stopped_by(&self) -> Option<InputStop> {
                Some(InputStop::PointerCovered)
            }
        }
        struct Source {
            delivered: Arc<AtomicBool>,
            fault: &'static str,
        }
        impl WindowSource for Source {
            type Image = ();
            type Encoded = Vec<u8>;
            fn stream_format(&self) -> Result<StreamFormat> {
                Ok(counting_stream(true))
            }
            fn recheck(&mut self) -> Result<()> {
                require(self.fault != "source" || !self.delivered.load(Ordering::SeqCst))
            }
            fn workspace_displays(&mut self) -> Result<Topology> {
                Ok(counting_topology(i32::from(
                    self.fault == "topology" && self.delivered.load(Ordering::SeqCst),
                )))
            }
            fn open_input(&mut self) -> Result<Option<Box<dyn Endpoint>>> {
                if self.fault == "no keyboard" {
                    return Ok(None);
                }
                Ok(Some(Box::new(Sink(self.delivered.clone(), self.fault))))
            }
            fn input_refused_by(&self) -> Option<InputStop> {
                (self.fault == "no keyboard").then_some(InputStop::NotInFront)
            }
            fn observe_and_pin_target(&mut self, _: InputTarget) -> Result<Option<TargetPin>> {
                Ok((self.fault != "beside").then(|| Box::new(|_| true) as TargetPin))
            }
            fn target_lost_by(&self) -> Option<InputStop> {
                (self.fault == "beside").then_some(InputStop::PointerOutside)
            }
            fn shows_desktop(&self) -> bool {
                self.fault == "beside"
            }
            fn acquire(&mut self) -> Result<Option<(Instant, ())>> {
                unreachable!()
            }
            fn encode(&mut self, _: (), _: bool, _: u32) -> Result<Output<Vec<u8>>> {
                unreachable!()
            }
            fn poll(&mut self) -> Result<Output<Vec<u8>>> {
                unreachable!()
            }
        }
        for fault in [
            "none",
            "refused",
            "beside",
            "topology",
            "source",
            "no keyboard",
        ] {
            let delivered = Arc::new(AtomicBool::new(false));
            let binding = Binding::new(
                5,
                Selection::new(5, ApprovalScope([9; 16]))
                    .unwrap()
                    .for_application(42.try_into().unwrap()),
                [64; 16],
            )
            .unwrap();
            let key = binding.key();
            let mut worker = Worker::new(
                Pipe::default(),
                binding,
                Source {
                    delivered: delivered.clone(),
                    fault,
                },
            )
            .unwrap();
            let active = worker.active.as_mut().unwrap();
            active.sequence = 4;
            active.last_picture = Some(3);
            active.workspace_displays().unwrap();
            if fault == "no keyboard" {
                let open = Request::OpenInput {
                    image: 3,
                    whole_desktop: false,
                };
                active.port.request = Some(encode(key, 5, open).unwrap());
                assert!(worker.pump().unwrap());
                // The host's log gets the reason why there is none.
                let reply = worker.active.unwrap().port.reply.unwrap();
                assert!(matches!(
                    decode::<Reply>(key, 5, &reply),
                    Ok(Reply::InputOpened {
                        supported: false,
                        stop: Some(InputStop::NotInFront),
                        ..
                    })
                ));
                continue;
            }
            active.input = super::super::input::Route::open(4, &mut active.source, false).unwrap();
            active.port.request = Some(
                encode(
                    key,
                    5,
                    Request::SendInput {
                        stream: 4,
                        image: 3,
                        event: Event::Button {
                            x: 2,
                            y: 3,
                            button: 1,
                            down: true,
                        }
                        .encode()
                        .unwrap(),
                    },
                )
                .unwrap(),
            );
            assert!(worker.pump().unwrap());
            assert_eq!(delivered.load(Ordering::SeqCst), fault != "beside");
            // The host's log gets the reason with it.
            let answer = match fault {
                "none" => Some((true, None)),
                "refused" => Some((false, Some(InputStop::PointerCovered))),
                "beside" => Some((true, Some(InputStop::PointerOutside))),
                _ => None,
            };
            if let Some(answer) = answer {
                let reply = worker.active.unwrap().port.reply.unwrap();
                assert!(matches!(
                    decode::<Reply>(key, 5, &reply),
                    Ok(Reply::InputResult {
                        stream: 4,
                        delivered,
                        stop,
                    }) if (delivered, stop) == answer
                ));
            } else {
                // No delivery result, only the release of this stream.
                assert!(worker.active.is_none());
                let reply = worker.released.unwrap().port.reply.unwrap();
                assert!(matches!(
                    decode::<Reply>(key, 5, &reply),
                    Ok(Reply::InputReleased {
                        stream: 4,
                        refusal: None,
                        stop: None,
                    })
                ));
            }
        }
    }

    /// Without input there is nothing to release, so the host may learn which step
    /// ended the picture. It stays an error, and nothing is served afterwards.
    #[test]
    fn a_lost_picture_names_its_step_once_and_serves_nothing_more() {
        use super::super::{ApprovalScope, Selection, tests::counting_stream};
        use crate::workstation::supervisor::{RefusalReason, RefusalStep};
        let named = Refusal {
            status: Some(4),
            ..RefusalReason::Application.at(RefusalStep::FeedSurface)
        };
        struct Source(ProviderError);
        impl WindowSource for Source {
            type Image = ();
            type Encoded = Vec<u8>;
            fn stream_format(&self) -> Result<StreamFormat> {
                Ok(counting_stream(true))
            }
            fn recheck(&mut self) -> Result<()> {
                Ok(())
            }
            fn acquire(&mut self) -> Result<Option<(Instant, ())>> {
                Err(self.0.clone())
            }
            fn encode(&mut self, _: (), _: bool, _: u32) -> Result<Output<Vec<u8>>> {
                unreachable!()
            }
            fn poll(&mut self) -> Result<Output<Vec<u8>>> {
                unreachable!()
            }
        }
        let ended = |error| {
            let selection = Selection::new(5, ApprovalScope([9; 16]))
                .unwrap()
                .for_application(42.try_into().unwrap());
            let binding = Binding::new(5, selection, [64; 16]).unwrap();
            let key = binding.key();
            let mut worker = Worker::new(Pipe::default(), binding, Source(error)).unwrap();
            let active = worker.active.as_mut().unwrap();
            active.sequence = 1;
            active.port.request = Some(encode(key, 2, Request::Acquire {}).unwrap());
            let answered = worker.pump().is_ok();
            assert!(worker.active.is_none());
            (worker, key, answered)
        };
        let (mut worker, key, answered) = ended(named.into_error());
        assert!(answered);
        let released = worker.released.as_mut().unwrap();
        let reply = released.port.reply.take().unwrap();
        assert!(matches!(
            decode::<Reply>(key, 2, &reply),
            Ok(Reply::Ended { refusal }) if refusal == named
        ));
        released.port.request = Some(encode(key, 3, Request::Acquire {}).unwrap());
        assert!(worker.pump().is_err());
        // Free text never crosses the pipe, and an unnamed failure stays silent.
        for error in [
            ProviderError::failed("C:\\private\\game.exe"),
            ProviderError::Unavailable,
        ] {
            let (worker, _, answered) = ended(error);
            assert!(!answered && worker.released.is_none());
        }
    }

    #[test]
    fn fenced_pipe_only_acknowledges_the_released_route_and_next_sequence() {
        let reply = |request, seq, key| {
            let mut fence = Released {
                port: Pipe {
                    request: Some(encode(key, seq, request).unwrap()),
                    reply: None,
                },
                key: [1; 16],
                sequence: 7,
                stream: Some(2),
                deadline: Instant::now() + WAIT,
            };
            fence.pump().ok()?;
            decode::<Reply>([1; 16], 8, &fence.port.reply?).ok()
        };
        assert!(matches!(
            reply(Request::CloseInput { stream: 2 }, 8, [1; 16]),
            Some(Reply::InputClosed { stream: 2 })
        ));
        assert!(matches!(
            reply(Request::CheckInput { stream: 2 }, 8, [1; 16]),
            Some(Reply::InputStatus {
                stream: 2,
                active: false,
                stop: None
            })
        ));
        assert!(reply(Request::CloseInput { stream: 3 }, 8, [1; 16]).is_none());
        assert!(reply(Request::CloseInput { stream: 2 }, 7, [1; 16]).is_none());
        assert!(reply(Request::CloseInput { stream: 2 }, 8, [2; 16]).is_none());
        assert!(reply(Request::Acquire {}, 8, [1; 16]).is_none());
        assert!(
            reply(
                Request::SendInput {
                    stream: 2,
                    image: 1,
                    event: [0; 16]
                },
                8,
                [1; 16]
            )
            .is_none()
        );
    }
}
