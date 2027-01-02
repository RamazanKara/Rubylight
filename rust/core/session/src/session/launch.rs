//! Launches: a prepared stream waiting for its client's RTSP handshake.
use super::{Role, Warnings, session_return::Returned};
use crate::state::Client;
use anyhow::{Result, bail};
use std::{
    net::IpAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

/// A platform preparation that can be borrowed or moved into its stream.
pub trait Preparation<T>: Send {
    fn prepared(&self) -> &T;
    fn into_prepared(self: Box<Self>) -> T;
}

/// A prepared audio route shared with the app and its stream.
pub trait AudioPreparation<T>: Send + Sync {
    fn route(&self) -> Arc<T>;
}

/// How a session's media reaches the client. GameStream is Moonlight's RTSP, RTP and ENet;
/// WebRTC is the signalling server's session (see `webrtc::session` in the host).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transport {
    #[default]
    GameStream,
    Native,
    WebRtc,
}

pub struct Launch<P = (), A = ()> {
    pub warnings: Arc<Warnings>,
    pub id: String,
    pub client: Client,
    pub peer: IpAddr,
    pub app_id: u32,
    /// Fixed before publishing the launch so live configuration edits cannot change isolation.
    pub background: Option<bool>,
    pub key: [u8; 16],
    pub key_id: u32,
    pub ping: String,
    pub connect_data: u32,
    pub role: Role,
    pub created: Instant,
    pub rtsp_encrypted: bool,
    pub rtsp_counter: Arc<AtomicU32>,
    pub rtsp_received: Arc<std::sync::Mutex<butterpollo_media_policy::packet::ReplayWindow>>,
    /// The platform host owns launch preparation. Keeping it on the launch
    /// gives expired, rejected and disconnected requests the same RAII teardown.
    pub preparation: Arc<std::sync::Mutex<Option<Box<dyn Preparation<P>>>>>,
    /// The frame-limiter policy resolved for this session's display preparation, retained
    /// across the preparation handoff so deferred sign-in updates compute per-session warnings.
    pub limiter_policy: Arc<std::sync::Mutex<Option<butterpollo_media_policy::framegen::Policy>>>,
    pub vrr_requested: bool,
    pub host_audio: bool,
    /// Even pixel dimensions from the launch, retained for the RTSP offer after preparation.
    pub requested_size: Option<(u32, u32)>,
    pub requested_rate: u32,
    pub options: LaunchOptions,
    /// Host-owned privacy guard between application launch and capture.
    /// Pending launch expiry or rejection must drop it even without RTSP.
    pub curtain: Arc<std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>>,
    pub audio_preparation: Arc<std::sync::Mutex<Option<Box<dyn AudioPreparation<A>>>>>,
    /// While the host still prepares the launch (displays, audio, the app's
    /// own commands, which can take minutes), it does not expire: the client
    /// connects only after the launch reply.
    pub preparing: Arc<AtomicBool>,
    pub transport: Transport,
    /// The DESCRIBE answer offered client roaming (`crate::roaming::SDP_ATTRIBUTE`).
    pub roaming_offered: Arc<AtomicBool>,
    /// Until when an RTSP handshake holds this launch past its 30 s
    /// ([`Sessions::claim`]); `None` until its first RTSP request.
    pub claimed_until: Option<Instant>,
    /// The Nucleus Co-op session and slot this launch streams, fixed when the
    /// host admits it; `None` for every other launch.
    pub nucleus: Option<Seat>,
    /// The game runs in a Windows session of its own. The adapter that opened
    /// it carries the whole stream: the host never captures the PC's desktop,
    /// plays its sound or sends input to it for this launch.
    pub isolated: bool,
    /// What the launch holds for the host (a co-op launch's slot), given back
    /// when its last copy is dropped: an expired, replaced or failed launch
    /// at once, a started one with its stream's session. RTSP's snapshots
    /// never keep it.
    pub held: Option<Arc<dyn std::any::Any + Send + Sync>>,
    /// Where the time to this launch's first picture goes, for the host's log.
    pub timeline: Arc<butterpollo_media_policy::launch_timeline::Timeline>,
}
/// One player's place in a Nucleus Co-op session (see `crate::nucleus::coop`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seat {
    pub session: u32,
    pub slot: usize,
}
// Launch clones share the slots; the platform preparations need not be Clone.
impl<P, A> Clone for Launch<P, A> {
    fn clone(&self) -> Self {
        Self {
            warnings: self.warnings.clone(),
            id: self.id.clone(),
            client: self.client.clone(),
            peer: self.peer,
            app_id: self.app_id,
            background: self.background,
            key: self.key,
            key_id: self.key_id,
            ping: self.ping.clone(),
            connect_data: self.connect_data,
            role: self.role,
            created: self.created,
            rtsp_encrypted: self.rtsp_encrypted,
            rtsp_counter: self.rtsp_counter.clone(),
            rtsp_received: self.rtsp_received.clone(),
            preparation: self.preparation.clone(),
            limiter_policy: self.limiter_policy.clone(),
            vrr_requested: self.vrr_requested,
            host_audio: self.host_audio,
            requested_size: self.requested_size,
            requested_rate: self.requested_rate,
            options: self.options.clone(),
            curtain: self.curtain.clone(),
            audio_preparation: self.audio_preparation.clone(),
            preparing: self.preparing.clone(),
            transport: self.transport,
            roaming_offered: self.roaming_offered.clone(),
            claimed_until: self.claimed_until,
            nucleus: self.nucleus,
            isolated: self.isolated,
            held: self.held.clone(),
            timeline: self.timeline.clone(),
        }
    }
}
/// The choices that can be retained when a paused game gives up its display.
/// Keep invalid choices until the step that reports or ignores them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DisplayRequest {
    pub host: Option<Result<butterpollo_media_policy::display_policy::HostDisplay, String>>,
    pub virtual_display: Option<bool>,
    pub monitor: Option<String>,
    pub unique_id: Option<String>,
    pub scale: Option<butterpollo_media_policy::display_policy::DisplayScale>,
    pub render_scale: Option<i64>,
    pub screen_change: Option<bool>,
    pub other_screen: Option<(u16, u16)>,
    pub calibration: Option<butterpollo_media_policy::hdr_calibration::HdrCalibrationVolume>,
}

