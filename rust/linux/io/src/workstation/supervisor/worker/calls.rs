//! Service dispatch in the worker. Requests from different channels have
//! independent sequence numbers and share a single, preemptive revocation.
use super::*;
use butterpollo_media_policy::workstation::playback::{PLAYBACK_VERIFY_INTERVAL, PlaybackGate};
use zeroize::Zeroize;

struct Line {
    socket: WorkstationMedia,
    buffer: Zeroizing<Vec<u8>>,
    sequence: u64,
}
impl Line {
    fn connect(control: &WorkstationMedia, kind: &str) -> Result<Self> {
        Ok(Self {
            socket: channel(control, kind)?,
            buffer: Zeroizing::default(),
            sequence: 0,
        })
    }
    fn check(&mut self, expected: u64, generation: u64, sequence: u64) -> Result<()> {
        ensure!(
            expected != 0
                && generation == expected
                && self.sequence.checked_add(1) == Some(sequence)
        );
        self.sequence = sequence;
        Ok(())
    }
}

pub(super) struct Services {
    service: Line,
    playback: Line,
    sources: PlaybackGate<Arc<[PlaybackSource]>>,
    mic: Line,
    fence: Arc<WorkstationMedia>,
    epoch: u64,
    sample: u64,
    frames: u64,
}

fn interrupted(fence: &WorkstationMedia) -> bool {
    let mut watch = [PollFd::new(fence, PollFlags::IN)];
    !matches!(
        poll(&mut watch, Some(&rustix::time::Timespec::default())),
        Ok(0)
    )
}

/// Only private requests carry a grant epoch. Replies and bulk data keep
/// the shared wire layout and are always drained, including on refusal.
fn scoped(packet: &[u8]) -> Result<(u64, &[u8])> {
    let (scope, body) = packet
        .split_first_chunk::<8>()
        .context("missing Work grant")?;
    Ok((u64::from_le_bytes(*scope), body))
}

impl Services {
    pub fn clipboard_fence(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        // The X selection writer must observe the fence even while the
        // main worker is inside a synchronous service call.
        let socket = self.fence.clone();
        Arc::new(move || interrupted(&socket))
    }

    pub fn watch(&self) -> rpc::FenceScope {
        let socket = self.fence.clone();
        rpc::FenceScope::enter(move || interrupted(&socket))
    }

    pub fn stale_control(&self, epoch: u64) -> Option<rpc::FenceScope> {
        (epoch != self.epoch).then(|| rpc::FenceScope::enter(|| true))
    }
    pub fn new(control: &WorkstationMedia, fence: WorkstationMedia) -> Result<Self> {
        Ok(Self {
            service: Line::connect(control, "service")?,
            playback: Line::connect(control, "playback")?,
            sources: PlaybackGate::new(Instant::now()),
            mic: Line::connect(control, "microphone")?,
            fence: Arc::new(fence),
            epoch: 0,
            sample: 0,
            frames: 0,
        })
    }

    pub fn wait<F: WindowFactory>(
        &self,
        control: &WorkstationMedia,
        video: &Video<F>,
        delay: Duration,
    ) -> Result<u64> {
        let mut fds = smallvec::SmallVec::<[PollFd; 64]>::new();
        for socket in [
            control,
            &self.service.socket,
            &self.playback.socket,
            &self.mic.socket,
            &*self.fence,
        ] {
            fds.push(PollFd::new(socket, PollFlags::IN));
        }
        let control_count = fds.len();
        let mut feed_bits = smallvec::SmallVec::<[u8; 64]>::new();
        video.watch(|i, fd| {
            feed_bits.push((control_count + i) as u8);
            fds.push(fd);
        });
        match poll(&mut fds, Some(&delay.try_into()?)) {
            Err(rustix::io::Errno::INTR) => return Ok(0),
            result => result?,
        };
        let bits = (0..control_count as u8).chain(feed_bits);
        Ok(fds.iter().zip(bits).fold(0, |mask, (fd, bit)| {
            mask | (u64::from(!fd.revents().is_empty()) << bit)
        }))
    }

