//! Active playback session inspection and endpoint-ID helpers for per-app routing.
use anyhow::Result;
use windows::{
    Win32::{
        Foundation::S_OK,
        Media::Audio::{Endpoints::IAudioMeterInformation, *},
    },
    core::Interface,
};

pub(super) const RENDER_INTERFACE: &str = "#{e6327cad-dcec-4949-ae8a-991e976a79d2}";
pub(super) const MMDEVAPI: &str = r"\\?\SWD#MMDEVAPI#";

/// Where the game's sound reaches the PC ([`plays_elsewhere`]).
#[derive(Debug, Default, PartialEq)]
pub struct OnThePc {
    /// The game's processes playing there.
    pub pids: Vec<u32>,
    /// One plays on the PC's default communications device, which is also
    /// its default or the game's own device: that may be the game's voice
    /// chat, which stays on it ([`super::ROLES`]).
    pub maybe_voice: bool,
}

/// The game's processes (`pids`) with an active session (`sessions`: pid
/// and endpoint ID) where the PC plays the game: its default device for
/// [`super::ROLES`] (`defaults`: console, multimedia, communications) or the
/// game's own device (`own`), not the sink, even beside a session on the
/// sink. Windows moves no stream that is already open, so a game that
/// opened its sound before it was routed keeps it on the PC's device until
/// it opens it again. Another communications device is voice chat's, never
/// counted.
pub(super) fn plays_elsewhere(
    pids: &[u32],
    sessions: &[(u32, String)],
    sink: &str,
    defaults: &[Option<String>; 3],
    own: &[&str],
) -> OnThePc {
    let [console, multimedia, communications] = defaults;
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let watched: Vec<&str> = [console.as_deref(), multimedia.as_deref()]
        .into_iter()
        .flatten()
        .chain(own.iter().copied().filter(|device| !device.is_empty()))
        .filter(|device| !same(device, sink))
        .collect();
    let mut found = OnThePc::default();
    for (pid, endpoint) in sessions {
        if !pids.contains(pid) || !watched.iter().any(|device| same(device, endpoint)) {
            continue;
        }
        found.pids.push(*pid);
        found.maybe_voice |= communications
            .as_deref()
            .is_some_and(|device| same(device, endpoint));
    }
    found.pids.sort_unstable();
    found.pids.dedup();
    found
}

/// The endpoint ID in a per-app device (`\\?\SWD#MMDEVAPI#{id}#{interface}`).
pub(super) fn endpoint_id(device: &str) -> &str {
    let lower = device.to_ascii_lowercase();
    let start = if lower.starts_with(&MMDEVAPI.to_ascii_lowercase()) {
        MMDEVAPI.len()
    } else {
        0
    };
    let end = if lower.ends_with(RENDER_INTERFACE) {
        device.len() - RENDER_INTERFACE.len()
    } else {
        device.len()
    };
    device.get(start..end.max(start)).unwrap_or(device)
}

/// A program with a playback session open on a device ([`players_on`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Player {
    pub pid: u32,
    /// Sound comes from it right now.
    pub sounding: bool,
}
/// The quietest peak that counts as sound (-60 dBFS): many programs keep a stream open and
/// play silence on it.
const AUDIBLE: f32 = 0.001;

/// The programs with a playback session open on the device `sink`, without this host and
/// Windows' own notification sounds.
pub fn players_on(sink: &str) -> Result<Vec<Player>> {
    if sink.is_empty() {
        return Ok(vec![]);
    }
    let _com = crate::os_helpers::ComGuard::new()?;
    let id: Vec<u16> = sink.encode_utf16().chain([0]).collect();
    let mut players = vec![];
    // SAFETY: COM is initialised by `_com`; `id` is NUL terminated and outlives the call that
    // reads it; every interface used is live and owned here.
    unsafe {
        let enumerator: IMMDeviceEnumerator = windows::Win32::System::Com::CoCreateInstance(
            &MMDeviceEnumerator,
            None,
            windows::Win32::System::Com::CLSCTX_ALL,
        )?;
        let device = enumerator.GetDevice(windows::core::PCWSTR(id.as_ptr()))?;
        let manager: IAudioSessionManager2 =
            device.Activate(windows::Win32::System::Com::CLSCTX_ALL, None)?;
        let all = manager.GetSessionEnumerator()?;
        for at in 0..all.GetCount()? {
            let Ok(session) = all.GetSession(at) else {
                continue;
            };
            let Ok(control): Result<IAudioSessionControl2, _> = session.cast() else {
                continue;
            };
            let pid = control.GetProcessId().unwrap_or(0);
            let state = control.GetState().unwrap_or(AudioSessionStateExpired);
            if state == AudioSessionStateExpired
                || pid == 0
                || pid == std::process::id()
                || control.IsSystemSoundsSession() == S_OK
            {
                continue;
            }
            // Without a meter an open, running stream counts as sound: a game's must not be cut.
            let sounding = state == AudioSessionStateActive
                && control
                    .cast::<IAudioMeterInformation>()
                    .and_then(|meter| meter.GetPeakValue())
                    .map_or(true, |peak| peak >= AUDIBLE);
            players.push(Player { pid, sounding });
        }
    }
    Ok(players)
}