/// Opt-ins carried from admission to the control and media channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaunchExtensions {
    pub fec: butterpollo_media_policy::extensions::LaunchFec,
    pub party_audio: bool,
    pub motion_cover: bool,
    pub running_game: bool,
    pub input_repeat: bool,
    pub clipboard_sync: bool,
    pub launch_curtain: bool,
    /// The client also draws how far Steam is with an update.
    pub launch_curtain_progress: bool,
    pub access_notice: bool,
    pub guests_changed: bool,
    pub session_switch: bool,
    pub ltr_ack: bool,
}

/// Facts set by admission and choices held through the lifetime of a stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchOptions {
    pub display: DisplayRequest,
    /// Whether this client can play a private background game.
    pub nightjar: bool,
    pub extensions: LaunchExtensions,
    pub usb_start: Option<String>,
    pub gamepad: Option<&'static str>,
    pub mic_only: bool,
    pub speakers_only: bool,
    pub audio: butterpollo_media_policy::audio_dsp::LaunchChoices,
    pub surround_audio_info: Option<u32>,
    pub surround_params: Option<String>,
    pub hdr: Option<bool>,
    pub hdr_dynamic: butterpollo_media_policy::extensions::LaunchSwitch,
    pub enhancements: butterpollo_media_policy::nvidia_enhance::LaunchChoices,
    pub guest: Option<u32>,
    pub guest_room: bool,
    pub guest_room_output: Option<String>,
    pub returned: Option<Returned>,
    pub resumes_game: bool,
    pub browser_on_this_pc: bool,
    pub confirm_replace: Option<bool>,
    pub rate_change: butterpollo_media_policy::extensions::LaunchSwitch,
}

/// Set on a WebRTC launch that opens this PC directly to browser guests with no local tab stream.
/// Set only by the host; stripped from client query parameters.
pub const GUEST_ROOM_OPTION: &str = "rlGuestRoom";
/// Optional physical display name/ID chosen for a guest room stream.
/// Set only by the host; stripped from client query parameters.
pub const GUEST_ROOM_OUTPUT_OPTION: &str = "rlGuestRoomOutput";

/// The account a device came back for by itself after a Windows session switch, empty when nobody
/// was signed in ([`Launch::returned`]). Set only by the host; stripped from client query parameters.
pub const RETURNED_FOR_OPTION: &str = "rlReturnedFor";

