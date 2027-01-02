//! Shared host runtime state (`Host`), session aliases, failure tracking, and submodule
//! re-exports for pairing, credentials, lifecycle, and codec probing.

use anyhow::{Context, Result};
use butterpollo_config::config::Config;
use butterpollo_crypto::crypto::Identity;
use butterpollo_session::{
    session::Warnings,
    state::{App, Credentials, PairedState, ProfileFiles},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

mod auth;
mod codec_probe;
mod config_version;
mod desktop_sound;
#[cfg(windows)]
pub(crate) mod display_codec;
pub mod encoder_starts;
pub mod graphics_check;
mod library_file;
mod lifecycle;
pub(crate) mod loss_memory;
pub(crate) mod lost_connection;
pub(crate) mod pace_memory;
mod packed_probe;
mod pairing;
#[cfg(any(windows, test))]
mod pyrowave_cache;
mod pyrowave_gate;
mod rehearsal_note;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
pub(crate) use codec_probe::PackedProbe;
#[cfg(test)]
use codec_probe::{
    CODEC_RETRY_MIN, CodecRetry, PYROWAVE_AGAIN, PYROWAVE_WARNING, focus_summary, focus_verdict,
    pyrowave_pass, pyrowave_retry_delay,
};
use library_file::{load_library, normalize_library};
pub(crate) use lifecycle::drop_displays_then_audio;
pub(crate) use lifecycle::{AppIdentity, app_identity};
pub use lifecycle::{AppStop, RetainedDisplay, take_retained};
pub use packed_probe::packed_modes_allowed;
#[cfg(test)]
use packed_probe::{PACKED_SESSION_TRIES, packed_mode_names};
pub use pairing::{
    ONE_TIME_PIN_LIFETIME, ONE_TIME_PIN_SPENT, OneTimePin, OneTimePins, OtpMisses, PendingPin,
    PinEntry, apply_popup_outcome, dismiss_pairing_popup, maybe_show_pairing_popup,
    pairing_approved_notice, pairing_ended_notice, pairing_from_internet, pairing_notice,
    pairing_source,
};

use crate::web_sessions::{self, WebSession};

pub type Shared = Arc<Host>;

type FileStamp = (std::time::SystemTime, u64);

/// When a file was last written and its size; None while it is missing.
fn file_stamp(path: &std::path::Path) -> Option<FileStamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

pub type Launch = butterpollo_session::session::Launch<
    crate::display_session::StreamPreparation,
    butterpollo_win_io::audio_route::Route,
>;
pub type Session = butterpollo_session::session::Session<
    crate::display_session::StreamPreparation,
    butterpollo_win_io::audio_route::Route,
>;
pub type Sessions = butterpollo_session::session::Sessions<
    crate::display_session::StreamPreparation,
    butterpollo_win_io::audio_route::Route,
>;

pub struct Host {
    #[cfg(any(test, feature = "test-support"))]
    reconnect_fixture: std::sync::OnceLock<Arc<crate::stream::reconnect_harness::Fixture>>,
    /// How long End session and Close game wait for stand-in streams.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) teardown_wait: Mutex<Option<std::time::Duration>>,
    pub directory: PathBuf,
    pub config_path: PathBuf,
    /// Why the installed host left private networks closed, when the networks folder could not be locked.
    pub private_networks_error: Mutex<Option<String>>,
    pub paired_path: PathBuf,
    pub credentials_path: PathBuf,
    pub apps_path: PathBuf,
    pub aliases_path: PathBuf,
    pub aliases: Mutex<Value>,
    pub config: RwLock<Config>,
    /// The settings as they were when the host started, which some are only read from.
    pub started_config: Config,
    /// What [`Host::config_snapshot`] last handed out.
    config_snapshot: Mutex<Option<Arc<Config>>>,
    pub config_version: config_version::ConfigVersion,
    pub config_save: Mutex<()>,
    pub port_override: Option<u16>,
    /// Native protocol v1 Play UDP port (`base - 5`) once bound by its listener; `0` while unbound
    /// or while `rubylight_protocol::native_ports::ENABLED` is `false`.
    pub(crate) native_play_port: Arc<std::sync::atomic::AtomicU16>,
    pub identity: Identity,
    /// The web console's TLS certificate, separate from the pairing identity.
    pub console: butterpollo_crypto::crypto::ConsoleCertificate,
    pub paired: RwLock<PairedState>,
    /// Serializes timed renewal with resource cleanup, which can wait for
    /// a launch and must never do so holding the paired roster lock.
    pub access_cleanup: Mutex<()>,
    /// Serializes route-memory writes with resets; epochs fence old sessions.
    keyframe_loss_epochs: Mutex<HashMap<String, u64>>,
    /// Each client's last live audio choice per app, for its next session.
    pub audio_memory: butterpollo_media_policy::audio_dsp::Memory,
    pub credentials: RwLock<Option<Credentials>>,
    /// The credentials file as the sign-in was last read or written.
    credentials_stamp: Mutex<Option<FileStamp>>,
    pub app_document: RwLock<Value>,
    pub apps: RwLock<Vec<App>>,
    /// The app library file as the host last read or wrote it; see [`Host::reload_apps`].
    apps_stamp: Mutex<Option<FileStamp>>,
    legacy_cleanup_retry: lifecycle::LegacyCleanupRetry,
    /// Notifications consumed by the Play publisher. No network work on the notifying threads.
    pub page_changes: Arc<[std::sync::atomic::AtomicU64; 8]>,
    pub sessions: Mutex<Sessions>,
    pub controller_sessions: crate::controller_sessions::Pool,
    pub hardware_metrics: Mutex<Option<std::sync::mpsc::SyncSender<crate::telemetry::Request>>>,
    /// Active cert-bound SPAKE2 pairing ceremonies (`/access/v1/pake/*`).
    pub pake_sessions: Mutex<crate::pairing::pake::PakeStore>,
    /// Pairing requests waiting for a PIN in the console. A request with an
    /// empty `certificate` is a WebRTC device (see `webrtc::clients`).
    pub pins: Mutex<BTreeMap<String, PendingPin>>,
    /// Pairings approved from another paired device.
    pub approvals: Mutex<crate::pairing_approvals::Approvals>,
    /// Epoch bumped whenever WebRTC paired clients change.
    pub webrtc_clients_epoch: Arc<tokio::sync::watch::Sender<u64>>,
    /// The media transport of each WebRTC session between its signalling task and its stream.
    pub webrtc_links: crate::webrtc_bridge::WebRtcLinks,
    /// Shared network/port-mapping state for browser guests.
    pub guest_net: Arc<crate::webrtc_bridge::GuestNetworkState>,
    /// Installed WebRTC web-service implementation (`butterpollo_webrtc::WebRtcRuntime`).
    pub webrtc_service: Mutex<Option<Arc<dyn crate::webrtc_bridge::WebRtcWebService>>>,
    /// Paired devices joining another device's game as guests (`multiclient`).
    pub device_guests: crate::multiclient::DeviceGuests,
    /// Invites to play over the internet (`invites`).
    pub invites: crate::invites::HostInvites,
    pub otp: Mutex<OneTimePins>,
    pub web_sessions: Mutex<HashMap<String, WebSession>>,
    pub(crate) rotated_web_sessions: Mutex<HashMap<String, RotatedWebSession>>,
    pub stop: std::sync::atomic::AtomicBool,
    pub restart: std::sync::atomic::AtomicBool,
    stop_reason: Mutex<Option<&'static str>>,
    /// Wakes the maintenance loop (`runtime::maintain`) from an idle wait:
    /// [`Host::wake_maintenance`].
    maintain_wake: Arc<tokio::sync::Notify>,
    pub codecs: std::sync::atomic::AtomicU32,
    /// Why the last encoder check found no codec, while it finds none: a launch
    /// it refuses says this, not only that no encoder is ready.
    pub encoder_probe_error: Mutex<Option<String>>,
    /// The macroblocks per second the H.264, HEVC and AV1 encoders take (AMF throughput caps), 0 until probed.
    pub encoder_mb_rates: [std::sync::atomic::AtomicU64; 3],
    pub packed_modes: std::sync::atomic::AtomicU8,
    /// The NVIDIA image enhancements the GPU and driver reported with the
    /// NVIDIA component (`butterpollo_media_policy::nvidia_enhance` bits); 0 without
    /// it and on other GPUs.
    pub nvidia_enhancements: std::sync::atomic::AtomicU8,
    /// Whether the installed Rubylight virtual display driver advertises
    /// `CAP_HARDWARE_CURSOR` (probed on startup and refreshed when virtual displays open).
    pub vdisplay_hardware_cursor: std::sync::atomic::AtomicBool,
    /// Whether that driver makes a display with a second size (`CAP_ADD_PAIR`), for a
    /// foldable's two screens. Probed with the cursor.
    pub vdisplay_second_size: std::sync::atomic::AtomicBool,
    /// Whether streams are offered error correction in GF(2^16). Only the LG app ever asked for it,
    /// and its 32-bit chips have no fast path for it: four lost packets made a picture late. So
    /// only tests switch it on, until its code goes.
    pub offers_gf16: std::sync::atomic::AtomicBool,
    /// Why the startup check found an enhancement unavailable, per
    /// enhancement, for the console; empty in other builds.
    pub nvidia_enhancement_errors: Mutex<Vec<(&'static str, String)>>,
    /// A save narrowing `packed_modes` and a probe publishing them, one at a
    /// time: a probe's result is narrowed to the settings saved by then.
    packed_publish: Mutex<()>,
    /// The packed 4:4:4 modes a save newly allowed, or a probe a stream
    /// stopped left, or one that needed a signed-in user's session left,
    /// which wait to be probed.
    packed_probe_pending: std::sync::atomic::AtomicU8,
    /// Settings saves may check only these modes while a disconnected game is open.
    packed_requested: std::sync::atomic::AtomicU8,
    /// Probes in a row that found the signed-in user's session not ready.
    packed_session_waits: std::sync::atomic::AtomicU8,
    /// Failed GPU checks have a shorter budget than sign-in waits.
    packed_failures: std::sync::atomic::AtomicU8,
    /// Packed 4:4:4 modes whose codec the startup probe did not find, warned
    /// about once each.
    packed_codec_missing: std::sync::atomic::AtomicU8,
    /// When a PyroWave probe that failed runs again.
    pyrowave_gate: pyrowave_gate::Gate,
    /// A thread is probing PyroWave again (`codec_probe`).
    pyrowave_retrying: std::sync::atomic::AtomicBool,
    /// PyroWave probes whose worker crashed since the host started.
    pyrowave_crashes: std::sync::atomic::AtomicU32,
    /// A thread waits to probe them again, or probes them.
    packed_reprobing: std::sync::atomic::AtomicBool,
    /// One optional child probe at a time: packed 4:4:4 at startup or after
    /// a save, and PyroWave probed again.
    optional_probe: Mutex<()>,
    #[cfg(windows)]
    display_codecs: display_codec::DisplayCodecs,
    /// The encoder focus check per codec and bit depth, indexed by
    /// [`butterpollo_media_policy::encoder_focus::support_index`].
    focus_support: Mutex<[butterpollo_media_policy::encoder_focus::Support; 5]>,
    pub probing_codecs: std::sync::atomic::AtomicBool,
    codec_probe_requested: std::sync::atomic::AtomicBool,
    /// True once the startup probe has published its standard codecs, or
    /// found none. Later probes never hold requests back.
    pub startup_codecs: tokio::sync::watch::Sender<bool>,
    /// True once the startup pass has also probed the packed 4:4:4 modes (or left them to a
    /// later probe), so `packed_modes` is what the host knows. Only `/serverinfo`, which
    /// offers the mask to clients, waits for it; a launch needs the standard codecs alone.
    pub startup_packed: tokio::sync::watch::Sender<bool>,
    pub warnings: Warnings,
    pub current_app: Mutex<Option<crate::process::RunningApp>>,
    pub launch_transition: Mutex<()>,
    /// A legacy Quit retry must notice even a whole launch between two lock attempts.
    pub launch_epoch: std::sync::atomic::AtomicU64,
    /// Monotonic counter bumped whenever the host's graphical login loses the active seat.
    pub session_switches: Arc<std::sync::atomic::AtomicU64>,
    /// The launch holding `launch_transition`: its device and what stops its preparation
    /// commands (`Host::stop_launch`). Taken only to read or signal, never across a wait.
    pub(crate) launch_cancel: Mutex<
        Option<(
            String,
            Arc<butterpollo_win_io::process::CommandCancellation>,
        )>,
    >,
    /// Sleep PC tokens and the suspend backend.
    pub power: crate::power_action::PowerActions,
    /// Each paired client's `GET /bandwidth-probe` cooldown and budget.
    pub bandwidth_probes: Mutex<butterpollo_media_policy::bandwidth_probe::Limiter>,
    pub(crate) auto_rate: crate::auto_rate::Checks,
    /// `/pyrowave-bandwidth-probe`'s cooldown and budget per client.
    pub pyrowave_probes: Mutex<butterpollo_media_policy::bandwidth_probe::Limiter>,
    /// File transfer uploads and downloads, all paced together.
    pub file_transfers: crate::file_transfers::Transfers,
    /// The USB devices clients forward to this host.
    pub usb: crate::usb_forward::UsbForwarding,
    pub usb_setup: crate::usb_setup::UsbSetup,
    /// Stream DVR's running replay buffer and the clips folder's disk lock.
    pub dvr: crate::dvr_store::DvrStore,
    /// The session state machine and its journal.
    pub session: Mutex<crate::session_control::Control>,
    /// The game Quick Suspend paused, if any (`quick_suspend`).
    pub quick_suspend: crate::quick_suspend::Tracker,
    /// The launch with a curtain, if any (`launch_curtain`).
    pub curtain: crate::launch_curtain::Tracker,
    /// The stream menu's switch for generated frames (`frame_generation`).
    pub frame_generation: crate::frame_generation::Switch,
    /// Physical monitor privacy curtain (`privacy_curtain_mode`).
    pub privacy_curtain: crate::privacy_curtain::PrivacyCurtain,
    /// Ended streams for the console's Sessions page, saved in the profile directory.
    pub session_history: crate::session_history::History,
    pub timing_reports: crate::timing_report::Reports,
    /// What the console suggests from ended streams (`stream_tips`).
    pub stream_tips: crate::stream_tips::StreamTips,
    /// The graphics card check somebody started under Help, and its report.
    pub graphics_check: graphics_check::Check,
    pub confirmations: Mutex<butterpollo_session::remote::Confirmations>,
    pub app_audio: Mutex<Option<Arc<butterpollo_win_io::audio_route::Route>>>,
    /// When the current `app_audio` route first became idle (`strong_count == 1`),
    /// so `reap_idle_audio` honors `dd_config_revert_delay` across rapid reconnects.
    pub(crate) app_audio_idle_since: Mutex<
        Option<(
            std::sync::Weak<butterpollo_win_io::audio_route::Route>,
            Instant,
        )>,
    >,
    /// Who uses the PC, and what still plays, on an idle `app_audio` route after a disconnect.
    pub(crate) desktop_sound: Mutex<desktop_sound::DesktopSound>,
    /// Until when a device that was told to try its launch again in a few seconds may do so
    /// ([`crate::launch::still_closing`]).
    pub(crate) retry_until: Mutex<Option<Instant>>,
    /// Each client's game display, kept between its streams while the app runs.
    pub app_display: Mutex<BTreeMap<String, RetainedDisplay>>,
    /// Watches the PC while a display waits for a device whose connection was lost.
    pub(crate) lost_connections: lost_connection::LostConnections,
    /// Active primary streams eligible for live monitor switching, keyed by launch ID.
    pub monitor_targets: Mutex<HashMap<String, std::sync::Weak<crate::display_session::Ready>>>,
    /// Shared live monitor-override slots keyed by capture switch scope.
    pub monitor_overrides:
        Mutex<HashMap<String, std::sync::Weak<crate::display_session::MonitorOverride>>>,
    pub monitors: Mutex<BTreeMap<String, Arc<butterpollo_win_display::display::Retained>>>,
    /// The remote monitors still being made, outside the `monitors` lock.
    pub monitors_creating: crate::remote_display::Creating,
    pub(crate) monitors_ending: crate::remote_display::Ending,
    pub updates: Mutex<Value>,
    pub metadata: Mutex<Option<(Instant, Value)>>,
    /// The `User-Agent` of each paired device's latest `/serverinfo`, by
    /// device UUID, for the console's client warnings. Not saved.
    pub client_agents: Mutex<BTreeMap<String, String>>,
    /// Why each paired device's latest stream failed, by device UUID, for its
    /// `/serverinfo` (`RustHostLastFailure`). Its next launch clears it. Not saved.
    pub last_failures: Mutex<BTreeMap<String, LastFailure>>,
    /// The encoder family selected by the current probe's first 4:2:0 mode.
    pub probed_encoder: Mutex<&'static str>,
    /// Whether the encoder's rehearsal runs, for its note on disk.
    pub rehearsal_note: rehearsal_note::RehearsalNote,
    /// Encoder starts under way, and what an earlier host died of in one.
    pub encoder_starts: Arc<encoder_starts::EncoderStarts>,
    /// Which devices come back by themselves after a Windows session switch, and to whom.
    pub session_return: crate::session_return::Returns,
    /// Intentional "Switch user" to Windows' sign-in screen.
    pub user_switch: crate::user_switch::UserSwitch,
    /// Set when startup recovery ran before a Windows user signed in and saw a stashed
    /// session journal; cleared once `runtime` retries recovery after an account signs in.
    pub pending_session_recovery: std::sync::atomic::AtomicBool,
    /// Why each codec the last probe pass did not advertise is missing.
    pub codec_missing: Mutex<Vec<butterpollo_media_policy::codec_support::Unavailable>>,
    /// Whether the graphics cards the streams run on still answer.
    pub cards: crate::stall_watch::Cards,
    /// Which session changed Radeon settings, and when they go back.
    pub radeon: crate::radeon_session::Radeon,
    /// Which session changed keys in games' settings files, and when they go back.
    pub game_files: crate::game_files::GameFiles,
    /// The Radeon profile applied for the owner's game and a launcher prompt, for the session.
    pub notes: crate::session_notes::SessionNotes,
    /// The Steam account to put back after a device played with its own.
    pub steam_account: crate::steam_account::Keeper,
    pub moves: crate::continue_here::Moves,
    /// Wake-on-LAN readiness, the console's fix and sleep after idle.
    pub wake: crate::wake::Wake,
    /// The `webhooks` setting's deliveries and each hook's last status.
    pub webhooks: crate::webhooks::Webhooks,
    /// Host lifecycle events ring, command hooks (`hooks.json`), and launch holds.
    pub hooks: Arc<crate::hooks::Hooks>,
    /// Nucleus Co-op: its install, the co-op entries and the session it runs.
    pub nucleus: crate::nucleus::Registry,
    /// The NVIDIA component's download, removal and last failure.
    pub nvidia_component: crate::nvidia_component::NvidiaComponent,
    /// The virtual gamepad driver, looked after while it doesn't work.
    #[cfg(windows)]
    pub gamepad_driver: crate::gamepad_driver::Driver,
    pub assets: PathBuf,
    /// Persistent Host Hub Sync store (`hub-sync.json`) and lazy SHA-256 cover cache.
    pub hub: Arc<crate::hub_store::HubStore>,
    /// A complete bridge lifetime between two approval checks still ends the local turn.
    pub(crate) mcp_installations: std::sync::atomic::AtomicU64,
    /// Separate, explicitly configured Work permissions. Pairing alone grants none.
    pub work_access: butterpollo_session::workstation::access::AccessStore,
    /// Installed only by an isolated provider. Normal game sessions never set this.
    pub workspaces: WorkSlot<butterpollo_session::workstation::catalog::Endpoint>,
    /// Published last, after verified isolation, recovery and listener setup.
    pub work_runtime: WorkSlot<crate::workstation::WorkstationRuntime>,
    pub(crate) work_setup: crate::workstation::services::Setup,
    /// Separate from workspace sync. A background game needs verified
    /// game-only media and controller routes on the isolated provider.
    pub background_games: WorkSlot<dyn crate::workstation::games::BackgroundGames>,
    /// Couch Party Audio coordinator: per-stream voice slots, mix controls, and PC speaker mirror.
    pub party_audio: Arc<crate::stream::party_audio::PartyHub>,
}

/// A device's latest stream failure, and since when it counts.
pub struct LastFailure {
    since: Instant,
    reason: Option<String>,
}

/// Recently rotated web refresh token kept briefly so concurrent tab refreshes
/// receive the newly issued tokens instead of signing the user out.
pub(crate) struct RotatedWebSession {
    pub rotated_at: Instant,
    pub access: String,
    pub refresh: String,
    pub csrf: String,
    pub refresh_deadline: u64,
    pub access_hash: String,
}

impl Host {
    /// Record that the host's graphical login became inactive or switched to another user.
    pub fn note_session_switch(&self) {
        self.session_switches
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// Bound native protocol v1 Play UDP port (`base - 5`), or `None` while the gate is off or no
    /// listener has successfully bound it.
    pub fn native_play_port(&self) -> Option<u16> {
        std::num::NonZeroU16::new(
            self.native_play_port
                .load(std::sync::atomic::Ordering::Acquire),
        )
        .map(std::num::NonZeroU16::get)
    }

    /// The configured Play accept thread owns this value from readiness through exit.
    /// The router loop's notification retains a permit even during a renewal.
    pub fn record_native_play_bind(&self, port: u16) {
        use std::sync::atomic::Ordering;
        if self.native_play_port.swap(port, Ordering::AcqRel) != port {
            tracing::info!(port, "Native Play UDP listener bound");
            self.guest_net.notify_mapping_changed();
        }
    }

    /// An older accept thread can unwind after a replacement has already started.
    pub fn withdraw_native_play_bind(&self, port: u16) {
        use std::sync::atomic::Ordering;
        if self
            .native_play_port
            .compare_exchange(port, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.guest_net.notify_mapping_changed();
        }
    }

    pub fn page_changed(&self, resource: u16) {
        if let Some(slot) = self.page_changes.get(usize::from(resource)) {
            slot.fetch_add(1, std::sync::atomic::Ordering::Release);
        }
    }

    pub fn page_revisions(&self) -> [u64; 8] {
        use rubylight_protocol::native::record::resource;
        let mut revisions = self
            .page_changes
            .each_ref()
            .map(|n| n.load(std::sync::atomic::Ordering::Acquire));
        let (version, changes) = self.device_guests.revision();
        revisions[resource::GUESTS as usize] = revisions[resource::GUESTS as usize]
            .wrapping_add(version)
            .wrapping_add(changes);
        // A reconnect fixture supplies its own monitor list and calls page_changed
        // when that list changes. Physical monitor notifications belong to the desktop.
        #[cfg(any(test, feature = "test-support"))]
        if self.reconnect_fixture().is_some() {
            return revisions;
        }
        revisions[resource::DISPLAYS as usize] = revisions[resource::DISPLAYS as usize]
            .wrapping_add(butterpollo_win_io::tray::display_changes());
        revisions
    }

    pub(crate) fn work_interrupted(&self) -> bool {
        self.work_access.disconnect_pending()
    }

    /// The configuration as it is now, shared: the same `Arc` while it is unchanged, so
    /// a `/serverinfo` request, which every client polls and which keeps it across
    /// awaits, compares the settings rather than copying them.
    pub fn config_snapshot(&self) -> Arc<Config> {
        let config = self.config.read().unwrap();
        let mut snapshot = self.config_snapshot.lock().unwrap();
        if let Some(kept) = snapshot
            .as_ref()
            .filter(|kept| kept.values == config.values)
        {
            return kept.clone();
        }
        let fresh = Arc::new(config.clone());
        *snapshot = Some(fresh.clone());
        fresh
    }

    /// Ends the maintenance loop's idle wait, for work that cannot wait for its next
    /// timer: the host stops, an update is queued, an app starts. A launch or a stream
    /// that starts wakes it by itself ([`Sessions::with_waker`]).
    pub fn wake_maintenance(&self) {
        self.maintain_wake.notify_one();
    }

    /// Whether Windows Work is active, starting, detached, running startup
    /// measurement/configuration, or waiting on pending recovery cleanup.
    pub fn workstation_busy(&self) -> bool {
        self.work_setup.is_busy()
            || crate::workstation::services::cleanup_pending_at(&self.directory)
            || self
                .work_runtime
                .get()
                .is_some_and(|runtime| runtime.is_busy())
    }

    /// Live check for the media socket. Never reopen the recovery journal
    /// here. The idle worker checks it before offering a test.
    pub(crate) fn workstation_in_use(&self) -> bool {
        self.work_setup.is_busy()
            || !self
                .work_runtime
                .0
                .try_read()
                .is_ok_and(|slot| slot.as_ref().is_none_or(|runtime| !runtime.is_busy()))
    }

    pub(crate) fn workstation_busy_with_admission_held(&self) -> bool {
        self.work_setup.is_busy()
            || crate::workstation::services::cleanup_pending_at(&self.directory)
            || self
                .work_runtime
                .get()
                .is_some_and(|runtime| runtime.is_busy_with_admission_held())
    }

    /// Probe whether the installed Rubylight virtual display driver advertises
    /// `CAP_HARDWARE_CURSOR` and publish the result for protocol offers.
    #[cfg(any(test, feature = "test-support"))]
    pub fn reconnect_fixture(&self) -> Option<&Arc<crate::stream::reconnect_harness::Fixture>> {
        self.reconnect_fixture.get()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_reconnect_fixture(&self, fixture: Arc<crate::stream::reconnect_harness::Fixture>) {
        assert!(
            self.reconnect_fixture.set(fixture).is_ok(),
            "reconnect_fixture already set on host"
        );
    }

    /// As while the console sets up Work.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_work_busy_for_test(&self, busy: bool) {
        self.work_setup.set_busy_for_test(busy);
    }

    /// Asks the installed virtual display driver again what it can do.
    pub fn refresh_vdisplay_capabilities(&self) {
        #[cfg(any(test, feature = "test-support"))]
        if self.reconnect_fixture().is_some() {
            return;
        }
        let supported =
            butterpollo_win_display::display::rubylight_vdd::hardware_cursor_supported();
        self.vdisplay_hardware_cursor
            .store(supported, std::sync::atomic::Ordering::Release);
        self.vdisplay_second_size.store(
            butterpollo_win_display::display::rubylight_vdd::second_size_supported(),
            std::sync::atomic::Ordering::Release,
        );
    }

    /// What [`Host::wake_maintenance`] notifies.
    pub(crate) fn maintain_wake(&self) -> &Arc<tokio::sync::Notify> {
        &self.maintain_wake
    }

    /// Notifies WebRTC signalling connections and streams when paired clients change.
    pub fn notify_webrtc_clients_changed(&self) {
        // Granting or revoking Host control also changes who manages the guest list.
        self.device_guests.changed();
        self.webrtc_clients_epoch
            .send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn webrtc_service(&self) -> Option<Arc<dyn crate::webrtc_bridge::WebRtcWebService>> {
        self.webrtc_service
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn get_or_init_webrtc_service(
        &self,
        init: impl FnOnce() -> Arc<dyn crate::webrtc_bridge::WebRtcWebService>,
    ) -> Arc<dyn crate::webrtc_bridge::WebRtcWebService> {
        let mut guard = self
            .webrtc_service
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.get_or_insert_with(init).clone()
    }

    /// Records the first reason the host was asked to stop so the exit log names it.
    pub fn note_stop_reason(&self, reason: &'static str) {
        let mut guard = self
            .stop_reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.get_or_insert(reason);
    }

    /// The first stop reason recorded, if any.
    pub fn stop_reason(&self) -> Option<&'static str> {
        *self
            .stop_reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Asks the host to stop (and optionally restart) for `reason` and wakes the
    /// maintenance loop.
    pub fn request_stop(&self, reason: &'static str, restart: bool) {
        self.note_stop_reason(reason);
        if restart {
            self.restart
                .store(true, std::sync::atomic::Ordering::Release);
        }
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.wake_maintenance();
    }

    /// Keeps a failed session's reason for its device's `/serverinfo`, unless
    /// the device launched again after that session started: an old stream's
    /// late teardown does not describe the new one.
    pub fn record_failure(&self, s: &Session) {
        let Some(reason) = s.failure() else { return };
        let mut failures = self
            .last_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if failures
            .get(&s.launch.client.uuid)
            .is_some_and(|last| last.since > s.started)
        {
            return;
        }
        failures.insert(
            s.launch.client.uuid.clone(),
            LastFailure {
                since: s.started,
                reason: Some(reason),
            },
        );
    }

    /// Keeps why a launch of device `uuid` was refused, for its `/serverinfo`.
    pub fn record_launch_failure(&self, uuid: &str, reason: &str) {
        self.last_failures.lock().unwrap().insert(
            uuid.to_owned(),
            LastFailure {
                since: Instant::now(),
                reason: Some(butterpollo_session::session::failure_text(reason)),
            },
        );
    }

    /// A new launch of device `uuid`: its last failure no longer describes it.
    pub fn clear_failure(&self, uuid: &str) {
        self.last_failures.lock().unwrap().insert(
            uuid.to_owned(),
            LastFailure {
                since: Instant::now(),
                reason: None,
            },
        );
    }

    /// Why device `uuid`'s latest stream failed, if it did.
    pub fn last_failure(&self, uuid: &str) -> Option<String> {
        self.last_failures
            .lock()
            .unwrap()
            .get(uuid)
            .and_then(|last| last.reason.clone())
    }

    /// The running app, or None while another thread holds it. A stream or
    /// input thread skips its once-a-second look instead of waiting: housekeeping
    /// and launches hold the app, and on a PC busy loading a game a thread
    /// holding it can wait for the CPU. A poisoned lock panics, as
    /// `lock().unwrap()` does.
    pub fn try_current_app(
        &self,
    ) -> Option<std::sync::MutexGuard<'_, Option<crate::process::RunningApp>>> {
        match self.current_app.try_lock() {
            Ok(current) => Some(current),
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(std::sync::TryLockError::Poisoned(error)) => {
                panic!("the running app's lock is poisoned: {error}")
            }
        }
    }
}

#[cfg(test)]
mod tests;

/// Removal withdraws discovery immediately. Existing calls keep their original
/// instance until they exit. No provider work happens under the slot lock.
pub struct WorkSlot<T: ?Sized>(RwLock<Option<Arc<T>>>);
impl<T: ?Sized> Default for WorkSlot<T> {
    fn default() -> Self {
        Self(RwLock::new(None))
    }
}
impl<T: ?Sized> WorkSlot<T> {
    pub fn get(&self) -> Option<Arc<T>> {
        self.0.read().ok()?.clone()
    }
    pub fn set(&self, value: impl Into<Arc<T>>) -> std::result::Result<(), Arc<T>> {
        let value = value.into();
        let mut slot = self.0.write().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return Err(value);
        }
        *slot = Some(value);
        Ok(())
    }
    pub(crate) fn take(&self) -> Option<Arc<T>> {
        self.0.write().unwrap_or_else(|e| e.into_inner()).take()
    }
}
