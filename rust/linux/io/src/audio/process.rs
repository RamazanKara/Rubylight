//! Follow a game's PipeWire playback on the process discovery worker. The packet
//! sender only receives completed loopbacks and never enumerates processes or nodes.
use super::{Inbox, Input, Kind, Limiter, Loopback, Samples, pw};
use crate::process::{AudioProcess, creation_time};
use anyhow::{Context, Result, ensure};
use butterpollo_session::audio_scope::{Identity, tree};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const OPEN_BUDGET: Duration = Duration::from_secs(2);

pub(super) struct Selection {
    pub(super) root: AudioProcess,
    cancelled: Box<dyn Fn() -> bool + Send + Sync>,
}
impl Selection {
    pub(super) fn current(&self) -> bool {
        !(self.cancelled)() && self.root.alive()
    }
}

// Destroying a stream takes PipeWire's loop lock. Keep that on the worker,
// even if the sender drops a stale capture while the next one is opening.
struct Playing {
    serial: u64,
    channels: u32,
    position: String,
    stream: pw::Stream,
    inbox: Arc<Inbox>,
}
impl Playing {
    fn matches(&self, node: &pw::Node) -> bool {
        // Compare both inputs of Node::positions without parsing or allocating
        // on every registry notification. A live node can change its layout.
        self.serial == node.serial
            && self.channels == node.channels
            && self.position == node.position
            && self.stream.check().is_ok()
    }
}
impl Drop for Playing {
    fn drop(&mut self) {
        self.inbox.ended();
    }
}

/// Wake the discovery thread on playback changes. An unpark token coalesces
/// notifications while the worker is opening streams and routing the game.
pub struct ProcessFollower {
    current: Weak<Selection>,
    connection: Weak<pw::Connection>,
    streams: Vec<Playing>,
    _events: pw::Watch,
}
impl ProcessFollower {
    pub fn new() -> Self {
        let worker = std::thread::current();
        Self {
            current: Weak::new(),
            connection: Weak::new(),
            streams: Vec::new(),
            _events: pw::watch(Arc::new(move || worker.unpark())),
        }
    }

    /// Wait for a change or for the next process check. A stream publishes its
    /// identity, initial state and links in a burst. Coalesce that burst here,
    /// never sleeping or taking the discovery mutex on PipeWire's thread.
    pub fn wait(&self, interval: Duration) {
        let start = Instant::now();
        std::thread::park_timeout(interval);
        if let Some(left) = Duration::from_millis(25).checked_sub(start.elapsed()) {
            std::thread::sleep(left);
        }
    }

    pub fn clear(&mut self) {
        self.current = Weak::new();
        self.streams.clear();
    }

