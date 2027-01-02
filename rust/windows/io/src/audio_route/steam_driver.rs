//! Steam Streaming Speakers INF driver installation, warm-up, and default-restore state machine.

use super::{
    ACTIVE, PLAYBACK_SETUP,
    journal::{self, pending},
    policy::{
        Endpoint, Policy, all_endpoints, defaults, defaults_for, disabled_endpoints, endpoints,
        endpoints_for,
    },
    snapshot::{PreDisplayDefaults, desired_capture_only, prefer_pre_display, snapshot_defaults},
};
use anyhow::{Context, Result, ensure};
use butterpollo_config::config::Config;
use butterpollo_session::workstation::supervisor::{
    SOUND_SETTLE_MAX, SOUND_SETTLE_POLL, SOUND_STILL, SoundSettle, wait_until_sound_still,
};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_Get_DevNode_PropertyW, CR_SUCCESS, DICD_GENERATE_ID, DIF_REGISTERDEVICE,
                DIF_REMOVE, DIIRFLAG_FORCE_INF, DiInstallDriverW, GUID_DEVCLASS_MEDIA, HDEVINFO,
                SP_DEVINFO_DATA, SPDRP_HARDWAREID, SetupDiCallClassInstaller,
                SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW,
                SetupDiDestroyDeviceInfoList, SetupDiGetDeviceInstanceIdW,
                SetupDiSetDeviceRegistryPropertyW,
            },
            Properties::{
                DEVPKEY_Device_FirstInstallDate, DEVPKEY_Device_InstallDate, DEVPROP_TYPE_FILETIME,
                DEVPROPTYPE,
            },
        },
        Foundation::{DEVPROPKEY, S_OK},
        Media::Audio::{
            AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMFLAGS_NOPERSIST, AudioSessionStateActive, IAudioCaptureClient,
            IAudioClient, IAudioRenderClient, IAudioSessionControl, IAudioSessionControl2,
            IAudioSessionManager2, WAVEFORMATEX, eCapture, eRender,
        },
        System::Com::{CLSCTX_ALL, CoTaskMemFree},
    },
    core::{Interface, PCWSTR},
};

/// How long a Steam Streaming Speakers endpoint may take to appear after its driver is installed.
pub(super) const STEAM_ENDPOINT_WAIT: Duration = Duration::from_secs(5);
/// Hardware ID declared in Valve's `SteamStreamingSpeakers.inf`.
const STEAM_SPEAKERS_HARDWARE_ID: &str = r"ROOT\SteamStreamingSpeakers";
/// Root device name passed to `SetupDiCreateDeviceInfoW` (`DICD_GENERATE_ID`).
const STEAM_SPEAKERS_DEVICE_NAME: &str = "SteamStreamingSpeakers";
/// Cap on present MEDIA devnodes enumerated while checking for an existing Steam speakers node.
const MEDIA_ENUM_CAP: u32 = 256;
/// Record file beside `audio-recovery.json` noting a `ROOT\SteamStreamingSpeakers`
/// devnode Rubylight itself created (checked and removed on uninstall only).
pub const CREATED_SPEAKERS_FILE: &str = "steam-speakers-created.json";
/// Grace window after Rubylight's own `DiInstallDriverW` before a newer
/// `DEVPKEY_Device_InstallDate` counts as a later reinstall by Steam or the user.
pub(super) const INSTALL_DATE_GRACE_TICKS: u64 = 60 * 10_000_000;
/// Cap on bytes read from the tail of Steam's streaming logs.
const STEAM_LOG_TAIL_BYTES: usize = 256 * 1024;

/// The Steam Streaming Speakers INF Steam ships, if any.
pub(super) fn steam_inf() -> Option<PathBuf> {
    let directory = std::env::var_os("CommonProgramFiles(x86)")?;
    let inf =
        PathBuf::from(directory).join("Steam/drivers/Windows10/x64/SteamStreamingSpeakers.inf");
    inf.is_file().then_some(inf)
}

/// The identity of that INF. An install is not repeated for the same driver that
/// produced no endpoint, and a newer one is installed again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SteamInf {
    pub(super) len: u64,
    pub(super) modified: Option<std::time::SystemTime>,
}

