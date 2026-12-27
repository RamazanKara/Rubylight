//! This process's PipeWire connection: the graph's devices and program streams, the default
//! devices, and audio streams of 32-bit float samples.
use anyhow::{Context, Result, bail};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    os::fd::{IntoRawFd, OwnedFd},
    ptr::NonNull,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

#[repr(C)]
struct RawNode {
    id: u32,
    serial: u64,
    pid: u32,
    pulse_server: u32,
    channels: u32,
    running: i32,
    name: *const c_char,
    description: *const c_char,
    class: *const c_char,
    position: *const c_char,
    binary: *const c_char,
    app: *const c_char,
    driver: *const c_char,
    target: *const c_char,
    target_type: *const c_char,
    target_revision: u64,
}
type Changed = unsafe extern "C" fn(*mut c_void);
type Data = unsafe extern "C" fn(*mut c_void, *mut f32, u32, u32, u64);
type State = unsafe extern "C" fn(*mut c_void, c_int, *const c_char);
unsafe extern "C" {
    fn rl_pw_open(changed: Changed, user: *mut c_void, error: *mut c_int, fd: c_int)
    -> *mut c_void;
    fn rl_pw_close(pw: *mut c_void);
    fn rl_pw_broken(pw: *mut c_void) -> c_int;
    fn rl_pw_cookie(pw: *mut c_void) -> u32;
    fn rl_pw_topology(pw: *mut c_void) -> u64;
    fn rl_pw_game_video(pw: *mut c_void, id: u32, pid: u32, cookie: *mut u32) -> u64;
    fn rl_pw_nodes(
        pw: *mut c_void,
        each: unsafe extern "C" fn(*mut c_void, *const RawNode),
        user: *mut c_void,
    );
    fn rl_pw_default(pw: *mut c_void, which: c_int) -> *mut c_char;
    fn rl_pw_restore_default(
        pw: *mut c_void,
        source: c_int,
        applied: *const c_char,
        value: *const c_char,
    ) -> c_int;
    #[cfg(test)]
    fn rl_pw_restore_needed(
        before: u64,
        after: u64,
        current: *const c_char,
        configured: *const c_char,
        applied: *const c_char,
    ) -> c_int;
    fn rl_pw_has_defaults(pw: *mut c_void) -> c_int;
    fn rl_pw_set_metadata(
        pw: *mut c_void,
        subject: u32,
        serial: u64,
        target_revision: u64,
        key: *const c_char,
        kind: *const c_char,
        value: *const c_char,
    ) -> c_int;
    fn rl_pw_sync(pw: *mut c_void) -> c_int;
    fn rl_pw_create_sink(
        pw: *mut c_void,
        name: *const c_char,
        description: *const c_char,
        channels: u32,
        position: *const c_char,
        rate: u32,
        quantum: u32,
        id: *mut u32,
        error: *mut c_int,
    ) -> *mut c_void;
    fn rl_pw_destroy_proxy(pw: *mut c_void, proxy: *mut c_void);
    fn rl_pw_stream(
        pw: *mut c_void,
        kind: c_int,
        target: *const c_char,
        name: *const c_char,
        rate: u32,
        channels: u32,
        positions: *const u32,
        latency_frames: u32,
        timeout_ns: i64,
        data: Data,
        state: State,
        user: *mut c_void,
        error: *mut c_int,
    ) -> *mut c_void;
    fn rl_pw_stream_close(stream: *mut c_void);
}

/// One 5 ms packet at 48 kHz per cycle of the host's own sinks. PipeWire rounds what a stream asks
/// for down to a power of two, and with 256 frames up to a packet waited for the next cycle and
/// packets left 5.3 and 0 ms apart. Only a forced quantum may be another number.
const SINK_QUANTUM: u32 = 240;

/// The exact target.object metadata, including the desktop's value type.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Target {
    pub(crate) kind: Option<String>,
    pub(crate) value: String,
}