    pub fn pump<F: WindowFactory>(
        &mut self,
        ready: u64,
        heartbeat: bool,
        generation: u64,
        w: &Routes,
        video: &mut Video<F>,
    ) -> Result<()> {
        if ready == 0 && !heartbeat {
            return Ok(());
        }
        w.check()?;
        // A microphone read has a short life. Service it before any encode or
        // new program launch competing for the same worker's thread.
        if ready & 8 != 0 {
            self.microphone(generation, w)?;
        }
        // Supervisor commands can replace an approval or launch a process.
        if ready & 1 != 0 {
            self.sources.invalidate();
        }
        // Verify on first demand and on the heartbeat, off the 5 ms pull.
        // Neither the approver nor the application list is consulted on
        // ordinary audio packets.
        let now = Instant::now();
        if (ready & 4 != 0 && !self.sources.is_valid(now))
            || (heartbeat
                && self.sources.valid_epoch() != 0
                && self.sources.verify_due(now, PLAYBACK_VERIFY_INTERVAL))
        {
            let epoch = self.sources.begin_verify();
            let sources = video.factory.playback_sources(&w.identity)?;
            ensure!(self.sources.publish(epoch, sources.into(), now));
        }
        if ready & 4 != 0 {
            self.pull(generation, w)?;
        }
        if ready & 2 != 0 {
            self.call(generation, w, video)?;
        }
        if interrupted(&self.fence) {
            self.revoke(w, video)?;
        }
        video.pump(ready >> 5, heartbeat);
        w.check()
    }

    pub fn revoke<F: WindowFactory>(&mut self, w: &Routes, video: &mut Video<F>) -> Result<()> {
        self.sources.invalidate();
        video.fence()?;
        w.audio.borrow_mut().stop(0)?;
        w.clipboard.borrow_mut().revoke()?;
        while self.fence.read_packet(&mut self.service.buffer, 8)? {
            let epoch = u64::from_le_bytes(self.service.buffer.as_slice().try_into()?);
            ensure!(
                self.epoch.checked_add(1) == Some(epoch),
                "invalid grant sequence"
            );
            self.epoch = epoch;
        }
        Ok(())
    }