impl<P, A> Launch<P, A> {
    /// Whether the client wants to hear of a Windows session switch (`rlSessionSwitch=1`).
    pub fn asks_about_session_switch(&self) -> bool {
        self.options.extensions.session_switch
    }
    /// Whom the device came back for by itself; `None` for a launch somebody pressed.
    pub fn returned(&self) -> Option<Returned> {
        self.options.returned.clone()
    }
    pub fn set_returned(&mut self, returned: Returned) {
        self.options.returned = Some(returned);
    }
    /// Its game runs beside the host's own app and the PC's desktop, in a
    /// co-op instance or a Windows session of its own. It neither ends the
    /// host's streams nor ends with them.
    pub fn runs_apart(&self) -> bool {
        self.nucleus.is_some() || self.isolated
    }
    /// Whether this launch is a PC-owned browser guest room (`rlGuestRoom=1`): streams a physical
    /// display directly to browser guests without a local browser-tab receiver or display changes.
    pub fn is_guest_room(&self) -> bool {
        self.role == Role::Stream && self.transport == Transport::WebRtc && self.options.guest_room
    }
    /// The physical display override chosen when opening a browser guest room, if any.
    pub fn guest_room_output(&self) -> Option<&str> {
        self.is_guest_room()
            .then(|| {
                self.options
                    .guest_room_output
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .flatten()
    }
    /// Whether a 10-bit format negotiated by RTSP is 10-bit SDR. The protocol
    /// has no flag for it, so a client says so with `hdrMode=0` on /launch or
    /// /resume. Without `hdrMode` the format stays HDR, as older and
    /// third-party clients expect.
    pub fn ten_bit_sdr_requested(&self) -> bool {
        self.options.hdr == Some(false)
    }
    /// A session that only carries the device's microphone (`rlMicOnly=1`,
    /// [`crate::mic::ONLY_OPTION`]): input-only, without input or sound.
    pub fn mic_only(&self) -> bool {
        self.role == Role::InputOnly && self.options.mic_only
    }
    /// Receive the PC's sound without a display, microphone, app or input.
    pub fn speakers_only(&self) -> bool {
        self.role == Role::InputOnly && self.options.speakers_only
    }
    /// Neither direction of a sound-only session takes ownership of remote input.
    pub fn sound_only(&self) -> bool {
        self.mic_only() || self.speakers_only()
    }
    /// RTSP may wait for network input after authorization. Its identity
    /// snapshot must not keep a canceled launch's display, limiter or audio
    /// route alive while a replacement launch prepares new resources.
    pub(super) fn rtsp_snapshot(&self) -> Self {
        let mut snapshot = self.clone();
        snapshot.preparation = Default::default();
        snapshot.curtain = Default::default();
        snapshot.audio_preparation = Default::default();
        snapshot.held = None;
        snapshot
    }
    /// Still waiting for its client: being prepared, or able to take its
    /// client's RTSP requests ([`Launch::claimable`]).
    pub fn live(&self) -> bool {
        self.preparing.load(Ordering::Acquire) || self.claimable().is_ok()
    }
    /// Whether RTSP may use this launch now: only once the host has prepared
    /// it and sent the reply (the client connects only then), and only within
    /// [`LAUNCH_WAIT`] of that, or while a claimed handshake's lease runs,
    /// never past [`CLAIM_LIMIT`].
    pub(super) fn claimable(&self) -> Result<()> {
        if self.client.access_ended() {
            bail!("Access ended.");
        }
        if self.preparing.load(Ordering::Acquire) {
            bail!("the launch is still being prepared; the device connects after its reply");
        }
        let age = self.created.elapsed();
        let leased = self
            .claimed_until
            .is_some_and(|until| Instant::now() < until && age < CLAIM_LIMIT);
        if age >= LAUNCH_WAIT && !leased {
            bail!(
                "the launch expired: the device did not finish its RTSP handshake within {} s",
                age.as_secs()
            );
        }
        Ok(())
    }
}
/// How long a prepared launch waits for its client's first RTSP request.
pub const LAUNCH_WAIT: Duration = Duration::from_secs(30);
/// How long each RTSP request on a claimed launch keeps it waiting for the next.
pub const RTSP_LEASE: Duration = Duration::from_secs(10);
/// The longest a claimed launch waits for PLAY, counted from its reply.
pub const CLAIM_LIMIT: Duration = Duration::from_secs(60);
impl<P, A> Launch<P, A> {
    /// A stream of the host's session: not Nucleus Co-op's or a background one, which stream a
    /// game window of their own, and not an Input-only or Remote Monitor session.
    pub fn plain_stream(&self) -> bool {
        self.role == Role::Stream && !self.runs_apart() && self.background != Some(true)
    }
    /// The guest id this launch streams as, when it joined another device's game as a guest
    /// ([`crate::multiclient`]). The host sets it; it removes the option from every request.
    pub fn guest(&self) -> Option<u32> {
        self.options.guest
    }
    /// The lease an RTSP request at `now` gives this launch.
    pub(super) fn lease(&self, now: Instant) -> Instant {
        (now + RTSP_LEASE).min(self.created + CLAIM_LIMIT)
    }
}