/// A device or a program's stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Node {
    pub(crate) id: u32,
    pub(crate) serial: u64,
    pub(crate) pid: Option<u32>,
    pub(crate) pulse_server: u32,
    pub(crate) channels: u32,
    pub(crate) running: bool,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) class: String,
    pub(crate) position: String,
    pub(crate) binary: String,
    pub(crate) app: String,
    pub(crate) driver: String,
    pub(crate) target: Option<Target>,
    target_revision: u64,
}
impl Node {
    pub(crate) fn is_sink(&self) -> bool {
        matches!(self.class.as_str(), "Audio/Sink" | "Audio/Duplex")
    }
    pub(crate) fn plays(&self) -> bool {
        self.class == "Stream/Output/Audio"
    }
    /// The channels as SPA channel numbers, in [`CHANNELS`]' order whatever the device's own is:
    /// a capture gets the order it asks for, and the mix to the stream's channels goes by this one.
    pub(crate) fn positions(&self) -> Vec<u32> {
        let mut named: Vec<u32> = self
            .position
            .trim_matches(['[', ']', ' '])
            .split([',', ' '])
            .filter(|name| !name.is_empty())
            .map(channel_number)
            .collect();
        let count = if self.channels > 0 {
            self.channels as usize
        } else if named.is_empty() {
            2
        } else {
            named.len()
        };
        // The native capture supports at most 16 channels. Invalid graph
        // metadata must never determine an unbounded allocation.
        if count > 16 {
            return vec![];
        }
        if named.len() == count {
            if named.iter().all(|number| mask_bit(*number).is_some()) {
                named.sort_by_key(|number| mask_bit(*number));
            }
            named
        } else {
            positions(count)
        }
    }
}
/// The SPA numbers of the channels Windows' speaker masks can name, by mask bit.
const CHANNELS: [(&str, u32); 18] = [
    ("FL", 3),
    ("FR", 4),
    ("FC", 5),
    ("LFE", 6),
    ("RL", 12),
    ("RR", 13),
    ("FLC", 9),
    ("FRC", 10),
    ("RC", 11),
    ("SL", 7),
    ("SR", 8),
    ("TC", 14),
    ("TFL", 15),
    ("TFC", 16),
    ("TFR", 17),
    ("TRL", 18),
    ("TRC", 19),
    ("TRR", 20),
];
fn mask_bit(number: u32) -> Option<usize> {
    CHANNELS.iter().position(|(_, known)| *known == number)
}
fn channel_number(name: &str) -> u32 {
    if name == "MONO" {
        return 2;
    }
    CHANNELS
        .iter()
        .find(|(known, _)| *known == name)
        .map_or(0, |(_, number)| *number)
}
/// The Windows speaker mask of a channel order, 0 when a channel has no place in one.
pub(crate) fn mask(positions: &[u32]) -> u32 {
    let mut mask = 0;
    let mut last = None;
    for position in positions {
        // The mask's order is the samples' order only when the bits rise.
        let Some(bit) = mask_bit(*position).filter(|bit| last.is_none_or(|last| *bit > last))
        else {
            return 0;
        };
        last = Some(bit);
        mask |= 1 << bit;
    }
    mask
}
/// Moonlight's and WAVE's channel order for `channels`: L R C LFE, back, side, above.
pub(crate) fn positions(channels: usize) -> Vec<u32> {
    let names: &[&str] = match channels {
        1 => return vec![2],
        2 => &["FL", "FR"],
        4 => &["FL", "FR", "RL", "RR"],
        6 => &["FL", "FR", "FC", "LFE", "RL", "RR"],
        8 => &["FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR"],
        12 => &[
            "FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR", "TFL", "TFR", "TRL", "TRR",
        ],
        _ => return vec![0; channels],
    };
    names.iter().map(|name| channel_number(name)).collect()
}
fn position_text(channels: usize) -> String {
    let names: Vec<_> = positions(channels)
        .iter()
        .filter_map(|number| CHANNELS.iter().find(|(_, known)| known == number))
        .map(|(name, _)| *name)
        .collect();
    names.join(",")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Default {
    Sink = 0,
    Source = 1,
    ConfiguredSink = 2,
    ConfiguredSource = 3,
}

type Listener = Arc<dyn Fn() + Send + Sync>;
static LISTENERS: Mutex<Vec<(u64, Listener)>> = Mutex::new(Vec::new());
static NEXT_LISTENER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// Calls back on any change of the devices, program streams or defaults while it lives.
pub(crate) struct Watch(u64);
pub(crate) fn watch(listener: Listener) -> Watch {
    let id = NEXT_LISTENER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    listeners().push((id, listener));
    Watch(id)
}
fn listeners() -> std::sync::MutexGuard<'static, Vec<(u64, Listener)>> {
    LISTENERS.lock().unwrap_or_else(PoisonError::into_inner)
}
impl Drop for Watch {
    fn drop(&mut self) {
        listeners().retain(|(id, _)| *id != self.0);
    }
}
unsafe extern "C" fn changed(_user: *mut c_void) {
    let all: Vec<_> = listeners().iter().map(|(_, l)| l.clone()).collect();
    for listener in all {
        listener();
    }
}