/// Active playback sessions: process ID and endpoint ID.
pub(super) fn active_sessions() -> Result<Vec<(u32, String)>> {
    sessions(|control, id| {
        // SAFETY: the enumerator holds the session throughout this call.
        unsafe {
            (control.GetState().ok()? == AudioSessionStateActive)
                .then(|| (control.GetProcessId().unwrap_or(0), id.to_owned()))
        }
    })
}

fn voice_candidate(state: AudioSessionState, id: &str, sink: &str) -> bool {
    state == AudioSessionStateActive
        || (state == AudioSessionStateInactive && id.eq_ignore_ascii_case(sink))
}

/// A new session can be open before its first buffer plays. Route it at
/// that point, but only report a failed move for a session still active.
pub(super) fn voice_sessions(sink: &str) -> Result<Vec<(u32, String, bool)>> {
    sessions(|control, id| {
        // SAFETY: the enumerator holds the session throughout this call.
        unsafe {
            let state = control.GetState().ok()?;
            voice_candidate(state, id, sink).then(|| {
                (
                    control.GetProcessId().unwrap_or(0),
                    id.to_owned(),
                    state == AudioSessionStateActive,
                )
            })
        }
    })
}
/// The processes with a playback session, active or not: those that opened
/// their sound.
pub(super) fn sound_pids() -> Result<Vec<u32>> {
    // SAFETY: the enumerator holds the session throughout this call.
    sessions(|control, _| Some(unsafe { control.GetProcessId() }.unwrap_or(0)))
}
/// Inspect playback sessions while their device and enumerator are alive.
fn sessions<T>(
    mut inspect: impl FnMut(&IAudioSessionControl2, &str) -> Option<T>,
) -> Result<Vec<T>> {
    let _com = crate::os_helpers::ComGuard::new()?;
    // SAFETY: COM is initialised by `_com`; every interface used is live and owned here.
    unsafe {
        let enumerator: IMMDeviceEnumerator = windows::Win32::System::Com::CoCreateInstance(
            &MMDeviceEnumerator,
            None,
            windows::Win32::System::Com::CLSCTX_ALL,
        )?;
        let list = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut sessions = vec![];
        for index in 0..list.GetCount()? {
            let Ok(device) = list.Item(index) else {
                continue;
            };
            let Ok(id) = crate::audio_route::device_id(&device) else {
                continue;
            };
            let Ok(manager): Result<IAudioSessionManager2, _> =
                device.Activate(windows::Win32::System::Com::CLSCTX_ALL, None)
            else {
                continue;
            };
            let Ok(all) = manager.GetSessionEnumerator() else {
                continue;
            };
            for at in 0..all.GetCount().unwrap_or(0) {
                let Ok(session) = all.GetSession(at) else {
                    continue;
                };
                let Ok(control): Result<IAudioSessionControl2, _> = session.cast() else {
                    continue;
                };
                if let Some(item) = inspect(&control, &id) {
                    sessions.push(item);
                }
            }
        }
        Ok(sessions)
    }
}

#[test]
fn voice_chat_takes_an_opening_session_only_on_the_captured_device() {
    assert!(voice_candidate(
        AudioSessionStateInactive,
        "Stream",
        "stream"
    ));
    assert!(!voice_candidate(AudioSessionStateInactive, "pc", "stream"));
    assert!(!voice_candidate(
        AudioSessionStateExpired,
        "stream",
        "stream"
    ));
    assert!(voice_candidate(AudioSessionStateActive, "pc", "stream"));
}