    fn microphone(&mut self, generation: u64, w: &Routes) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(2);
        // Scoped packets add the grant epoch and microphone enqueue time.
        self.mic.socket.receive_up_to(
            &mut self.mic.buffer,
            8 + wire::MAX_MIC_REQUEST + 8,
            until,
        )?;
        let mut samples = Zeroizing::new([0i16; wire::MIC_SAMPLES]);
        let (body, enqueued) = self.mic.buffer.split_at(
            self.mic
                .buffer
                .len()
                .checked_sub(8)
                .context("short Work mic packet")?,
        );
        let (epoch, body) = scoped(body)?;
        let request = wire::decode_mic_request(body, &mut samples)?;
        let age = service::clock_us()
            .checked_sub(u64::from_le_bytes(enqueued.try_into()?))
            .context("invalid Work mic time")?
            + u64::from(request.age_us);
        self.mic.buffer.zeroize();
        self.mic
            .check(generation, request.generation, request.sequence)?;
        let received =
            if epoch != self.epoch || rpc::fenced() || (!request.is_clear && age > 50_000) {
                false
            } else {
                let started = Instant::now()
                    .checked_sub(Duration::from_micros(age))
                    .context("invalid mic origin")?;
                w.audio.borrow_mut().microphone(
                    if request.is_clear { &[] } else { &*samples },
                    started,
                    &|| !interrupted(&self.fence) && w.identity.recheck().is_ok(),
                    &self.fence,
                )?
            };
        self.mic.socket.send(
            &wire::encode_mic_reply(generation, request.sequence, received)?,
            until,
        )
    }

    fn mix(
        &self,
        w: &Routes,
        route: u64,
        began: Instant,
        mixed: &mut [Option<wire::Stereo>],
    ) -> Result<bool> {
        let Some(sources) = self.sources.snapshot(began) else {
            return Ok(false);
        };
        w.audio.borrow_mut().playback(route, &sources, mixed)?;
        if mixed.iter().any(Option::is_some) {
            for source in sources.iter() {
                if !source.current()? {
                    return Ok(false);
                }
            }
        }
        Ok(self.sources.is_valid(Instant::now()))
    }

    fn pull(&mut self, generation: u64, w: &Routes) -> Result<()> {
        use wire::{PlaybackReq, PlaybackRespKind};
        let until = Instant::now() + Duration::from_secs(2);
        self.playback.socket.receive_up_to(
            &mut self.playback.buffer,
            8 + wire::PLAYBACK_REQ_LEN,
            until,
        )?;
        let (epoch, body) = scoped(&self.playback.buffer)?;
        let (g, seq, op) = wire::decode_playback_request(body)?;
        self.playback.check(generation, g, seq)?;
        match op {
            _ if epoch != self.epoch || rpc::fenced() => {
                wire::write_playback_resp_header(
                    &mut self.playback.buffer,
                    generation,
                    seq,
                    PlaybackRespKind::Denied,
                )?;
            }
            PlaybackReq::Stop { route } => {
                self.sources.invalidate();
                w.audio.borrow_mut().stop(route)?;
                wire::write_playback_resp_header(
                    &mut self.playback.buffer,
                    generation,
                    seq,
                    PlaybackRespKind::Done,
                )?;
            }
            PlaybackReq::Pull { route, limit } => {
                use butterpollo_session::workstation::provider::audio::MAX_PLAYBACK_BLOCKS;
                let began = Instant::now();
                let mut blocks = [const { None }; MAX_PLAYBACK_BLOCKS];
                let mixed = &mut blocks[..usize::from(limit)];
                if !self.mix(w, route, began, mixed)? {
                    // A verification may expire while the worker is off CPU.
                    // Discard the whole batch and recheck on the next pull.
                    self.sources.invalidate();
                    w.audio.borrow_mut().stop(route)?;
                    mixed.fill_with(|| None);
                }
                wire::encode_packets(mixed, began, generation, seq, &mut self.playback.buffer)?;
            }
        }
        w.check()?;
        if interrupted(&self.fence) {
            self.playback.buffer.zeroize();
            wire::write_playback_resp_header(
                &mut self.playback.buffer,
                generation,
                seq,
                PlaybackRespKind::Denied,
            )?;
        }
        self.playback.socket.send(&self.playback.buffer, until)?;
        self.playback.buffer.zeroize();
        Ok(())
    }

    fn call<F: WindowFactory>(
        &mut self,
        generation: u64,
        w: &Routes,
        video: &mut Video<F>,
    ) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(12);
        self.service
            .socket
            .receive_into(&mut self.service.buffer, until)?;
        let (epoch, packet) = scoped(&self.service.buffer)?;
        let Envelope {
            generation: g,
            sequence,
            mut body,
        } = serde_json::from_slice::<Envelope<Operation>>(packet)?;
        self.service.buffer.zeroize();
        self.service.check(generation, g, sequence)?;
        if matches!(
            body,
            Operation::Restart { .. }
                | Operation::Close { .. }
                | Operation::First
                | Operation::Desktop { .. }
                | Operation::Terminal { .. }
                | Operation::Resize { .. }
                | Operation::Release { media: true, .. }
        ) {
            self.sources.invalidate();
        }
        let pipe = &self.service.socket;
        if let Operation::Write(_, data) = &mut body {
            data.receive_parts(|bytes| pipe.receive_into(bytes, until))?;
        }
        let send = |body: Answer| -> Result<()> {
            pipe.write(
                &Envelope {
                    generation,
                    sequence,
                    body: &body,
                },
                until,
            )?;
            if let Answer::Data(data) = body {
                data.send_parts(|part| pipe.send(part, until))?;
            }
            Ok(())
        };
        if epoch != self.epoch || rpc::fenced() {
            return send(Answer::Denied);
        }
        let failed = Cell::new(false);
        let allowed = || {
            if failed.get() || interrupted(&self.fence) {
                return false;
            }
            let check = || -> Result<bool> {
                send(Answer::Authorize)?;
                let response: Envelope<bool> = pipe.receive(until)?;
                ensure!(response.generation == generation && response.sequence == sequence);
                Ok(response.body && !interrupted(&self.fence) && w.identity.recheck().is_ok())
            };
            check().unwrap_or_else(|_| {
                failed.set(true);
                false
            })
        };
        w.check()?;
        let response = dispatch(
            generation,
            w,
            video,
            body,
            &allowed,
            &mut self.sample,
            &mut self.frames,
        )?;
        ensure!(!failed.get(), "Work authorization interrupted");
        w.check()?;
        send(if rpc::fenced() {
            Answer::Denied
        } else {
            response
        })
    }
}