pub(crate) struct Connection(NonNull<c_void>);
// SAFETY: every call takes the connection's own loop lock.
unsafe impl Send for Connection {}
// SAFETY: as above.
unsafe impl Sync for Connection {}
impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: opened once, closed once; streams and sinks hold the connection.
        unsafe { rl_pw_close(self.0.as_ptr()) };
    }
}

static CONNECTION: Mutex<Option<Arc<Connection>>> = Mutex::new(None);

/// The process's connection, opened again when the server restarted.
pub(crate) fn connect() -> Result<Arc<Connection>> {
    let mut slot = CONNECTION.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(connection) = slot.as_ref().filter(|connection| !connection.broken()) {
        return Ok(connection.clone());
    }
    let connection = Connection::open(None)
        .context("connecting to PipeWire; audio needs a running PipeWire session")?;
    *slot = Some(connection.clone());
    Ok(connection)
}

fn text(value: &str) -> Result<CString> {
    CString::new(value).context("a device name with a NUL")
}
fn check(what: &str, result: c_int) -> Result<()> {
    if result < 0 {
        return Err(std::io::Error::from_raw_os_error(-result)).with_context(|| what.to_owned());
    }
    Ok(())
}

fn pulse_server(pid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(peer) = std::fs::metadata(format!("/proc/{pid}/exe")) else {
        return false;
    };
    // User namespaces can remap the owner. Match the executable instead,
    // including distributions where pipewire-pulse is a link to pipewire.
    ["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"]
        .iter()
        .any(|dir| {
            std::fs::metadata(format!("{dir}/pipewire-pulse")).is_ok_and(|installed| {
                (installed.dev(), installed.ino()) == (peer.dev(), peer.ino())
            })
        })
}

impl Connection {
    /// Keep a Work session on the validated daemon socket. Never cache or
    /// reopen it through the process's desktop connection.
    pub(crate) fn isolated(socket: OwnedFd) -> Result<Arc<Self>> {
        Self::open(Some(socket)).context("connecting to the Work audio server")
    }

    fn open(socket: Option<OwnedFd>) -> std::io::Result<Arc<Self>> {
        let fd = socket.map_or(-1, IntoRawFd::into_raw_fd);
        let mut error = 0;
        // SAFETY: the callee consumes the descriptor even on failure. The
        // callback ignores its user pointer, and error lives through the call.
        let raw = unsafe { rl_pw_open(changed, std::ptr::null_mut(), &mut error, fd) };
        let raw = NonNull::new(raw).ok_or_else(|| std::io::Error::from_raw_os_error(-error))?;
        Ok(Arc::new(Self(raw)))
    }

    pub(crate) fn topology(&self) -> u64 {
        // SAFETY: the connection is live and the counter is atomic.
        unsafe { rl_pw_topology(self.0.as_ptr()) }
    }