fn steam_inf_id() -> Option<SteamInf> {
    let inf = steam_inf()?;
    let metadata = std::fs::metadata(inf).ok()?;
    Some(SteamInf {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// A Steam Streaming Speakers install this host is making or made, for a profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SteamInstall {
    /// An install is running. `before` is what a route snapshot taken meanwhile
    /// must keep for the roles the install moves.
    Installing {
        directory: PathBuf,
        before: [Option<String>; 3],
        inf: Option<SteamInf>,
    },
    /// The install of `inf` found no speaker endpoint.
    Futile {
        directory: PathBuf,
        inf: Option<SteamInf>,
    },
}

pub(super) static STEAM_INSTALL: Mutex<Option<SteamInstall>> = Mutex::new(None);

/// Whether an install is due: none is running, and the same driver that
/// produced no endpoint is not installed again.
pub(super) fn steam_install_due(
    last: Option<&SteamInstall>,
    directory: &Path,
    inf: Option<&SteamInf>,
) -> bool {
    match last {
        None => true,
        Some(SteamInstall::Installing { .. }) => false,
        Some(SteamInstall::Futile {
            directory: futile,
            inf: futile_inf,
        }) => !(futile == directory && futile_inf.as_ref() == inf),
    }
}

/// Forget a futile install once a speaker endpoint is listed again: when it goes
/// away later, the driver is installed for again.
pub(super) fn clear_futile_install(directory: &Path) {
    let mut last = STEAM_INSTALL.lock().unwrap();
    if matches!(
        last.as_ref(),
        Some(SteamInstall::Futile { directory: futile, .. }) if futile == directory
    ) {
        *last = None;
    }
}

/// The install a claim holds, released however its code ends: a panic must not
/// leave every later launch thinking an install still runs.
struct InstallGuard {
    directory: PathBuf,
    done: bool,
}

impl InstallGuard {
    /// Record the install: a speaker endpoint appeared, or this driver found none.
    fn finish(mut self, inf: Option<SteamInf>, appeared: bool) {
        let mut last = STEAM_INSTALL.lock().unwrap();
        *last = if appeared {
            // The endpoint is here; a later disappearance installs for it again.
            None
        } else {
            Some(SteamInstall::Futile {
                directory: self.directory.clone(),
                inf,
            })
        };
        self.done = true;
    }
    /// No install ran (no INF, the setting is off, or it failed): try next time.
    fn abandon(mut self) {
        abandon_steam_install(&self.directory);
        self.done = true;
    }
}

impl Drop for InstallGuard {
    fn drop(&mut self) {
        if !self.done {
            abandon_steam_install(&self.directory);
        }
    }
}

fn abandon_steam_install(directory: &Path) {
    let mut last = STEAM_INSTALL.lock().unwrap();
    if matches!(
        last.as_ref(),
        Some(SteamInstall::Installing { directory: running, .. }) if running == directory
    ) {
        *last = None;
    }
}

/// Take the install for `directory` when it is due, publishing the defaults it
/// may move. None when another install is running or this driver found no
/// endpoint before.
fn claim_steam_install(
    directory: &Path,
    before: &[Option<String>; 3],
    inf: Option<&SteamInf>,
) -> Option<InstallGuard> {
    let mut last = STEAM_INSTALL.lock().unwrap();
    if !steam_install_due(last.as_ref(), directory, inf) {
        return None;
    }
    *last = Some(SteamInstall::Installing {
        directory: directory.into(),
        before: before.clone(),
        inf: inf.cloned(),
    });
    Some(InstallGuard {
        directory: directory.into(),
        done: false,
    })
}

/// Keep the same on-disk recovery and crash watcher as a stream. Only the
/// snapshot is serialized with route setup, never the driver or its PnP wait.
/// A setup press that re-enables an existing endpoint needs no INF.
fn arm_install(
    directory: &Path,
    inf: Option<&SteamInf>,
    available: &[Endpoint],
    snapshot: impl FnOnce(&journal::Journal) -> Result<[Option<String>; 3]>,
) -> Result<Option<InstallGuard>> {
    let Ok(_setup) = PLAYBACK_SETUP.try_lock() else {
        return Ok(None);
    };
    let Ok(active) = ACTIVE.try_lock() else {
        return Ok(None);
    };
    if active.is_some()
        || !steam_install_due(STEAM_INSTALL.lock().unwrap().as_ref(), directory, inf)
    {
        return Ok(None);
    }
    let mut journal = pending(directory).unwrap_or_default();
    let before = snapshot(&journal)?;
    let Some(guard) = claim_steam_install(directory, &before, inf) else {
        return Ok(None);
    };
    let speakers =
        journal::replacement::remember(&before, available, &journal.replacement.speakers);
    journal.replacement = journal::replacement::Replacement::for_stream(
        Some(&journal),
        false,
        &before,
        speakers,
        available,
    );
    journal.before = before;
    journal.install_until = Some(std::time::SystemTime::now() + STEAM_ENDPOINT_WAIT);
    journal::save(directory, &journal)?;
    super::hooks::mark_audio(true)?;
    drop(active);
    drop(_setup);
    super::watch::arm_pending_restore();
    Ok(Some(guard))
}

/// Try immediately when idle. If a launch already holds the locks its
/// snapshot inherits the journal; the watcher also retries on its own.
fn restore_install(directory: &Path, replay: impl FnOnce(&Path) -> Result<()>) {
    let _ = super::recover_inner_with(&PLAYBACK_SETUP, &ACTIVE, directory, replay);
}

fn replay_install(directory: &Path) -> Result<()> {
    journal::restore_inner_report(directory, true).0
}

fn before_install(
    pending: &journal::Journal,
    pre_display: Option<&PreDisplayDefaults>,
) -> Result<[Option<String>; 3]> {
    Ok(prefer_pre_display(
        snapshot_defaults(defaults()?, Some(pending), &all_endpoints(), None),
        pre_display.map(|s| &s.playback),
    ))
}

/// Install Steam Streaming Speakers when Steam provides them and none is active,
/// wait for their endpoint, and put back the defaults the install moved without
/// holding `ACTIVE` across driver installation or endpoint waits.
pub(super) fn steam_speakers_without_active(
    directory: &Path,
    config: &Config,
    pre_display: Option<&PreDisplayDefaults>,
    available: Vec<Endpoint>,
) -> Result<()> {
    steam_speakers_with(
        directory,
        steam_inf_id().as_ref(),
        |pending| before_install(pending, pre_display),
        available,
        |available| install_steam(directory, config, available),
        endpoints,
        STEAM_ENDPOINT_WAIT,
        || restore_install(directory, replay_install),
    )
    .map(|_| ())
}

/// Whether `config` would use Steam Streaming Speakers (either default auto
/// virtual sink or an explicit Steam Streaming Speakers `virtual_sink`), rather
/// than an explicit third-party `virtual_sink`.
fn wants_steam_speakers(config: &Config) -> bool {
    let sink = config.get("virtual_sink", "").trim();
    sink.is_empty()
        || sink
            .to_ascii_lowercase()
            .contains("steam streaming speakers")
}

pub(super) fn needs_steam_speakers_install_with(
    config: &Config,
    available: &[Endpoint],
    has_inf: bool,
) -> bool {
    wants_steam_speakers(config)
        && !available.iter().any(|endpoint| endpoint.virtual_sink)
        && config.boolean("install_steam_audio_drivers", true)
        && has_inf
}

pub(super) fn needs_steam_speakers_install(config: &Config, available: &[Endpoint]) -> bool {
    needs_steam_speakers_install_with(config, available, steam_inf().is_some())
}

#[allow(
    clippy::too_many_arguments,
    reason = "the Windows calls a test replaces: endpoints, install, wait and restore"
)]
pub(super) fn steam_speakers_with(
    directory: &Path,
    inf: Option<&SteamInf>,
    snapshot: impl FnOnce(&journal::Journal) -> Result<[Option<String>; 3]>,
    mut available: Vec<Endpoint>,
    install: impl FnOnce(&[Endpoint]) -> bool,
    mut refresh: impl FnMut() -> Result<Vec<Endpoint>>,
    wait: Duration,
    restore: impl FnOnce(),
) -> Result<(Vec<Endpoint>, bool)> {
    if available.iter().any(|endpoint| endpoint.virtual_sink) {
        // The endpoint is back: an install that found none is no longer futile.
        clear_futile_install(directory);
        return Ok((available, false));
    }
    // A launch never waits for an install another thread is running: it goes on
    // with the endpoints it has. Sinks that exist are used; a stream starting in
    // the seconds an install takes does not hold every other route up.
    if inf.is_none() {
        return Ok((available, false));
    }
    let Some(guard) = arm_install(directory, inf, &available, snapshot)? else {
        return Ok((available, false));
    };
    let began = std::time::Instant::now();
    if !install(&available) {
        // A failed attempt can still have moved a default. Replay it once
        // without extending the watch for a driver that never installed.
        {
            let setup = PLAYBACK_SETUP.try_lock();
            guard.abandon();
            if setup.is_ok()
                && let Ok(active) = ACTIVE.try_lock()
                && active.is_none()
                && let Some(mut saved) = pending(directory)
            {
                saved.install_until = Some(std::time::UNIX_EPOCH);
                journal::save(directory, &saved)?;
            }
        }
        restore();
        return Ok((available, false));
    }
    let install_ms = began.elapsed().as_millis() as u64;
    // The new endpoint appears shortly after installation.
    let waited = std::time::Instant::now();
    let deadline = waited + wait;
    loop {
        match refresh() {
            Ok(endpoints) => {
                available = endpoints;
                if available.iter().any(|endpoint| endpoint.virtual_sink)
                    || std::time::Instant::now() >= deadline
                {
                    break;
                }
            }
            Err(error) => {
                // Even an enumeration failure can follow a default switch.
                restore();
                return Err(error);
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let appeared = available.iter().any(|endpoint| endpoint.virtual_sink);
    restore();
    guard.finish(inf.cloned(), appeared);
    tracing::info!(
        install_ms,
        wait_ms = waited.elapsed().as_millis() as u64,
        appeared,
        "Steam Streaming Speakers install timing"
    );
    Ok((available, true))
}

/// Whether the host's own route would install Steam's speakers at a launch:
/// streaming audio, captured from the system, and not played on the PC instead.
/// A device or app can still choose otherwise for its stream; this only keeps the
/// warm-up off PCs whose every launch would skip the install.
pub(super) fn wants_virtual_speakers(config: &Config) -> bool {
    config.boolean("stream_audio", true)
        && config.get("audio_capture_mode", "system") == "system"
        && !config.boolean("play_audio_on_pc", false)
        && !desired_capture_only(config, false)
        && wants_steam_speakers(config)
}

/// Install Steam Streaming Speakers at host start when Steam provides them and no
/// speaker endpoint is active, so the first launch's audio route does not pay the
/// install and its wait. The install can move Windows' defaults, so the user's are
/// taken first and put back, and a route snapshot taken while it runs keeps them.
/// No route lock is held: a launch that starts meanwhile never waits for it, and
/// a launch that needs the driver found the install running (or done) and does not
/// repeat it.
pub fn warm_steam_speakers(config: &Config, directory: &Path) {
    if !config.boolean("install_steam_audio_drivers", true) || !wants_virtual_speakers(config) {
        return;
    }
    let Ok(_com) = crate::os_helpers::ComGuard::new() else {
        tracing::warn!("Steam Streaming Speakers warm-up could not initialize COM");
        return;
    };
    if !idle() {
        return;
    }
    let Ok(available) = endpoints() else {
        return;
    };
    if available.iter().any(|endpoint| endpoint.virtual_sink) {
        return;
    }
    // If Steam Streaming Speakers is already installed and disabled in Windows Sound settings
    // (e.g. hidden for SoundSwitch), leave it disabled while idle so warm-up neither disturbs
    // the desktop switcher nor poisons `SteamInstall::Futile` (#322). `Route::acquire` will
    // temporarily re-enable it for the stream and restore it to disabled on teardown.
    if has_disabled_virtual_sink(&disabled_endpoints().unwrap_or_default()) {
        tracing::debug!(
            "Steam Streaming Speakers is disabled in Windows Sound settings; deferring re-enable until a stream starts"
        );
        return;
    }
    if let Err(error) = steam_speakers_without_active(directory, config, None, available) {
        tracing::warn!(error = %format!("{error:#}"), "Steam Streaming Speakers warm-up failed");
    }
}

/// Snapshot of Windows audio endpoints, default roles, and topology/default
/// notification count used to detect when the PC's sound has stopped stirring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SoundSnapshot {
    pub(super) events: u64,
    pub(super) render_endpoints: Vec<String>,
    pub(super) render_defaults: [Option<String>; 3],
    pub(super) capture_endpoints: Vec<String>,
    pub(super) capture_defaults: [Option<String>; 3],
}

fn sorted_ids(list: &[Endpoint]) -> Vec<String> {
    let mut ids: Vec<String> = list.iter().map(|e| e.id.to_ascii_lowercase()).collect();
    ids.sort();
    ids
}

fn normalize_defaults(roles: [Option<String>; 3]) -> [Option<String>; 3] {
    roles.map(|id| id.map(|s| s.to_ascii_lowercase()))
}

pub(super) fn steam_install_running(directory: &Path) -> bool {
    matches!(
        &*STEAM_INSTALL.lock().unwrap(),
        Some(SteamInstall::Installing { directory: running, .. }) if running == directory
    )
}

/// Returns `true` while a Steam speakers install is still in its post-install
/// settling window (`install_until`). Once the deadline has elapsed, replays
/// the install restore immediately so any moved default goes back and the
/// background watcher disarms before a second desktop check begins.
pub(super) fn install_settling_with(
    directory: &Path,
    now: SystemTime,
    is_pending: impl FnOnce(&Path) -> bool,
    read_pending: impl Fn(&Path) -> Option<journal::Journal>,
    flush_restore: impl FnOnce(&Path),
) -> bool {
    if !is_pending(directory) {
        return false;
    }
    let Some(end) = read_pending(directory).and_then(|j| j.install_until) else {
        return false;
    };
    if now < end {
        return true;
    }
    flush_restore(directory);
    read_pending(directory)
        .and_then(|j| j.install_until)
        .is_some_and(|still_end| now < still_end)
}

fn sample_sound_state(directory: &Path, events: &AtomicU64) -> Option<SoundSnapshot> {
    if steam_install_running(directory) {
        return None;
    }
    if install_settling_with(
        directory,
        SystemTime::now(),
        |dir| super::watch::playback_pending(dir, &ACTIVE),
        pending,
        |dir| {
            restore_install(dir, replay_install);
            if !super::has_pending_playback(dir) {
                super::watch::notify_restore_resolved();
            }
        },
    ) {
        return None;
    }
    let before = events.load(Ordering::Acquire);
    let render_endpoints = sorted_ids(&endpoints_for(eRender).ok()?);
    let render_defaults = normalize_defaults(defaults_for(eRender).ok()?);
    let capture_endpoints = sorted_ids(&endpoints_for(eCapture).ok()?);
    let capture_defaults = normalize_defaults(defaults_for(eCapture).ok()?);
    let after = events.load(Ordering::Acquire);
    if after != before {
        return None;
    }
    Some(SoundSnapshot {
        events: after,
        render_endpoints,
        render_defaults,
        capture_endpoints,
        capture_defaults,
    })
}

/// Frees a `WAVEFORMATEX` buffer returned by `IAudioClient::GetMixFormat`.
struct MixFormat(*mut WAVEFORMATEX);

impl Drop for MixFormat {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `GetMixFormat` allocated this pointer with COM task memory.
            unsafe { CoTaskMemFree(Some(self.0.cast())) };
        }
    }
}

