//! A private game publishes one output for its entire life. Only the game is sent
//! there. Neither launching nor restoring this route writes a desktop default.
use super::{Connection, Route, VirtualSink, endpoints, find, published_sink};
use crate::{
    audio::Loopback,
    audio_party_route::{CouchMirror, CouchMirrorRing},
    process::gamescope::Reservation,
    pw::{self, Kind, Open, Samples},
};
use anyhow::{Context, Result, ensure};
use butterpollo_config::config::Config;
use std::{
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

pub(super) const PREFIX: &str = "rubylight-gamescope-";
const DUMMY: &str = "rubylight-dummy";

pub(super) struct Sink {
    name: String,
    connection: Arc<Connection>,
    serial: u64,
    positions: Vec<u32>,
    mirror: Mutex<Option<Mirror>>,
    device: VirtualSink,
    _dummy: Option<VirtualSink>,
}

struct Mirror {
    capture: pw::Stream,
    output: CouchMirror,
}

impl Samples for CouchMirrorRing {
    fn process(&self, samples: &mut [f32], channels: usize, _: u64) {
        self.push_interleaved(samples, channels);
    }
}

impl Sink {
    /// With the layout of the client that starts the game, for the game's whole life: another one
    /// would mean another device, and move live game streams. `Loopback` mixes for a client that
    /// resumes or joins with a different layout.
    fn create(channels: usize) -> Result<Self> {
        let connection = pw::connect()?;
        // PID namespaces can share a PipeWire server. Never reuse a previous
        // game's name, even if an old child tries to reconnect after a crash.
        let id = std::fs::read_to_string("/proc/sys/kernel/random/uuid")
            .context("allocating a private game audio device name")?;
        let name = format!("{PREFIX}{}", id.trim());
        // On a headless PC pipewire-pulse removes auto_null when any sink
        // appears. Keep a separate silent desktop output in that case, or the
        // session manager would direct the entire desktop to the game.
        let dummy = if connection
            .nodes()
            .iter()
            .any(|n| n.is_sink() && n.name != "auto_null")
        {
            None
        } else {
            Some(published_sink(&connection, DUMMY, "Dummy Output", 2)?.0)
        };
        let layout = match channels {
            2 | 6 => channels,
            // PipeWire's channel order here ends at 7.1; a 7.1.4 client's heights stay silent.
            _ => 8,
        };
        let (device, node) = published_sink(&connection, &name, "Rubylight Game", layout)?;
        let sink = Self {
            name,
            connection,
            serial: node.serial,
            positions: node.positions(),
            mirror: Mutex::new(None),
            device,
            _dummy: dummy,
        };
        sink.check()?;
        Ok(sink)
    }

    pub(super) fn check(&self) -> Result<()> {
        ensure!(
            self.device.alive()
                && self.serial != 0
                && self
                    .connection
                    .nodes()
                    .iter()
                    .any(|node| node.serial == self.serial
                        && node.name == self.name
                        && node.is_sink()),
            "The game's private PipeWire output closed. Restart the game to restore sound."
        );
        ensure!(
            self.connection
                .default(pw::Default::Sink)
                .is_none_or(|name| !name.starts_with(PREFIX)),
            "The game's private output became the desktop default. Choose another desktop output to keep game sound private."
        );
        Ok(())
    }

    pub(super) fn channels(&self) -> usize {
        self.positions.len()
    }

    fn play_on_pc(&self, config: &Config, enabled: bool) -> Result<()> {
        let mut mirror = self.mirror.lock().unwrap_or_else(PoisonError::into_inner);
        if !enabled {
            *mirror = None;
            return Ok(());
        }
        let previous = mirror.take();
        let available = endpoints()?;
        let endpoint = find(&available, config.get("audio_sink", ""))
            .or_else(|| available.iter().find(|e| e.default))
            .filter(|e| e.id != DUMMY && e.id != "auto_null")
            .context("No separate audio output is available on this PC")?;
        if previous.as_ref().is_some_and(|m| {
            m.output.endpoint_id() == endpoint.id
                && m.output.fault_reason().is_none()
                && m.capture.check().is_ok()
        }) {
            *mirror = previous;
            return Ok(());
        }
        drop(previous);
        let output = CouchMirror::on_endpoint(endpoint.clone(), None)?;
        let capture = self.connection.stream(
            Open {
                kind: Kind::PrivateCapture,
                target: Some(&self.serial.to_string()),
                name: "Rubylight local game audio",
                rate: 48_000,
                positions: &self.positions,
                latency_frames: 240,
            },
            output.ring().clone(),
        )?;
        *mirror = Some(Mirror { capture, output });
        Ok(())
    }

    pub(super) fn warning(&self, host_audio: bool) -> Option<&'static str> {
        (host_audio
            && self
                .mirror
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .is_none_or(|m| m.capture.check().is_err() || m.output.fault_reason().is_some()))
        .then_some("The game is streaming privately, but the PC's speakers are unavailable.")
    }
}

impl Route {
    /// Only the owner chooses local playback. A guest shares the monitor and
    /// must never create, retarget or mute the game's speaker mirror. `channels` is what the
    /// stream will capture, and counts only for the launch that starts the game.
    pub fn gamescope(
        config: &Config,
        directory: &Path,
        host_audio: Option<bool>,
        channels: usize,
        reservation: &Reservation,
    ) -> Result<Self> {
        let sink = match reservation.audio::<Sink>() {
            Some(sink) => {
                sink.check()?;
                sink
            }
            None => {
                ensure!(
                    host_audio.is_some(),
                    "The game's private audio output has closed"
                );
                let sink = Arc::new(Sink::create(channels)?);
                reservation.bind_audio(sink.clone())?;
                sink
            }
        };
        if let Some(enabled) = host_audio
            && let Err(error) = sink.play_on_pc(config, enabled)
        {
            tracing::warn!(%error, "local game playback is unavailable");
        }
        Ok(Self {
            sink: sink.name.clone(),
            private: Some(sink),
            directory: directory.into(),
            keep_default: false,
            capture_only: true,
            virtual_sink: true,
            host_audio: host_audio.unwrap_or(false),
            requested_sink: String::new(),
            id: 0,
        })
    }
    pub fn private(&self) -> bool {
        self.private.is_some()
    }
    pub fn open_capture(
        &self,
        channels: usize,
        rate: u32,
        name: &str,
        trace: bool,
    ) -> Result<Loopback> {
        let Some(sink) = &self.private else {
            return Loopback::new_sink_rate_traced(channels, rate, name, trace);
        };
        ensure!(
            name == sink.name,
            "The game's private audio output is unavailable"
        );
        sink.check()?;
        Loopback::open(
            &sink.connection,
            Kind::PrivateCapture,
            &sink.serial.to_string(),
            &sink.positions,
            channels,
            rate,
            trace,
        )
    }
}

pub(crate) fn game_sink(reservation: &Reservation) -> Result<(String, Arc<Connection>)> {
    let sink = reservation
        .audio::<Sink>()
        .context("No private audio output was prepared for the game")?;
    sink.check()?;
    Ok((sink.name.clone(), sink.connection.clone()))
}