    pub(crate) fn game_video(
        &self,
        node: u32,
        pid: u32,
    ) -> Result<rubylight_linux_desktop::gamescope::Video> {
        let mut cookie = 0;
        // Most launches already have both registry entries. Otherwise the first round trip
        // brings new globals, the second brings credentials from their client proxies.
        for attempt in 0..=2 {
            // SAFETY: this connection is live and cookie is borrowed only for this call.
            let serial = unsafe { rl_pw_game_video(self.0.as_ptr(), node, pid, &mut cookie) };
            if serial != 0 {
                return Ok(rubylight_linux_desktop::gamescope::Video {
                    node,
                    serial,
                    cookie,
                    pid,
                });
            }
            if attempt != 2 {
                // SAFETY: the connection stays open and the call takes the loop lock.
                check("checking the game's PipeWire stream", unsafe {
                    rl_pw_sync(self.0.as_ptr())
                })?;
            }
        }
        anyhow::bail!("Gamescope did not publish a PipeWire stream owned by its compositor")
    }

    pub(crate) fn cookie(&self) -> u32 {
        // SAFETY: the connection is open and the loop lock protects core updates.
        unsafe { rl_pw_cookie(self.0.as_ptr()) }
    }
    pub(crate) fn broken(&self) -> bool {
        // SAFETY: the connection is open.
        unsafe { rl_pw_broken(self.0.as_ptr()) != 0 }
    }
    pub(crate) fn nodes(&self) -> Vec<Node> {
        unsafe extern "C" fn each(user: *mut c_void, node: *const RawNode) {
            // SAFETY: `user` is the vector below; the node and its strings live for the call.
            unsafe {
                let text = |s: *const c_char| {
                    if s.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(s).to_string_lossy().into_owned()
                    }
                };
                let node = &*node;
                (*user.cast::<Vec<Node>>()).push(Node {
                    id: node.id,
                    serial: node.serial,
                    pid: (node.pid != 0).then_some(node.pid),
                    pulse_server: node.pulse_server,
                    channels: node.channels,
                    running: node.running != 0,
                    name: text(node.name),
                    description: text(node.description),
                    class: text(node.class),
                    position: text(node.position),
                    binary: text(node.binary),
                    app: text(node.app),
                    driver: text(node.driver),
                    target: (!node.target.is_null()).then(|| Target {
                        kind: (!node.target_type.is_null()).then(|| text(node.target_type)),
                        value: text(node.target),
                    }),
                    target_revision: node.target_revision,
                });
            }
        }
        let mut nodes = Vec::<Node>::new();
        // SAFETY: `each` runs only during the call.
        unsafe { rl_pw_nodes(self.0.as_ptr(), each, (&raw mut nodes).cast()) };
        // The PID on a forwarded Pulse stream is useful only when its peer
        // really is the local broker. Inspect it outside the graph lock.
        for node in &mut nodes {
            if node.pulse_server != 0 && node.plays() && !pulse_server(node.pulse_server) {
                node.pid = None;
            }
        }
        nodes
    }
    pub(crate) fn default(&self, which: Default) -> Option<String> {
        // SAFETY: the returned text is ours to free.
        unsafe {
            let raw = rl_pw_default(self.0.as_ptr(), which as c_int);
            if raw.is_null() {
                return None;
            }
            let name = CStr::from_ptr(raw).to_string_lossy().into_owned();
            libc::free(raw.cast());
            Some(name).filter(|name| !name.is_empty())
        }
    }
    /// Whether there is a session manager. It keeps the default devices and takes them along.
    pub(crate) fn has_defaults(&self) -> bool {
        // SAFETY: the connection is open.
        unsafe { rl_pw_has_defaults(self.0.as_ptr()) != 0 }
    }
    fn metadata(
        &self,
        node: Option<&Node>,
        key: &str,
        kind: Option<&str>,
        value: Option<&str>,
    ) -> Result<()> {
        let (key, kind, value) = (
            text(key)?,
            kind.map(text).transpose()?,
            value.map(text).transpose()?,
        );
        let raw = |value: &Option<CString>| value.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        // SAFETY: the texts live through the call; null removes the key.
        check("setting PipeWire metadata", unsafe {
            rl_pw_set_metadata(
                self.0.as_ptr(),
                node.map_or(0, |node| node.id),
                node.map_or(0, |node| node.serial),
                node.map_or(0, |node| node.target_revision),
                key.as_ptr(),
                raw(&kind),
                raw(&value),
            )
        })
    }

    /// Wait once per batch for the metadata write and the resulting events.
    pub(crate) fn flush_metadata(&self) -> Result<()> {
        for _ in 0..2 {
            // SAFETY: the connection is open.
            check("PipeWire", unsafe { rl_pw_sync(self.0.as_ptr()) })?;
        }
        Ok(())
    }
    /// Chooses the default device as the desktop's sound settings do; `None` lets the session
    /// manager pick.
    pub(crate) fn set_default(&self, source: bool, name: Option<&str>) -> Result<()> {
        let key = if source {
            "default.configured.audio.source"
        } else {
            "default.configured.audio.sink"
        };
        let value = name.map(|name| serde_json::json!({ "name": name }).to_string());
        self.metadata(
            None,
            key,
            value.as_ref().map(|_| "Spa:String:JSON"),
            value.as_deref(),
        )?;
        self.flush_metadata()
    }
    pub(crate) fn restore_default(
        &self,
        source: bool,
        applied: &str,
        previous: Option<&str>,
    ) -> Result<()> {
        let applied = text(applied)?;
        let value = previous
            .map(|name| text(&serde_json::json!({ "name": name }).to_string()))
            .transpose()?;
        // SAFETY: the connection and strings live through the synchronous call.
        check("restoring the PipeWire default", unsafe {
            rl_pw_restore_default(
                self.0.as_ptr(),
                i32::from(source),
                applied.as_ptr(),
                value.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            )
        })
    }

    /// Queue a move or restore, conditional on the node and its target still matching.
    pub(crate) fn move_stream(&self, node: &Node, target: Option<&Target>) -> Result<()> {
        self.metadata(
            Some(node),
            "target.object",
            target.and_then(|t| t.kind.as_deref()),
            target.map(|t| t.value.as_str()),
        )
    }
    /// A sink that plays nowhere, gone with the value or this process. Programs on it play
    /// [`SINK_QUANTUM`] frames per cycle.
    pub(crate) fn create_sink(
        self: &Arc<Self>,
        name: &str,
        description: &str,
        channels: usize,
    ) -> Result<VirtualSink> {
        let (c_name, description, position) = (
            text(name)?,
            text(description)?,
            text(&position_text(channels))?,
        );
        let mut error = 0;
        let mut id = u32::MAX;
        // SAFETY: the texts live through the call.
        let proxy = unsafe {
            rl_pw_create_sink(
                self.0.as_ptr(),
                c_name.as_ptr(),
                description.as_ptr(),
                channels as u32,
                position.as_ptr(),
                48_000,
                SINK_QUANTUM,
                &mut id,
                &mut error,
            )
        };
        let proxy = NonNull::new(proxy)
            .ok_or_else(|| std::io::Error::from_raw_os_error(-error))
            .context("creating a virtual sink")?;
        Ok(VirtualSink {
            proxy,
            id,
            connection: self.clone(),
        })
    }
    pub(crate) fn stream(
        self: &Arc<Self>,
        open: Open<'_>,
        sink: Arc<dyn Samples>,
    ) -> Result<Stream> {
        self.stream_with_timeout(open, sink, std::time::Duration::from_secs(2))
    }
    pub(crate) fn stream_with_timeout(
        self: &Arc<Self>,
        open: Open<'_>,
        sink: Arc<dyn Samples>,
        timeout: std::time::Duration,
    ) -> Result<Stream> {
        let target = open.target.map(text).transpose()?;
        let name = text(open.name)?;
        let user = Box::new(User {
            samples: sink,
            streaming: AtomicBool::new(false),
            failed: Mutex::new(None),
        });
        thread_local! {
            // A cycle this thread misses is sound the stream misses. Not every PipeWire version
            // raises a client's data thread itself.
            static RAISED: crate::sched::Raised = crate::sched::Raised::realtime(20);
        }
        unsafe extern "C" fn data(
            user: *mut c_void,
            samples: *mut f32,
            frames: u32,
            channels: u32,
            first_ns: u64,
        ) {
            RAISED.with(|_| ());
            // SAFETY: the user data outlives the stream; the buffer holds that many samples.
            unsafe {
                let samples =
                    std::slice::from_raw_parts_mut(samples, frames as usize * channels as usize);
                (*user.cast::<User>())
                    .samples
                    .process(samples, channels as usize, first_ns);
            }
        }
        unsafe extern "C" fn state(user: *mut c_void, state: c_int, error: *const c_char) {
            // SAFETY: the user data lives through the final state callback.
            let user = unsafe { &*user.cast::<User>() };
            user.streaming.store(state == 3, Ordering::Release); // PW_STREAM_STATE_STREAMING
            // PW_STREAM_STATE_ERROR, and PW_STREAM_STATE_UNCONNECTED: the target went.
            if state > 0 {
                return;
            }
            // SAFETY: as above; the error text lives for the call.
            unsafe {
                let error = if error.is_null() {
                    "the audio device went away".to_owned()
                } else {
                    CStr::from_ptr(error).to_string_lossy().into_owned()
                };
                *user.failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
                user.samples.ended();
            }
        }
        let mut error = 0;
        // SAFETY: every pointer lives through the call, and `user` until the stream is closed.
        let raw = unsafe {
            rl_pw_stream(
                self.0.as_ptr(),
                open.kind as c_int,
                target.as_ref().map_or(std::ptr::null(), |t| t.as_ptr()),
                name.as_ptr(),
                open.rate,
                open.positions.len() as u32,
                open.positions.as_ptr(),
                open.latency_frames,
                timeout.as_nanos().min(i64::MAX as u128) as i64,
                data,
                state,
                (&raw const *user).cast_mut().cast(),
                &mut error,
            )
        };
        let Some(raw) = NonNull::new(raw) else {
            let said = user
                .failed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            let error = std::io::Error::from_raw_os_error(-error);
            bail!(
                "opening an audio stream: {}",
                said.unwrap_or_else(|| error.to_string())
            );
        };
        Ok(Stream {
            raw,
            user,
            connection: self.clone(),
        })
    }
}