/// Picks only a Rubylight/Steam virtual speaker endpoint for silent first-open
/// priming; never returns the player's own physical or non-virtual output device.
pub(super) fn virtual_sink_to_prime(available: &[Endpoint]) -> Option<&str> {
    available
        .iter()
        .find(|endpoint| endpoint.virtual_sink)
        .map(|endpoint| endpoint.id.as_str())
}

/// Opens our virtual speaker endpoint once silently (shared-mode render with a
/// silent buffer + shared-mode loopback) and closes it without playing audio or
/// changing any default role, so Windows Audio Service writes its lazy
/// first-open properties (`OEMFormat`, cached mix format) before the quiet
/// settle window runs.
fn prime_virtual_speakers(id: &str) -> Result<()> {
    ensure!(!id.is_empty() && !id.contains('\0'));
    let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
    let enumerator = super::policy::enumerator().context("audio enumerator")?;
    // SAFETY: caller holds COM (`ComGuard`), `wide` is NUL-terminated, and
    // `MixFormat` frees every `GetMixFormat` allocation on drop.
    unsafe {
        let device = enumerator
            .GetDevice(PCWSTR(wide.as_ptr()))
            .context("get virtual speaker endpoint")?;
        ensure!(
            super::policy::device_id(&device)?.eq_ignore_ascii_case(id),
            "virtual speaker endpoint id mismatch"
        );
        // 1. Shared-mode render open (matches workstation/silence.rs & first_sound.rs).
        let render_client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .context("activate render IAudioClient")?;
        let format = MixFormat(
            render_client
                .GetMixFormat()
                .context("render GetMixFormat")?,
        );
        ensure!(!format.0.is_null(), "render GetMixFormat returned null");
        render_client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_NOPERSIST,
                0,
                0,
                format.0,
                None,
            )
            .context("render Initialize")?;
        let _session: IAudioSessionControl = render_client
            .GetService()
            .context("render IAudioSessionControl")?;
        let render: IAudioRenderClient = render_client
            .GetService()
            .context("render IAudioRenderClient")?;
        let frames = render_client
            .GetBufferSize()
            .context("render GetBufferSize")?;
        if frames > 0 {
            render.GetBuffer(frames).context("render GetBuffer")?;
            render
                .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                .context("render ReleaseBuffer(SILENT)")?;
        }
        render_client.Start().context("render Start")?;
        let _ = render_client.Stop();
        drop((render, _session, render_client));

        // 2. Shared-mode loopback open (matches audio.rs loopback capture).
        let loopback_client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .context("activate loopback IAudioClient")?;
        let format = MixFormat(
            loopback_client
                .GetMixFormat()
                .context("loopback GetMixFormat")?,
        );
        ensure!(!format.0.is_null(), "loopback GetMixFormat returned null");
        loopback_client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                100_000,
                0,
                format.0,
                None,
            )
            .context("loopback Initialize")?;
        let _capture: IAudioCaptureClient = loopback_client
            .GetService()
            .context("loopback IAudioCaptureClient")?;
        loopback_client.Start().context("loopback Start")?;
        let _ = loopback_client.Stop();
        drop((_capture, loopback_client));
    }
    Ok(())
}