    /// Keep a link only while the same sender still uses the same process,
    /// display revision and server. A new server can reuse every object serial.
    pub fn follow(
        &mut self,
        process: AudioProcess,
        family: &[Identity],
        channels: usize,
        rate: u32,
        cancelled: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<Option<Loopback>> {
        ensure!(!cancelled() && process.alive(), "the audio source changed");
        let deadline = Instant::now() + OPEN_BUDGET;
        let connection = pw::connect()?;
        let nodes = playback(&connection, family);
        let same = self.connection.as_ptr() == Arc::as_ptr(&connection)
            && self
                .current
                .upgrade()
                .is_some_and(|active| active.root.identity == process.identity && active.current());
        if !same {
            self.clear();
        } else if !nodes.is_empty()
            && nodes.len() == self.streams.len()
            && nodes
                .iter()
                .zip(&self.streams)
                .all(|(node, live)| live.matches(node))
        {
            return Ok(None);
        }
        let selection = Arc::new(Selection {
            root: process,
            cancelled: Box::new(cancelled),
        });
        let capture = open(
            &connection,
            selection.clone(),
            &nodes,
            channels,
            rate,
            deadline,
            Some(&mut self.streams),
        )?;
        self.current = Arc::downgrade(&selection);
        self.connection = Arc::downgrade(&connection);
        Ok(Some(capture))
    }
}
impl Default for ProcessFollower {
    fn default() -> Self {
        Self::new()
    }
}

fn playback(connection: &pw::Connection, family: &[Identity]) -> Vec<pw::Node> {
    let mut nodes: Vec<_> = connection
        .nodes()
        .into_iter()
        .filter(|node| {
            node.running
                && node.plays()
                && node.serial != 0
                && node.pid.is_some_and(|pid| {
                    family
                        .iter()
                        .any(|member| member.pid == pid && creation_time(pid) == member.started)
                })
        })
        .collect();
    nodes.sort_unstable_by_key(|node| node.serial);
    nodes
}

fn open(
    connection: &Arc<pw::Connection>,
    selection: Arc<Selection>,
    nodes: &[pw::Node],
    channels: usize,
    rate: u32,
    deadline: Instant,
    mut followed: Option<&mut Vec<Playing>>,
) -> Result<Loopback> {
    let (main, other) = nodes
        .split_first()
        .context("the application has not opened a playback stream")?;
    ensure!(
        nodes.len() <= 32,
        "the application has too many simultaneous audio streams"
    );
    let mut links = Vec::new();
    let mut attach = |node: &pw::Node| -> Result<Input> {
        ensure!(selection.current(), "the audio source changed");
        let positions = node.positions();
        let live = followed.as_deref_mut().and_then(|previous| {
            let i = previous.iter().position(|old| old.matches(node))?;
            Some(previous.swap_remove(i))
        });
        let mut input = Input::new(
            &positions,
            channels,
            rate,
            false,
            live.as_ref().map(|old| old.inbox.clone()),
        )?;
        if let Some(old) = live {
            links.push(old);
        } else {
            let stream = input.listen(
                connection,
                Kind::AppCapture,
                &node.serial.to_string(),
                &positions,
                Some(deadline),
            )?;
            if followed.is_some() {
                links.push(Playing {
                    serial: node.serial,
                    channels: node.channels,
                    position: node.position.clone(),
                    stream,
                    inbox: input.inbox.clone(),
                });
            } else {
                input.stream = Some(stream);
            }
        }
        Ok(input)
    };
    let input = attach(main)?;
    let others = other.iter().map(attach).collect::<Result<Vec<_>>>()?;
    ensure!(selection.current(), "the audio source changed");
    ensure!(
        Instant::now() < deadline,
        "timed out opening application audio"
    );
    if let Some(previous) = followed {
        *previous = links;
    }
    Ok(Loopback {
        input,
        others,
        mix: Vec::new(),
        limiter: Limiter::new(rate),
        drained: None,
        process: Some(selection),
    })
}

/// The workstation's single-process path waits on its own activation thread.
pub struct ProcessActivation {
    process: AudioProcess,
    next: std::cell::Cell<Instant>,
}
impl ProcessActivation {
    pub fn new(process: AudioProcess) -> Result<Self> {
        Ok(Self {
            process,
            next: std::cell::Cell::new(Instant::now()),
        })
    }
    pub fn poll(&self, channels: usize) -> Result<Option<Loopback>> {
        if Instant::now() < self.next.get() {
            return Ok(None);
        }
        self.next.set(Instant::now() + Duration::from_millis(100));
        ensure!(
            self.process.alive(),
            "game process exited during audio activation"
        );
        let connection = pw::connect()?;
        let family = tree(self.process.identity, &crate::process::session_processes()?);
        let nodes = playback(&connection, &family);
        if nodes.is_empty() {
            return Ok(None);
        }
        let selection = Arc::new(Selection {
            root: self.process.clone(),
            cancelled: Box::new(|| false),
        });
        open(
            &connection,
            selection,
            &nodes,
            channels,
            48_000,
            Instant::now() + OPEN_BUDGET,
            None,
        )
        .map(Some)
    }
}