pub(crate) struct VirtualSink {
    proxy: NonNull<c_void>,
    pub(crate) id: u32,
    connection: Arc<Connection>,
}
// SAFETY: used only through the connection's lock.
unsafe impl Send for VirtualSink {}
// SAFETY: as above.
unsafe impl Sync for VirtualSink {}
impl VirtualSink {
    pub(crate) fn alive(&self) -> bool {
        !self.connection.broken()
    }
}
impl Drop for VirtualSink {
    fn drop(&mut self) {
        // SAFETY: the proxy belongs to the open connection and is destroyed once.
        unsafe { rl_pw_destroy_proxy(self.connection.0.as_ptr(), self.proxy.as_ptr()) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// What plays on the sink `target`, until it goes away.
    SinkCapture = 0,
    Play = 1,
    /// A microphone other programs record from, named `target`.
    Microphone = 2,
    /// What one program's stream plays; `target` is its serial.
    AppCapture = 3,
    /// A particular sink's monitor. Never reconnect to the desktop on loss.
    PrivateCapture = 4,
}
pub(crate) struct Open<'a> {
    pub(crate) kind: Kind,
    pub(crate) target: Option<&'a str>,
    pub(crate) name: &'a str,
    pub(crate) rate: u32,
    pub(crate) positions: &'a [u32],
    pub(crate) latency_frames: u32,
}
/// The other end of a stream. Runs on PipeWire's data thread, so it must not block.
pub(crate) trait Samples: Send + Sync {
    /// Reads captured samples, or writes every one to play.
    /// Only Work capture requests a first-sample CLOCK_MONOTONIC timestamp.
    fn process(&self, samples: &mut [f32], channels: usize, first_ns: u64);
    fn ended(&self) {}
}
struct User {
    samples: Arc<dyn Samples>,
    streaming: AtomicBool,
    failed: Mutex<Option<String>>,
}
pub(crate) struct Stream {
    raw: NonNull<c_void>,
    user: Box<User>,
    connection: Arc<Connection>,
}
// SAFETY: used only through the connection's lock.
unsafe impl Send for Stream {}
// SAFETY: as above.
unsafe impl Sync for Stream {}
impl Stream {
    pub(crate) fn streaming(&self) -> bool {
        self.user.streaming.load(Ordering::Acquire)
    }