/// Pure ordering seam for [`prepare_workstation_speakers`]:
/// install (when missing) -> open virtual speakers once silently -> wait for quiet.
/// Any failure to install or prime is logged and non-fatal.
pub(super) fn prepare_workstation_speakers_with(
    live: impl Fn() -> bool,
    install_if_missing: impl FnOnce() -> Result<()>,
    find_virtual_sink: impl FnOnce() -> Option<String>,
    prime: impl FnOnce(&str) -> Result<()>,
    wait_quiet: impl FnOnce() -> SoundSettle,
) -> SoundSettle {
    if !live() {
        return SoundSettle::Stopped;
    }
    if let Err(error) = install_if_missing() {
        tracing::warn!(
            error = %format!("{error:#}"),
            "Steam Streaming Speakers preparation before second desktop check failed"
        );
    }
    if !live() {
        return SoundSettle::Stopped;
    }
    if let Some(id) = find_virtual_sink() {
        let prime_started = Instant::now();
        match prime(&id) {
            Ok(()) => tracing::info!(
                elapsed_ms = prime_started.elapsed().as_millis() as u64,
                "primed Steam Streaming Speakers silently before second desktop settle"
            ),
            Err(error) => tracing::warn!(
                error = %format!("{error:#}"),
                elapsed_ms = prime_started.elapsed().as_millis() as u64,
                "Steam Streaming Speakers silent prime before second desktop check failed; continuing"
            ),
        }
    }
    if !live() {
        return SoundSettle::Stopped;
    }
    wait_quiet()
}