fn next(counter: &mut u64) -> Result<u64> {
    *counter = counter.checked_add(1).context("Work sequence expired")?;
    Ok(*counter)
}

fn dispatch<F: WindowFactory>(
    generation: u64,
    w: &Routes,
    video: &mut Video<F>,
    op: Operation,
    allowed: &dyn Fn() -> bool,
    sample: &mut u64,
    frames: &mut u64,
) -> Result<Answer> {
    if !op.serves(false) {
        return Ok(Answer::Denied);
    }
    let identity = &w.identity;
    Ok(match op {
        Operation::Observe => {
            w.observe()?;
            Answer::Sample {
                leases: w.leases,
                n: next(sample)?,
                first_sound: None,
            }
        }
        Operation::Inventory => {
            let listed = video.factory.inventory(identity);
            let displays = w.display.borrow().topology().encode();
            rpc::inventory_answer(displays, listed, || {
                w.observe()?;
                video.factory.playback_sources(identity).map(drop)
            })?
        }
        Operation::First => {
            let shown = video.factory.first(identity, generation, allowed);
            w.observe()?;
            video.factory.playback_sources(identity)?;
            match shown {
                Ok(()) => Answer::Frame(next(frames)?),
                Err(e) => Answer::NoPicture(service::LastWords::from_error(
                    &e,
                    e.downcast_ref::<std::io::Error>()
                        .and_then(std::io::Error::raw_os_error),
                )),
            }
        }
        Operation::Desktop { generation: g, .. }
        | Operation::Terminal { generation: g, .. }
        | Operation::Restart { generation: g }
            if g != generation =>
        {
            Answer::Denied
        }
        op @ Operation::Desktop { .. } => {
            if matches!(
                video.factory.dispatch(identity, op, allowed),
                Ok(Answer::Done)
            ) {
                w.observe()?;
                Answer::Frame(next(frames)?)
            } else {
                Answer::Denied
            }
        }
        op @ Operation::Restart { .. } => {
            w.audio.borrow_mut().stop(0)?;
            video.release(true, true)?;
            video
                .factory
                .dispatch(identity, op, allowed)
                .unwrap_or(Answer::Denied)
        }
        Operation::Release { input, media } => {
            if media {
                w.audio.borrow_mut().stop(0)?;
            }
            video.release(input, media)?;
            Answer::Done
        }
        Operation::Clipboard => {
            let (n, kind) = w.clipboard.borrow_mut().revision()?;
            Answer::Revision(n, kind)
        }
        Operation::ClearClipboard { pending } => {
            w.clipboard.borrow_mut().clear_except_pending(pending)?;
            Answer::Done
        }
        Operation::Read(n, kind) => w
            .clipboard
            .borrow_mut()
            .copy(n, kind, allowed)
            .map(|payload| payload.map_or(Answer::Reading, Answer::Data))
            .unwrap_or(Answer::Denied),
        Operation::Write(n, data) => w
            .clipboard
            .borrow_mut()
            .paste(n, data, allowed)
            .map(|rev| Answer::Revision(rev, None))
            .unwrap_or(Answer::Denied),
        Operation::Resize {
            previous,
            desired,
            preflight,
        } => {
            let commit = || {
                if !allowed() {
                    return Ok(false);
                }
                // Never let an image or a pending launch span a layout change.
                w.audio.borrow_mut().stop(0)?;
                video.release(true, true)?;
                video.pending.clear();
                Ok(!rpc::fenced())
            };
            if w.display
                .borrow_mut()
                .resize(identity, &previous, &desired, preflight, commit)?
            {
                Answer::Done
            } else {
                Answer::Denied
            }
        }
        Operation::Playback { .. } => Answer::Denied,
        Operation::StopPlayback(route) => {
            w.audio.borrow_mut().stop(route)?;
            Answer::Done
        }
        op => video
            .factory
            .dispatch(identity, op, allowed)
            .unwrap_or(Answer::Denied),
    })
}