    /// Why the stream ended, once it has.
    pub(crate) fn check(&self) -> Result<()> {
        if let Some(error) = &*self
            .user
            .failed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            bail!("the audio stream ended: {error}");
        }
        if self.connection.broken() {
            bail!("the connection to PipeWire ended");
        }
        Ok(())
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: closed once; no callback runs after it, and `user` drops afterwards.
        unsafe { rl_pw_stream_close(self.raw.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_waits_for_one_complete_metadata_generation() {
        let current = c"desktop".as_ptr();
        let applied = c"stream".as_ptr();
        let missing = std::ptr::null();
        // SAFETY: the snapshot contains only static C strings or absent properties.
        let needed =
            |after, now, chosen| unsafe { rl_pw_restore_needed(7, after, now, chosen, applied) };
        // A restart while waiting for the initial snapshot, with current
        // arriving before the configured choice, must leave the journal.
        assert_eq!(needed(8, current, missing), -libc::EAGAIN);
        assert_eq!(needed(8, current, applied), -libc::EAGAIN);
        assert_eq!(needed(7, missing, missing), -libc::EAGAIN);
        assert_eq!(needed(7, current, applied), 1);
        assert_eq!(needed(7, current, current), 0);
        assert_eq!(needed(7, current, missing), 0);
    }

    #[test]
    fn speaker_masks_follow_the_channel_order() {
        assert_eq!(mask(&positions(2)), 0x3);
        assert_eq!(mask(&positions(6)), 0x3f);
        assert_eq!(mask(&positions(8)), 0x63f);
        assert_eq!(mask(&positions(12)), 0x2d63f);
        assert_eq!(mask(&[4, 3]), 0);
        assert_eq!(mask(&[3, 0]), 0);
        assert_eq!(position_text(6), "FL,FR,FC,LFE,RL,RR");
        assert_eq!(
            position_text(12),
            "FL,FR,FC,LFE,RL,RR,SL,SR,TFL,TFR,TRL,TRR"
        );
    }

    /// ALSA's surround profiles name the rear pair before the center.
    #[test]
    fn a_device_is_captured_in_the_masks_order_whatever_its_own_is() {
        let node = |position: &str| Node {
            position: position.into(),
            ..std::default::Default::default()
        };
        for (position, expected) in [
            ("FL,FR,RL,RR,FC,LFE", 0x3f),
            ("FL,FR,FC,LFE,SL,SR", 0x60f),
            ("FL,FR,RL,RR,FC,LFE,SL,SR", 0x63f),
            ("[ FL FR RL RR FLC FRC ]", 0xf3),
            ("SL,SR,TFL,TFR,TRL,TRR,FL,FR,RL,RR,FC,LFE", 0x2d63f),
        ] {
            assert_eq!(mask(&node(position).positions()), expected, "{position}");
        }
        assert_eq!(
            node("FL,FR,RL,RR,FC,LFE").positions(),
            positions(6),
            "the order the capture asks for"
        );
        // Without a name for every channel the device's own order is all there is.
        assert_eq!(node("RL,AUX0,FL").positions(), [12, 0, 3]);
    }
}