/// Ensures Steam Streaming Speakers are installed (when allowed and idle,
/// without leaving defaults changed), opens our virtual speakers once silently
/// so Windows persists lazy first-open endpoint properties beforehand, and
/// waits for devices, default roles and properties to stay still for ~3 s
/// (at most 20 s total) before a second desktop check asks Windows for the
/// user's password.
pub fn prepare_workstation_speakers(
    config: &Config,
    directory: &Path,
    live: impl Fn() -> bool,
) -> SoundSettle {
    let started = Instant::now();
    if !live() {
        return SoundSettle::Stopped;
    }
    let Ok(_com) = crate::os_helpers::ComGuard::new() else {
        tracing::warn!("Steam Streaming Speakers prepare could not initialize COM");
        return SoundSettle::TimedOut;
    };
    let events = Arc::new(AtomicU64::new(0));
    let topology = Arc::clone(&events);
    let defaults_wake = Arc::clone(&events);
    let properties_wake = Arc::clone(&events);
    let _watch = super::notify::EndpointWatch::diagnostic(
        Arc::new(move || {
            topology.fetch_add(1, Ordering::AcqRel);
        }),
        Arc::new(move || {
            defaults_wake.fetch_add(1, Ordering::AcqRel);
        }),
        super::notify::PropertyWake::observe(move |_id, key| {
            if *key != super::workstation::VOLUME_APO_DEFAULT {
                properties_wake.fetch_add(1, Ordering::AcqRel);
            }
        }),
    )
    .ok();
    let outcome = prepare_workstation_speakers_with(
        &live,
        || {
            if config.boolean("install_steam_audio_drivers", true)
                && idle()
                && let Ok(available) = endpoints()
                && !available.iter().any(|endpoint| endpoint.virtual_sink)
                && !has_disabled_virtual_sink(&disabled_endpoints().unwrap_or_default())
                && steam_inf().is_some()
            {
                steam_speakers_without_active(directory, config, None, available)?;
            }
            Ok(())
        },
        || {
            endpoints()
                .ok()
                .and_then(|available| virtual_sink_to_prime(&available).map(str::to_owned))
        },
        prime_virtual_speakers,
        || {
            wait_until_sound_still(
                started,
                SOUND_STILL,
                SOUND_SETTLE_MAX,
                SOUND_SETTLE_POLL,
                Instant::now,
                std::thread::sleep,
                &live,
                || sample_sound_state(directory, &events),
            )
        },
    );
    tracing::info!(
        ?outcome,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "PC sound settle before second desktop check finished"
    );
    outcome
}

/// Avoid even probing the driver during a stream. The claim checks again
/// under both route locks before publishing the recovery record.
fn idle() -> bool {
    let Ok(_setup) = PLAYBACK_SETUP.try_lock() else {
        return false;
    };
    ACTIVE.try_lock().is_ok_and(|active| active.is_none())
}

