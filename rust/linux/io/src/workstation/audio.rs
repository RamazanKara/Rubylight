//! A Work worker's private application mix and microphone. Only the limited
//! worker opens these services, after entering its own mount and PID namespaces.
mod microphone;
mod playback;
mod server;

use super::supervisor::PlaybackSource;
use crate::ipc::WorkstationMedia;
use crate::pw::{self, Connection};
use anyhow::{Context, Result, ensure};
use butterpollo_session::workstation::provider::audio::Direction;
use butterpollo_session::workstation::supervisor::{RefusalReason, rpc::media_wire::Stereo};
use microphone::Microphone;
use playback::Playback;
use server::Server;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const OUTPUT: &str = "rubylight-work-output";
const MIC: &str = "rubylight-work-microphone";
const RATE: u32 = 48_000;
const FRAMES: usize = Direction::Microphone.samples();

pub(super) struct Audio {
    // Drop the readers and their pinned connection before stopping the services.
    playback: Option<Playback>,
    microphone: Option<Microphone>,
    graph: Option<Graph>,
    server: Server,
    lease: u64,
}
struct Graph {
    connection: Arc<Connection>,
    topology: u64,
    _sink: Option<pw::VirtualSink>,
}

impl Audio {
    pub fn open(playback: bool, microphone: bool) -> Result<Self> {
        let server = Server::open()?;
        let mut audio = Self {
            playback: None,
            microphone: None,
            graph: None,
            server,
            lease: Uuid::new_v4().as_u64_pair().1,
        };
        if playback || microphone {
            let (connection, pulse) = audio.server.audio()?;
            // Work can go on with the sound alone.
            audio.microphone = microphone
                .then(|| Microphone::open(&connection))
                .transpose()
                .context(RefusalReason::ChildMicrophone)?;
            let sink = playback
                .then(|| connection.create_sink(OUTPUT, "Work speakers", 2))
                .transpose()?;
            let topology = pin(&audio.server, &connection, sink.as_ref(), microphone)?;
            if playback {
                audio.playback = Some(Playback::open(connection.clone(), pulse)?);
            }
            audio.graph = Some(Graph {
                connection,
                topology,
                _sink: sink,
            });
        }
        audio.check()?;
        Ok(audio)
    }
    pub fn check(&self) -> Result<()> {
        self.server.check()?;
        if let Some(graph) = &self.graph {
            ensure!(
                !graph.connection.broken() && graph.connection.topology() == graph.topology,
                "the private Work audio endpoints changed"
            );
        }
        if let Some(playback) = &self.playback {
            playback.check()?;
        }
        if let Some(microphone) = &self.microphone {
            microphone.check()?;
        }
        Ok(())
    }
    pub fn lease(&self) -> u64 {
        if self.check().is_ok() { self.lease } else { 0 }
    }
    pub fn playback(
        &mut self,
        route: u64,
        sources: &[PlaybackSource],
        mixed: &mut [Option<Stereo>],
    ) -> Result<()> {
        self.check()?;
        let playback = self
            .playback
            .as_ref()
            .context("Work playback is disabled")?;
        playback.read(route, sources, mixed)?;
        self.check()
    }
    pub fn stop(&mut self, route: u64) -> Result<()> {
        if let Some(playback) = &self.playback {
            playback.stop(route)?;
        }
        Ok(())
    }
    pub fn microphone(
        &mut self,
        samples: &[i16],
        started: Instant,
        allowed: &dyn Fn() -> bool,
        fence: &Arc<WorkstationMedia>,
    ) -> Result<bool> {
        self.check()?;
        let mic = self
            .microphone
            .as_ref()
            .context("Work microphone is disabled")?;
        mic.send(
            samples,
            started,
            &|| allowed() && self.check().is_ok(),
            fence,
        )
    }
}

/// Sample the graph between two event counters. Every subsequent change,
/// including a transient loss, permanently invalidates this generation.
fn pin(
    server: &Server,
    connection: &Connection,
    sink: Option<&pw::VirtualSink>,
    microphone: bool,
) -> Result<u64> {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        server.check()?;
        ensure!(!connection.broken(), "the Work audio server stopped");
        let before = connection.topology();
        let nodes = connection.nodes();
        let mut speakers = sink;
        let mut mic = microphone;
        let mut owned = true;
        for node in nodes {
            if node.class.starts_with("Audio/Sink") || node.class == "Audio/Duplex" {
                ensure!(
                    speakers.take().is_some_and(|s| s.id == node.id) && node.name == OUTPUT,
                    "the Work graph contains a foreign output"
                );
            } else if node.class.starts_with("Audio/Source") {
                ensure!(
                    mic && node.name == MIC,
                    "the Work graph contains a foreign input"
                );
                mic = false;
            } else {
                continue;
            }
            owned &= node.pid == Some(std::process::id()) && node.serial != 0;
        }
        let output = connection.default(pw::Default::Sink);
        let input = connection.default(pw::Default::Source);
        let input_ready = if microphone {
            input.as_deref() == Some(MIC)
        } else {
            input.is_none() || input == output
        };
        if owned
            && !mic
            && speakers.is_none()
            && input_ready
            && output.as_deref() == sink.map(|_| OUTPUT)
            && connection.cookie() != 0
            && connection.topology() == before
        {
            return Ok(before);
        }
        ensure!(
            Instant::now() < end,
            "WirePlumber did not select the private Work endpoints"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