/// A setup press makes an existing endpoint visible permanently. As with
/// a driver install, only the playback roles Windows moves should go back.
#[allow(
    clippy::too_many_arguments,
    reason = "inject Windows calls and the wait for tests"
)]
pub(super) fn switch_on_with(
    directory: &Path,
    speakers: &Endpoint,
    available: &[Endpoint],
    snapshot: impl FnOnce(&journal::Journal) -> Result<[Option<String>; 3]>,
    mut set_visibility: impl FnMut(&str, bool) -> Result<()>,
    refresh: impl FnMut() -> Result<Vec<Endpoint>>,
    wait: Duration,
    replay: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    clear_futile_install(directory);
    let _guard =
        arm_install(directory, None, available, snapshot)?.context("audio routing is busy")?;
    let result = super::reenable_disabled_virtual_sink_with(
        speakers,
        || Ok(()),
        |id, visible| {
            // A stream can start during the PnP wait. Never hide its
            // speakers on a late rollback, or switch under a new route.
            super::recover_inner_with(&PLAYBACK_SETUP, &ACTIVE, directory, |_| {
                set_visibility(id, visible)
            })
        },
        refresh,
        wait,
    );
    // Even a failed refresh may follow a default change. A stream that
    // started meanwhile inherits the record and restores it on release.
    restore_install(directory, replay);
    result.map(drop).map_err(|failed| failed.error)
}

/// The person requested these speakers even if automatic installation
/// is off, or a previous attempt found no endpoint.
pub(super) fn add_steam_speakers(config: &Config, directory: &Path) -> Result<()> {
    ensure!(idle(), "a stream has the PC's sound");
    let available = endpoints()?;
    if available.iter().any(|endpoint| endpoint.virtual_sink) {
        return Ok(());
    }
    if let Some(speakers) = disabled_endpoints()?
        .iter()
        .find(|endpoint| endpoint.virtual_sink)
    {
        return switch_on_with(
            directory,
            speakers,
            &available,
            |pending| before_install(pending, None),
            |id, visible| Policy::new()?.set_visibility(id, visible),
            endpoints,
            STEAM_ENDPOINT_WAIT,
            replay_install,
        );
    }
    clear_futile_install(directory);
    let mut config = config.clone();
    config
        .values
        .insert("install_steam_audio_drivers".into(), "enabled".into());
    steam_speakers_without_active(directory, &config, None, available)
}

/// Whether `disabled` already holds a host virtual sink (e.g. Steam Streaming Speakers
/// disabled in Windows Sound settings or for SoundSwitch).
pub(super) fn has_disabled_virtual_sink(disabled: &[Endpoint]) -> bool {
    disabled.iter().any(|endpoint| endpoint.virtual_sink)
}

/// Encodes `value` as a Windows `REG_MULTI_SZ` UTF-16LE byte vector (double-NUL terminated)
/// for `SetupDiSetDeviceRegistryPropertyW(..., SPDRP_HARDWAREID, ...)`.
pub(super) fn multi_sz_utf16_bytes(value: &str) -> Vec<u8> {
    value
        .encode_utf16()
        .chain([0u16, 0u16])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Owns a newly registered root-enumerated `ROOT\SteamStreamingSpeakers` devnode until
/// `DiInstallDriverW` binds Valve's INF to it; removes the node on drop if the INF install
/// fails so no broken yellow-bang device is left behind.
struct CreatedDevnode {
    set: HDEVINFO,
    device: SP_DEVINFO_DATA,
    registered: bool,
    committed: bool,
}

impl CreatedDevnode {
    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for CreatedDevnode {
    fn drop(&mut self) {
        // SAFETY: `self.set` and `self.device` are owned by this guard and destroyed once.
        unsafe {
            if self.registered && !self.committed {
                let _ = SetupDiCallClassInstaller(DIF_REMOVE, self.set, Some(&self.device));
            }
            let _ = SetupDiDestroyDeviceInfoList(self.set);
        }
    }
}

/// Ensures a root-enumerated `ROOT\SteamStreamingSpeakers` PnP devnode exists before
/// `DiInstallDriverW` runs. `DiInstallDriverW` only binds drivers to existing matching
/// devices and does not instantiate missing root-enumerated virtual devices (#322).
fn ensure_steam_speakers_devnode() -> Result<Option<CreatedDevnode>> {
    let (_, candidates, complete) = butterpollo_win_pnp::enumerate_present_candidates(
        butterpollo_win_pnp::EnumScope::ClassGuid(GUID_DEVCLASS_MEDIA),
        MEDIA_ENUM_CAP,
        STEAM_SPEAKERS_HARDWARE_ID,
    )?;
    if !candidates.is_empty() || !complete {
        return Ok(None);
    }
    let name = crate::text::to_wide(STEAM_SPEAKERS_DEVICE_NAME);
    let hwid = multi_sz_utf16_bytes(STEAM_SPEAKERS_HARDWARE_ID);
    // SAFETY: valid MEDIA setup class GUID, NUL-terminated device name, double-NUL-terminated
    // UTF-16 hardware ID buffer, and RAII cleanup via `CreatedDevnode` on any failure.
    unsafe {
        let set = SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_MEDIA), None)?;
        let mut guard = CreatedDevnode {
            set,
            device: SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            },
            registered: false,
            committed: false,
        };
        SetupDiCreateDeviceInfoW(
            guard.set,
            PCWSTR(name.as_ptr()),
            &GUID_DEVCLASS_MEDIA,
            PCWSTR::null(),
            None,
            DICD_GENERATE_ID,
            Some(&mut guard.device),
        )?;
        SetupDiSetDeviceRegistryPropertyW(
            guard.set,
            &mut guard.device,
            SPDRP_HARDWAREID,
            Some(&hwid),
        )?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, guard.set, Some(&guard.device))?;
        guard.registered = true;
        tracing::info!(
            hardware_id = STEAM_SPEAKERS_HARDWARE_ID,
            "created missing root-enumerated Steam Streaming Speakers devnode"
        );
        Ok(Some(guard))
    }
}

/// Record of the `ROOT\SteamStreamingSpeakers` devnode Rubylight itself created.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct CreatedSteamSpeakers {
    pub(super) instance_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) first_install_filetime: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) install_filetime: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) created_unix_secs: Option<u64>,
}

fn read_devnode_filetime(devinst: u32, key: &DEVPROPKEY) -> Option<u64> {
    let (mut ticks, mut kind, mut len) = (0u64, DEVPROPTYPE::default(), size_of::<u64>() as u32);
    // SAFETY: `ticks` holds 8 writable bytes for a FILETIME; size and type are checked.
    let ok = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &mut kind,
            Some((&raw mut ticks).cast()),
            &mut len,
            0,
        )
    } == CR_SUCCESS;
    (ok && kind == DEVPROP_TYPE_FILETIME && len as usize == size_of::<u64>()).then_some(ticks)
}

fn read_devnode(set: HDEVINFO, device: &SP_DEVINFO_DATA) -> Option<CreatedSteamSpeakers> {
    let (mut buf, mut req) = ([0u16; 512], 0u32);
    // SAFETY: `set` and `device` are live; `buf` holds 512 writable UTF-16 code units.
    unsafe { SetupDiGetDeviceInstanceIdW(set, device, Some(&mut buf), Some(&mut req)) }.ok()?;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let instance_id = String::from_utf16_lossy(&buf[..len]);
    (!instance_id.trim().is_empty()).then(|| CreatedSteamSpeakers {
        instance_id,
        first_install_filetime: read_devnode_filetime(
            device.DevInst,
            &DEVPKEY_Device_FirstInstallDate,
        ),
        install_filetime: read_devnode_filetime(device.DevInst, &DEVPKEY_Device_InstallDate),
        created_unix_secs: None,
    })
}

/// Returns why uninstall must keep `recorded`, or `None` when it is safe to remove.
/// Keeps the device whenever identity, reinstall status, or usage is uncertain.
pub(super) fn keep_steam_speakers_reason(
    recorded: &CreatedSteamSpeakers,
    current: Option<&CreatedSteamSpeakers>,
    in_use_or_unknown: bool,
    steam_used_in_logs: bool,
    other_host_installed: bool,
) -> Option<&'static str> {
    let Some(cur) = current.filter(|c| c.instance_id.eq_ignore_ascii_case(&recorded.instance_id))
    else {
        return Some("device instance not found");
    };
    let (Some(first), Some(now_first)) =
        (recorded.first_install_filetime, cur.first_install_filetime)
    else {
        return Some("first install date unavailable");
    };
    if now_first != first {
        Some("device was recreated")
    } else if let Some(inst) = recorded.install_filetime
        && !cur
            .install_filetime
            .is_some_and(|t| t <= inst.saturating_add(INSTALL_DATE_GRACE_TICKS))
    {
        Some("driver was reinstalled")
    } else if other_host_installed {
        Some("another streaming host is installed")
    } else if in_use_or_unknown {
        Some("device is default, active, or could not be checked")
    } else if steam_used_in_logs {
        Some("Steam Remote Play used it")
    } else {
        None
    }
}

pub(super) fn steam_used_speakers_in_logs(roots: &[PathBuf], created_secs: Option<u64>) -> bool {
    use std::io::{Seek, SeekFrom};
    for root in roots {
        for name in ["streaming_log.txt", "streaming_log.previous.txt"] {
            let Ok(mut file) = std::fs::File::open(root.join("logs").join(name)) else {
                continue;
            };
            let Ok(meta) = file.metadata() else { continue };
            let older = created_secs.is_some_and(|c| {
                meta.modified()
                    .ok()
                    .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                    .is_some_and(|d| d.as_secs() < c)
            });
            let mut bytes = Vec::new();
            let start = meta.len().saturating_sub(STEAM_LOG_TAIL_BYTES as u64);
            if !older
                && file.seek(SeekFrom::Start(start)).is_ok()
                && file
                    .take(STEAM_LOG_TAIL_BYTES as u64)
                    .read_to_end(&mut bytes)
                    .is_ok()
            {
                let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
                if text.contains("steam streaming speakers") || text.contains("starting stream") {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns `true` if Steam Streaming Speakers is still a Windows default output,
/// has an active/non-system audio session, or any Core Audio query fails.
fn steam_speakers_in_use_or_unknown() -> bool {
    let Ok(_com) = crate::os_helpers::ComGuard::new() else {
        return true;
    };
    let Ok(available) = endpoints() else {
        return true;
    };
    let steam_ids: Vec<&str> = available
        .iter()
        .filter(|ep| {
            ep.virtual_sink
                && (ep.adapter.eq_ignore_ascii_case("Steam Streaming Speakers")
                    || ep
                        .name
                        .to_ascii_lowercase()
                        .contains("steam streaming speakers"))
        })
        .map(|ep| ep.id.as_str())
        .collect();
    if steam_ids.is_empty() {
        return false;
    }
    let Ok(roles) = defaults() else { return true };
    roles
        .iter()
        .flatten()
        .any(|id| steam_ids.iter().any(|s| id.eq_ignore_ascii_case(s)))
        || steam_ids
            .iter()
            .any(|id| endpoint_has_active_session(id).unwrap_or(true))
}

fn endpoint_has_active_session(id: &str) -> Result<bool> {
    let device = super::policy::endpoint(id)?;
    // SAFETY: COM is initialized by caller; every COM interface is released before return.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for index in 0..sessions.GetCount()? {
            let session: IAudioSessionControl2 = sessions.GetSession(index)?.cast()?;
            if session.IsSystemSoundsSession() != S_OK
                || session.GetState()? == AudioSessionStateActive
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn other_streaming_host_installed() -> bool {
    use butterpollo_session::host_service;
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    ["SunshineService", "ApolloService"].into_iter().any(|svc| {
        crate::steam::registry_string(
            HKEY_LOCAL_MACHINE,
            &host_service::service_key(svc),
            host_service::IMAGE_PATH,
        )
        .is_some_and(|image| !host_service::our_service(&host_service::image_program(&image)))
    })
}

pub(super) fn read_created_steam_speakers(
    directory: &Path,
) -> Result<Option<CreatedSteamSpeakers>> {
    let file = match std::fs::File::open(directory.join(CREATED_SPEAKERS_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "created speakers record is too large");
    let record: CreatedSteamSpeakers = serde_json::from_slice(&bytes)?;
    ensure!(
        !record.instance_id.trim().is_empty(),
        "empty device instance id"
    );
    Ok(Some(record))
}

/// Removes the `ROOT\SteamStreamingSpeakers` devnode recorded in
/// `steam-speakers-created.json` during uninstall, unless Steam, the user, or
/// another streaming host reinstalled or uses it, or status is uncertain.
/// Never touches Valve's files or INF.
pub fn remove_created_steam_speakers(directory: &Path) -> Result<()> {
    let Some(recorded) = read_created_steam_speakers(directory)? else {
        return Ok(());
    };
    let (set, candidates, _) = butterpollo_win_pnp::enumerate_present_candidates(
        butterpollo_win_pnp::EnumScope::ClassGuid(GUID_DEVCLASS_MEDIA),
        MEDIA_ENUM_CAP,
        STEAM_SPEAKERS_HARDWARE_ID,
    )?;
    let matched = candidates.into_iter().find_map(|device| {
        let id = read_devnode(set.raw(), &device)?;
        id.instance_id
            .eq_ignore_ascii_case(&recorded.instance_id)
            .then_some((device, id))
    });
    if let Some(reason) = keep_steam_speakers_reason(
        &recorded,
        matched.as_ref().map(|(_, id)| id),
        steam_speakers_in_use_or_unknown(),
        steam_used_speakers_in_logs(&crate::steam::roots(), recorded.created_unix_secs),
        other_streaming_host_installed(),
    ) {
        tracing::info!(reason, instance_id = %recorded.instance_id, "keeping Steam Streaming Speakers devnode on uninstall");
        return Ok(());
    }
    let (device, _) = matched.expect("matched devnode verified above");
    // SAFETY: `set` is a live `DeviceSet` and `device` is an enumerated member of it.
    unsafe { SetupDiCallClassInstaller(DIF_REMOVE, set.raw(), Some(&device))? };
    tracing::info!(instance_id = %recorded.instance_id, "removed Steam Streaming Speakers devnode created by Rubylight");
    Ok(())
}

/// Commits a newly created devnode and writes `steam-speakers-created.json`
/// only when Rubylight created the node and `FirstInstallDate` was readable.
pub(super) fn finalize_created_devnode(
    directory: &Path,
    record: Option<CreatedSteamSpeakers>,
    commit: impl FnOnce(),
) {
    commit();
    let Some(record) = record else { return };
    if record.first_install_filetime.is_none() {
        tracing::warn!(instance_id = %record.instance_id, "could not read FirstInstallDate; uninstall will keep Steam Streaming Speakers");
        return;
    }
    if let Err(error) =
        butterpollo_session::state::write_json(&directory.join(CREATED_SPEAKERS_FILE), &record)
    {
        tracing::warn!(%error, "could not record created Steam Streaming Speakers devnode for uninstall");
    }
}

/// Install Steam Streaming Speakers when Steam provides them and none exist.
/// Best effort: streaming continues on another endpoint if this fails.
fn install_steam(directory: &Path, config: &Config, endpoints: &[Endpoint]) -> bool {
    match try_install_steam(directory, config, endpoints) {
        Ok(installed) => installed,
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "Steam Streaming Speakers could not be installed");
            false
        }
    }
}

fn try_install_steam(directory: &Path, config: &Config, endpoints: &[Endpoint]) -> Result<bool> {
    if endpoints.iter().any(|endpoint| endpoint.virtual_sink)
        || !config.boolean("install_steam_audio_drivers", true)
    {
        return Ok(false);
    }
    if has_disabled_virtual_sink(&disabled_endpoints().unwrap_or_default()) {
        return Ok(false);
    }
    let Some(inf) = steam_inf() else {
        return Ok(false);
    };
    let created = match ensure_steam_speakers_devnode() {
        Ok(node) => node,
        Err(error) => {
            tracing::warn!(
                error = %format!("{error:#}"),
                "could not check or create Steam Streaming Speakers devnode; continuing with INF install"
            );
            None
        }
    };
    let file = crate::text::to_wide(&inf.to_string_lossy());
    // SAFETY: `file` is NUL-terminated and outlives the call.
    unsafe {
        DiInstallDriverW(None, PCWSTR(file.as_ptr()), DIIRFLAG_FORCE_INF, None)?;
    }
    if let Some(node) = created {
        let record = read_devnode(node.set, &node.device).map(|mut dev| {
            dev.created_unix_secs = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()
                .map(|d| d.as_secs());
            dev
        });
        finalize_created_devnode(directory, record, || node.commit());
    }
    Ok(true)
}
