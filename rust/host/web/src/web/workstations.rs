//! Signed-in console setup and Work permissions. Discovery has no path to a
//! settings write, a sign-in prompt or a workstation attachment.
use super::{apps::Stale, error, response};
use axum::{
    body::Bytes,
    http::{Method, StatusCode},
    response::Response,
};
use butterpollo_session::nucleus::mode::{self, Mode};
use butterpollo_session::workstation::access::{AccessChange, AccessError, Grant, Update};
use butterpollo_session::workstation::game::refusal::End;
use butterpollo_session::workstation::setup::{
    MAX_POLICY_BYTES, PresentationMode, SetupRepairAction, SetupRepairKind, WorkstationProvisioning,
};
use butterpollo_session::workstation::store_app::Refusal;
#[cfg(windows)]
use butterpollo_session::workstation::store_app::Unsupported;
#[cfg(any(windows, test))]
use butterpollo_session::workstation::supervisor::RefusalStep;
use butterpollo_session::workstation::windows_changes::Switch;
use butterpollo_stream::workstation::approval::{DesktopConsent, confirm_desktop};
use butterpollo_stream::workstation::services::{self, StartupBlocker};
use butterpollo_stream::{state::Shared, workstation::runtime::Management};
#[cfg(windows)]
use butterpollo_win_io::workstation::store_apps::StoreApp;
#[cfg(any(windows, test))]
use butterpollo_win_io::{
    audio_route::{
        work::PcSound,
        workstation::{PinRefusal, RouteChecks},
    },
    workstation::{self, controllers::Exposure, supervisor::setup::ClipboardPreflight},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Everything below it needs a signed-in console too, never an API token.
mod obstacles;
use obstacles::Obstacle;

pub(super) const PATH: &str = "/api/workstations";
/// The apps from the Microsoft Store to choose from in Setup.
pub(super) const STORE_APPS: &str = "/api/workstations/store-apps";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    #[cfg(any(test, not(target_os = "macos")))]
    Pass,
    Blocked,
    #[cfg(any(windows, test))]
    Unknown,
    #[cfg(any(test, not(target_os = "macos")))]
    Pending,
}

#[derive(Serialize)]
struct Check {
    id: &'static str,
    state: State,
    title: &'static str,
    detail: String,
}

impl Check {
    fn new(id: &'static str, state: State, title: &'static str, detail: impl Into<String>) -> Self {
        Self {
            id,
            state,
            title,
            detail: detail.into(),
        }
    }
}

/// Only Windows has OS settings to repair. Never infer a live desktop
/// from the presence of its programs or a completed host codec probe.
#[derive(Default)]
struct ProviderHints {
    windows: bool,
    missing: Option<services::WindowsRequirement>,
    children: Option<bool>,
    child_busy: Option<bool>,
    listener: Option<bool>,
    obstacles: Vec<Obstacle>,
}

#[cfg(target_os = "macos")]
fn discover(_: &Shared) -> (ProviderHints, Vec<Check>) {
    (
        ProviderHints::default(),
        vec![Check::new(
            "provider",
            State::Blocked,
            "Second desktop",
            butterpollo_stream::workstation::MACOS_UNAVAILABLE,
        )],
    )
}

#[cfg(windows)]
fn discover(h: &Shared) -> (ProviderHints, Vec<Check>) {
    let discovery = Discovery::read(h);
    (discovery.hints(), discovery.checks())
}

#[cfg(target_os = "linux")]
fn discover(h: &Shared) -> (ProviderHints, Vec<Check>) {
    use State::*;
    use butterpollo_win_io::workstation::supervisor::setup;
    let (signed_in, login) = match setup::signed_in() {
        Ok(()) => (Pass, "This PC has an active, unlocked desktop."),
        Err(reason) => (Blocked, reason),
    };
    let ready = h.work_runtime.get().is_some();
    let (provider, programs) = if !setup::installed(false) {
        (Blocked, setup::DESKTOP_REQUIRED)
    } else if ready {
        (Pass, "Rubylight opened and closed a private Linux desktop.")
    } else {
        (
            Pending,
            "The desktop programs are installed. Run the second desktop check to verify isolation.",
        )
    };
    let (encoder, video) = if ready {
        (
            Pass,
            "The second desktop captured and encoded a picture using software H.264.",
        )
    } else {
        (
            Pending,
            "Second desktop checks the H.264 software encoder on the private display.",
        )
    };
    let (audio, sound) = if setup::installed(true) {
        (
            Pending,
            "Second desktop checks its own private PipeWire server when sound is enabled.",
        )
    } else {
        (Blocked, setup::AUDIO_REQUIRED)
    };
    let found = obstacles::on_linux(
        setup::installed(false)
            .then_some(())
            .ok_or(setup::DESKTOP_REQUIRED),
        setup::signed_in(),
        setup::installed(true)
            .then_some(())
            .ok_or(setup::AUDIO_REQUIRED),
    );
    (
        ProviderHints {
            obstacles: found,
            ..Default::default()
        },
        vec![
            Check::new("console", signed_in, "Local sign-in", login),
            Check::new("provider", provider, "Independent desktop", programs),
            Check::new("encoder", encoder, "Software encoding", video),
            Check::new("playback", audio, "Playback", sound),
            Check::new("audio", audio, "Microphone", sound),
            Check::new(
                "isolation",
                Pending,
                "Display and input isolation",
                "The second desktop verifies its private screen, keyboard and mouse at startup.",
            ),
            Check::new(
                "clipboard",
                Pending,
                "Clipboard privacy",
                "The second desktop uses a separate clipboard on the private display.",
            ),
        ],
    )
}

/// No WTS IDs, account names, COM error strings, GPU identifiers or endpoint
/// names cross the console boundary, but for the speakers a repair asks about. Never infer isolation from discovery.
#[cfg(any(windows, test))]
struct Discovery {
    build: Option<u32>,
    edition: Option<workstation::Edition>,
    service: obstacles::Service,
    console: Option<bool>,
    children: Option<bool>,
    child_busy: Option<bool>,
    /// The open child session is the one the running check asked for.
    own_child: bool,
    listener: Option<bool>,
    /// What about Remote Desktop is not as Work needs it.
    listener_step: Option<RefusalStep>,
    remote_desktop: RemoteDesktop,
    /// Another program handles Remote Desktop.
    replaced: bool,
    routes: RouteChecks,
    sound: PcSound,
    controllers: Exposure,
    encoder: Option<&'static str>,
    clipboard: ClipboardPreflight,
}

/// Looked at only while Remote Desktop is off: what switching it on would mean.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Default)]
struct RemoteDesktop {
    /// A policy decides, and Rubylight never changes one.
    policy: bool,
    /// The firewall lets other PCs in to it.
    reachable: Option<bool>,
}

#[cfg(any(windows, test))]
impl Discovery {
    fn missing(&self) -> Option<services::WindowsRequirement> {
        services::windows_requirement(
            self.build,
            self.edition,
            self.service == obstacles::Service::Runs,
            self.encoder,
        )
    }

    fn listener_starting(&self) -> bool {
        self.listener.is_none()
            && matches!(
                self.listener_step,
                Some(RefusalStep::RemoteDesktopService | RefusalStep::RemoteDesktopListener)
            )
    }

    fn hints(&self) -> ProviderHints {
        ProviderHints {
            windows: true,
            missing: self.missing(),
            children: self.children,
            child_busy: self.child_busy,
            listener: self.listener,
            obstacles: obstacles::on_windows(self),
        }
    }

    #[cfg(windows)]
    fn read(h: &Shared) -> Self {
        use butterpollo_win_io::workstation::{ConnectionStatus, SessionProtocol, controllers};
        // Asked first: the check can end while Windows answers, and its session is gone by then.
        let own_child = services::check_opens_child(h);
        let session = workstation::inventory().ok();
        let console = session.as_ref().map(|snapshot| {
            snapshot.console_session_id == Some(snapshot.current_session_id)
                && snapshot.sessions.iter().any(|entry| {
                    entry.is_console_session
                        && entry.session_id == snapshot.current_session_id
                        && entry.connection_status == ConnectionStatus::Active
                        && entry.protocol == SessionProtocol::Console
                        && entry.belongs_to_console_account == Some(true)
                })
        });
        let children = session.as_ref().and_then(|s| s.child_sessions_enabled);
        let child_busy = session
            .as_ref()
            .filter(|s| s.child_session_id_known)
            .map(|s| s.child_session_id.is_some());
        let at_the_pc = console == Some(true);
        // None of these waits for another, and one of them takes as long as the rest together.
        let ((step, starting, remote_desktop), routes, sound, controllers, clipboard) =
            std::thread::scope(|looks| {
                let rdp = looks.spawn(|| {
                    let failure = workstation::rdp::check().err();
                    let starting = services::listener_starting(
                        h,
                        failure.as_ref().is_some_and(workstation::rdp::may_come_up),
                    );
                    let step = failure.map(|error| {
                        let fallback =
                        butterpollo_session::workstation::supervisor::RefusalReason::OwnerConsole;
                        workstation::refusal::classify(&error, fallback).step
                    });
                    let seen = if step == Some(Some(RefusalStep::RemoteDesktopOff)) {
                        RemoteDesktop {
                            policy: workstation::rdp::policy().is_some(),
                            reachable: butterpollo_win_io::firewall::remote_desktop_reachable()
                                .ok(),
                        }
                    } else {
                        RemoteDesktop::default()
                    };
                    (step, starting, seen)
                });
                let routes = looks.spawn(RouteChecks::observe);
                let sound = looks.spawn(|| PcSound::observe(&h.directory));
                let controllers = looks.spawn(move || {
                    if at_the_pc {
                        controllers::observe()
                    } else {
                        Exposure::Unknown
                    }
                });
                let clipboard = if at_the_pc {
                    workstation::supervisor::setup::clipboard_privacy_preflight()
                } else {
                    ClipboardPreflight::Unknown
                };
                (
                    rdp.join().unwrap(),
                    routes.join().unwrap(),
                    sound.join().unwrap(),
                    controllers.join().unwrap(),
                    clipboard,
                )
            });
        let encoder = services::work_encoder(h);
        Self {
            build: workstation::windows_build(),
            edition: workstation::windows_edition(),
            service: if workstation::changes::installed() {
                obstacles::Service::Runs
            } else if std::env::current_exe().is_ok_and(|exe| {
                exe.parent()
                    .is_some_and(butterpollo_win_io::service::installed_in)
            }) {
                obstacles::Service::Missing
            } else {
                obstacles::Service::Portable
            },
            console,
            children,
            child_busy,
            own_child,
            listener: (!starting).then_some(step.is_none()),
            listener_step: step.flatten(),
            remote_desktop,
            replaced: workstation::rdp::replacement_configured(),
            routes,
            sound,
            controllers,
            encoder,
            clipboard,
        }
    }

    fn checks(&self) -> Vec<Check> {
        use State::*;
        let (os, build) = match self.build {
            Some(n) if n >= 10240 => match self.edition {
                Some(workstation::Edition::Home) => (
                    Blocked,
                    format!(
                        "The second desktop hasn’t been verified on Windows Home build {n}, so use Games on this PC."
                    ),
                ),
                Some(edition) => {
                    let name = match edition {
                        workstation::Edition::Pro => "Pro",
                        workstation::Edition::Education => "Education",
                        workstation::Edition::Enterprise => "Enterprise",
                        workstation::Edition::Home => unreachable!(),
                    };
                    (
                        Pass,
                        format!(
                            "Windows {name}, build {n}. Sign-in and isolation are checked separately."
                        ),
                    )
                }
                None => (
                    Unknown,
                    format!("Windows build {n}. Compatibility with this edition is unconfirmed."),
                ),
            },
            Some(_) => (
                Blocked,
                "This feature targets Windows 10 and 11.".to_owned(),
            ),
            None => (Unknown, "The Windows build could not be read.".to_owned()),
        };
        let (console, sign_in) = match self.console {
            Some(true) => (Pass, "Rubylight is running in the active physical session."),
            Some(false) => (
                Blocked,
                "Sign in at the PC and open Rubylight in that session.",
            ),
            None => (
                Unknown,
                "Windows could not confirm the active sign-in. Check again at the PC.",
            ),
        };
        let (provider, reason) = match (self.children, self.child_busy, self.listener) {
            (Some(false), _, _) => (
                Blocked,
                "Windows doesn’t allow a second session beside yours yet.",
            ),
            (Some(true), Some(true), _) if self.own_child => {
                (Pass, "The supervised child session is running.")
            }
            (Some(true), Some(true), _) => (
                Blocked,
                "A child session is already in use. Rubylight will leave it running.",
            ),
            (Some(true), Some(false), None) if self.listener_starting() => {
                (Pending, "Checking the Windows session…")
            }
            (Some(true), Some(false), Some(true)) => (
                Pass,
                "The child session slot is free and the local Windows listener passed its checks. Windows may ask you to sign in at the PC if you used a smart card or signed in before child sessions were enabled.",
            ),
            (Some(true), Some(false), Some(false)) => (
                Blocked,
                "The local Windows listener could not be verified. Keep Network Level Authentication enabled.",
            ),
            _ => (
                Unknown,
                "Windows did not report whether an independent child session is available.",
            ),
        };
        let default_output = "Windows uses the virtual output as a default sound or communications device. The second desktop needs a dedicated output. Check the Windows sound defaults after other sessions end, then refresh.";
        let (playback, output) = match self.routes.playback {
            Ok(()) => (
                Pending,
                "Steam Streaming Speakers is available as a separate output. Rubylight checks the sound itself when the second desktop starts.",
            ),
            Err(
                PinRefusal::SharedEndpoint
                | PinRefusal::SharedContainer
                | PinRefusal::DefaultContainer,
            ) => (
                Blocked,
                "The virtual output shares a device with another audio endpoint. Playback needs a dedicated output.",
            ),
            Err(PinRefusal::Notification | PinRefusal::UnstableInventory) => (
                Blocked,
                "Audio devices changed during the check. Refresh after Windows finishes switching devices.",
            ),
            Err(PinRefusal::DefaultOutput) => (Blocked, default_output),
            Err(PinRefusal::RenderCandidate) => (
                Blocked,
                "The second desktop plays its sound through Steam Streaming Speakers, and Windows lists no such device that it could use. Install Steam and stream to a device once so Rubylight adds it, or turn off playback.",
            ),
            Err(_) => (
                Unknown,
                "Windows could not confirm a separate virtual output. Playback stays off.",
            ),
        };
        let (controllers, guidance) = match self.controllers {
            Exposure::Unrestricted => (
                Blocked,
                "A game controller on this PC has no Windows session restriction. An isolated background game could respond to local input.",
            ),
            Exposure::OtherSession => (
                Blocked,
                "Windows lists a game controller assigned to a different session. Rubylight cannot confirm who receives its input.",
            ),
            Exposure::UnmappedXinput => (
                Blocked,
                "Windows reports an Xbox-compatible controller. Rubylight cannot verify which session receives its input.",
            ),
            Exposure::Changed => (
                Blocked,
                "The controller list changed during the check. Refresh once the devices have settled.",
            ),
            Exposure::SessionScoped => (
                Pending,
                "Windows keeps the controllers of this PC to your own session. Rubylight checks this again for each background game.",
            ),
            Exposure::NoneVisible => (
                Pending,
                "Rubylight found no controller on this PC. It checks this again for each background game.",
            ),
            Exposure::Unknown => (
                Unknown,
                "Rubylight could not check controller access on the local Windows desktop.",
            ),
        };
        let (gpu, codec) = match self.encoder {
            Some("qsv") => (Pass, "Intel Quick Sync passed the host’s codec probe."),
            Some("amf") => (Pass, "AMD AMF passed the host’s codec probe."),
            Some("nvenc") => (Pass, "NVIDIA NVENC passed the host’s codec probe."),
            Some(_) => (
                Blocked,
                "No supported hardware encoder passed the host probe. Check the GPU driver and encoder settings.",
            ),
            None => (
                Unknown,
                "A finished hardware encoder probe is unavailable. Check again after startup.",
            ),
        };
        let (clipboard_state, clipboard_detail) = match self.clipboard {
            ClipboardPreflight::HistoryEnabled => (
                Blocked,
                "Windows Clipboard history is turned on for this account. Turn off Clipboard history and sync across devices before starting the second desktop.",
            ),
            ClipboardPreflight::RoamingEnabled => (
                Blocked,
                "Windows Clipboard sync across devices is turned on for this account. Turn off Clipboard history and sync before starting the second desktop.",
            ),
            ClipboardPreflight::BothEnabled => (
                Blocked,
                "Windows Clipboard history and sync across devices are turned on for this account. Turn both off before starting the second desktop.",
            ),
            ClipboardPreflight::Clear => (
                Pending,
                "Clipboard history and sync across devices are off, as the second desktop needs them. Rubylight checks this again when it starts.",
            ),
            // No switch is offered: what keeps the settings from being read, such as nobody being
            // signed in at the PC, keeps them from being changed too.
            ClipboardPreflight::Unknown => (
                Unknown,
                "Rubylight could not read the clipboard settings of this Windows account. Clipboard history and sync across devices must be off. Rubylight checks this when the second desktop starts.",
            ),
        };
        vec![
            Check::new("windows", os, "Windows build", build),
            Check::new("console", console, "Local sign-in", sign_in),
            Check::new("provider", provider, "Independent desktop", reason),
            Check::new("encoder", gpu, "Hardware encoding", codec),
            Check::new("playback", playback, "Playback only", output),
            Check::new(
                "audio",
                Pending,
                "Isolated microphone",
                "The second desktop gives the control its own private recording device, so this PC needs no virtual microphone. The route is checked when it starts.",
            ),
            Check::new(
                "controllers",
                controllers,
                "Background game controllers",
                guidance,
            ),
            Check::new(
                "isolation",
                Pending,
                "Display and input isolation",
                "The second desktop gets a screen, keyboard and mouse of its own. Rubylight checks them when it starts, before a device can connect.",
            ),
            Check::new(
                "clipboard",
                clipboard_state,
                "Clipboard privacy",
                clipboard_detail,
            ),
        ]
    }
}

fn refused(reason: AccessError) -> Response {
    match reason {
        AccessError::Conflict => error(
            StatusCode::CONFLICT,
            "Second desktop access changed, so check the latest permissions before saving again.",
        ),
        AccessError::Invalid => error(
            StatusCode::BAD_REQUEST,
            "Check the device and its second desktop permissions.",
        ),
        AccessError::Unavailable => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Second desktop permissions are unavailable, so check the PC’s profile and try again.",
        ),
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum SetupCommand {
    SaveSetup {
        expected_revision: Option<u64>,
        provisioning: WorkstationProvisioning,
    },
    Repair {
        repair_id: SetupRepairKind,
        /// The speakers the person said yes to, as the repair named them.
        #[cfg_attr(
            not(windows),
            allow(dead_code, reason = "only Windows has these repairs")
        )]
        #[serde(default)]
        speakers: Option<String>,
        /// The switches the person said yes to, as the page listed them.
        #[serde(default)]
        changes: Vec<Switch>,
    },
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum AgentCommandKind {
    Pause,
    Takeover,
    Approve { request_id: Option<String> },
    Deny,
    Reset,
}

fn parse_agent_command(body: &[u8]) -> Option<AgentCommandKind> {
    let val: Value = serde_json::from_slice(body).ok()?;
    let obj = val.as_object()?;
    let raw = match (obj.get("action"), obj.get("op")) {
        (Some(v), None) | (None, Some(v)) => v.as_str()?,
        _ => return None,
    };
    if raw == "approve_agent" {
        let request_id = match obj.len() {
            1 => None,
            2 => match obj.get("request_id")? {
                Value::Null => None,
                Value::String(s) => Some(s.clone()),
                _ => return None,
            },
            _ => return None,
        };
        return Some(AgentCommandKind::Approve { request_id });
    }
    if obj.len() != 1 {
        return None;
    }
    match raw {
        "pause_agent" => Some(AgentCommandKind::Pause),
        "takeover_agent" => Some(AgentCommandKind::Takeover),
        "deny_agent" => Some(AgentCommandKind::Deny),
        "reset_agent" => Some(AgentCommandKind::Reset),
        _ => None,
    }
}

/// Home polls this frequently. Read only the non-blocking local audience
/// snapshot. No device identities, policy reads or desktop discovery here.
pub(super) fn overview(h: &Shared) -> Option<Value> {
    let endpoint = h.workspaces.get()?;
    let control = endpoint.local_control()?;
    let mut value = json!({"enabled":true, "readiness":"unavailable"});
    if control.disconnect_pending() {
        value["emergency"] = json!("disconnecting");
    } else if control.requires_local_approval() {
        value["emergency"] = json!("approval_required");
    }
    if let Some(state) = control.try_state() {
        let phase = state.phase.console_name();
        value["phase"] = json!(phase);
        value["viewer_count"] = json!(state.viewers);
        value["readiness"] = if phase == "blocked" || services::needs_password(h) {
            json!("blocked")
        } else {
            json!("ready")
        };
        if let Some(port) = h.guest_net.browser_port() {
            value["port"] = json!(port);
        }
    }
    Some(value)
}

pub(super) fn agent_hud_json(h: &Shared) -> Option<Value> {
    use butterpollo_session::mcp_bridge::unix_time_ms;
    use rubylight_native_api::mcp_ipc::AgentState;
    let bridge = butterpollo_stream::mcp_bridge::active_bridge(h)?;
    let snap = bridge.dispatcher().effective_session_status(unix_time_ms());
    let hud = snap.hud;
    let len = hud.recent_actions.len();
    let tail_start = len.saturating_sub(5);
    let recent: Vec<Value> = hud.recent_actions[tail_start..]
        .iter()
        .map(|entry| {
            json!({
                "timestamp_ms": entry.timestamp_ms,
                "tool": entry.tool,
                "summary": entry.summary,
                "outcome": entry.outcome,
            })
        })
        .collect();
    let mut payload = json!({
        "enabled": hud.enabled,
        "reason": snap.control_reason,
        "remaining_seconds": snap.remaining_seconds,
        "signed_in": snap.signed_in || !snap.config.prefer_spectator_virtual_display,
        "active": hud.active,
        "paused": hud.paused,
        "awaiting_approval": hud.state == AgentState::AwaitingApproval,
        "killed": hud.state == AgentState::Killed,
        "state": hud.state,
        "hotkey": hud.takeover_hotkey,
        "takeover_hotkey_registered": bridge.panic_hotkey_registered(),
        "cooldown_remaining_ms": hud.cooldown_remaining_ms,
        "recent_actions": recent,
    });
    if let Some(req_id) = snap.pending_request_id {
        payload["pending_request_id"] = json!(req_id);
    }
    Some(payload)
}

fn attach_agent_hud(h: &Shared, value: &mut Value) {
    let Some(agent) = agent_hud_json(h) else {
        return;
    };
    value["agent"] = agent.clone();
    if let Some(session_obj) = value.get_mut("session").and_then(|s| s.as_object_mut()) {
        session_obj.insert("agent".to_owned(), agent);
    }
}

/// The request that ends the background game in its own Windows session.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndBackgroundGame {
    action: EndBackgroundGameAction,
    /// The game it means, as `background_game` names it. Without one, whichever runs.
    launch: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum EndBackgroundGameAction {
    StopBackgroundGame,
}

/// Whether a game can start in the background on this PC, and why not. The console locks the
/// switches for it by this answer, and a launch goes by the same one.
pub(super) fn background_start(h: &Shared) -> Value {
    if cfg!(target_os = "macos") {
        return json!({"open": false, "closed": "not_ready", "reason": "Background games aren't available on macOS yet."});
    }
    json!(mode::Offer::from(
        butterpollo_stream::workstation::games::closed(h)
    ))
}

/// Which device plays what in a Windows session of its own. The PC's owner
/// sees no window of it.
fn attach_background_game(h: &Shared, value: &mut Value) {
    let Some(games) = h.background_games.get() else {
        return;
    };
    value["background_isolated"] = json!(true);
    // Asked first: should another game begin right now, ending this one is refused.
    let launch = games.play();
    let Some(now) = games.status() else {
        if games.busy() {
            value["background_game"] = json!({ "step": "starting", "launch": launch });
        }
        return;
    };
    let device = h.paired.read().ok().and_then(|paired| {
        let client = paired.clients.iter().find(|c| c.uuid == now.device)?;
        Some(client.name.clone())
    });
    let app = now.app.and_then(|id| {
        let apps = h.apps.read().ok()?;
        Some(apps.iter().find(|app| app.id() == id)?.name.clone())
    });
    value["background_game"] = json!({ "device": device, "app": app, "step": now.step, "stuck": now.stuck, "launch": launch });
}

fn repair(kind: SetupRepairKind, blocker: Option<StartupBlocker>) -> Value {
    use SetupRepairKind::*;
    let mut action = SetupRepairAction::for_kind(kind);
    if kind == ConfigureApplications && blocker == Some(StartupBlocker::Setup) {
        action.title = "Review the second desktop setup".to_owned();
        action.detail = "The second desktop can't start with the saved setup. Check the approved applications, the shared folders and the port, then save it.".to_owned();
    }
    let summary = match kind {
        EnableChildSessions => "Enable Windows child sessions.".to_owned(),
        DisableClipboardSync => "Turn off clipboard history and cloud sync for the signed-in Windows account. Confirm to change both settings.".to_owned(),
        VerifyRdpListener => "Ask the PC administrator to verify Remote Desktop Services, Network Level Authentication and the local RDP listener on port 3389. Keep firewall protections in place.".to_owned(),
        ConfigureVirtualAudio => "The second desktop plays its sound through Steam Streaming Speakers. Enable it in the Windows sound settings without making it a default device, or turn off playback. The microphone needs no virtual device.".to_owned(),
        _ => action.detail,
    };
    json!({"id":kind,"label":action.title,"summary":summary,
        "requires_elevation":action.requires_elevation,"requires_restart":false,
        "automated":matches!(kind, RetryCleanup | AskForPassword | EnableChildSessions | DisableClipboardSync | ChangeWindows | RestorePcSpeakers | AddVirtualSpeakers | RevalidatePolicy)})
}

/// Open Setup only when the last start refused the saved setup itself (an application
/// that was moved, a taken port). Otherwise a new check can clear the refusal, but only
/// while Work is on and has something to open: the setup's own steps ask for both.
/// `None`: the setup could not be read, so nobody knows what it approves.
fn next_step(
    policy: Option<&WorkstationProvisioning>,
    blocker: Option<StartupBlocker>,
) -> Option<SetupRepairKind> {
    if blocker == Some(StartupBlocker::Setup) {
        return Some(SetupRepairKind::ConfigureApplications);
    }
    policy
        .is_none_or(|policy| {
            policy.enabled
                && (!policy.applications.is_empty()
                    || policy.presentation_default == PresentationMode::Desktop)
        })
        .then_some(SetupRepairKind::RevalidatePolicy)
}

/// Put the reason of the last refused start on the row it belongs to.
fn name_refusal(h: &Shared, local: bool, checks: &mut [Check]) {
    let readiness_msg = services::readiness(&h.directory);
    if !local && services::named(readiness_msg) == Some("password") {
        return;
    }
    let clipboard_already_blocked = checks
        .iter()
        .any(|c| c.id == "clipboard" && c.state == State::Blocked);
    match services::blocker(&h.directory) {
        Some(StartupBlocker::Clipboard) => {
            if let Some(row) = checks.iter_mut().find(|c| c.id == "clipboard") {
                row.state = State::Blocked;
                row.detail = readiness_msg.to_owned();
            }
        }
        Some(blocker @ (StartupBlocker::Audio | StartupBlocker::Microphone)) => {
            let target = if blocker == StartupBlocker::Audio
                && services::provisioning(h).unwrap_or_default().playback
            {
                "playback"
            } else {
                "audio"
            };
            if let Some(row) = checks.iter_mut().find(|c| c.id == target) {
                row.state = State::Blocked;
                row.detail = readiness_msg.to_owned();
            }
        }
        Some(StartupBlocker::Isolation) if !clipboard_already_blocked => {
            if let Some(row) = checks.iter_mut().find(|c| c.id == "isolation") {
                row.state = State::Blocked;
                row.detail = readiness_msg.to_owned();
            }
        }
        Some(StartupBlocker::Provider | StartupBlocker::Setup) => {
            if let Some(provider) = checks.iter_mut().find(|c| c.id == "provider") {
                // A stale refusal must not replace the live listener check.
                #[cfg(any(windows, test))]
                if provider.state == State::Pending {
                    return;
                }
                provider.state = State::Blocked;
                // Two sentences in one text are found in no language's list.
                provider.detail = readiness_msg.to_owned();
            }
        }
        _ => {}
    }
}

fn enrich(
    h: &Shared,
    local: bool,
    value: &mut Value,
    discovery: ProviderHints,
    guidance: Option<SetupRepairKind>,
) -> Result<(), AccessError> {
    use SetupRepairKind::*;
    let (base, extra) = services::host_reserved_ports(h).map_err(|_| AccessError::Unavailable)?;
    value["host_base_port"] = json!(base);
    value["reserved_ports"] = json!(extra);
    // Sample before reading so a racing save can only make this view stale.
    value["provisioning_revision"] = json!(services::provisioning_revision(h));
    let configured = services::provisioning(h);
    let (mut state, mut message) = services::setup_state(h);
    // A successful check may have registered a kept desktop during discovery.
    // Read the actual phase, cleanup and access together before interpreting its journal.
    let runtime = h.work_runtime.get();
    if value["session"].is_null()
        && let Some(runtime) = &runtime
    {
        let status = runtime
            .management(h, Management::Status)
            .map_err(|_| AccessError::Unavailable)?;
        value
            .as_object_mut()
            .ok_or(AccessError::Unavailable)?
            .extend(status.as_object().ok_or(AccessError::Unavailable)?.clone());
    }
    // A new check says nothing new while one runs.
    let answers = state != "checking";
    if let Err(reason) = configured.as_ref() {
        state = "blocked";
        message = (*reason).into();
    }
    let open = matches!(
        value["session"]["phase"].as_str(),
        Some("starting" | "active" | "detached" | "ending")
    );
    let recovery = services::cleanup_pending(h, open) || value["repair"]["id"] == "retry_cleanup";
    let isolation_lost = !recovery && value["session"]["phase"] == "blocked";
    if recovery {
        state = "blocked";
        message =
            "Second desktop cleanup is pending. Retry cleanup to check the changes it made.".into();
        value["repair"] = repair(RetryCleanup, None);
    } else if isolation_lost {
        state = "blocked";
        message = "The second desktop stopped because a session isolation check failed. Verify the child session and its devices.".into();
    }
    let blocker = services::blocker(&h.directory);
    let next = answers
        .then(|| next_step(configured.as_ref().ok(), blocker))
        .flatten();
    let unreadable = configured.as_ref().err().copied();
    let policy = configured.unwrap_or_default();
    if runtime.is_some() && state == "unconfigured" {
        state = "ready";
        message = "The second desktop is ready.".into();
    }
    let caps = runtime
        .as_ref()
        .map(|r| r.capabilities())
        .unwrap_or_default();
    if let Some(port) = h.guest_net.browser_port() {
        value["browser_port"] = json!(port);
    }
    #[cfg(target_os = "linux")]
    {
        use butterpollo_win_io::workstation::{
            approval, identity::ApprovedExecutable, supervisor::setup,
        };
        let audio = setup::installed(true);
        value["provisionable"] = json!({
            "desktop_presentation":setup::installed(false),
            "playback":audio, "microphone":audio, "local_approval":approval::available(),
            "terminal": ApprovedExecutable::terminal_available(),
        });
    }
    value["capabilities"] = json!({
        "wheel_input":caps.wheel_input, "pen_input":caps.pen_input, "security_key":caps.security_key,
        "clipboard_image":caps.clipboard_image,"files_download":caps.files_download,
        "multi_app":caps.multi_app,"microphone":cfg!(windows) || caps.microphone,"desktop_presentation":caps.desktop_presentation
    });
    let mut setup = json!(policy);
    for (i, app) in policy.applications.iter().enumerate() {
        setup["applications"][i]["name"] = json!(app.name);
    }
    value["provisioning"] = setup;
    value["left_out"] = services::left_out(h)
        .into_iter()
        .map(|app| json!({ "id": app.id, "reason": app.reason.map(Refusal::code) }))
        .collect();
    value["setup_state"] = json!(state);
    // Where the question for the Windows password stands, while a check asks for it.
    if local
        && state == "checking"
        && let Some(asking) = services::asking(h)
    {
        value["asking"] = json!(asking.code());
    }
    value["setup_message"] = json!(message);
    let refusal = if recovery {
        Some("cleanup")
    } else if isolation_lost {
        Some("check")
    } else {
        unreadable
            .or_else(|| Some(services::readiness(&h.directory)))
            .and_then(services::named)
    };
    if !local && refusal == Some("password") {
        value["setup_message"] = json!(obstacles::AT_THE_PC);
    }
    use services::WindowsRequirement;
    if matches!(
        discovery.missing,
        Some(
            WindowsRequirement::Version | WindowsRequirement::Edition | WindowsRequirement::Service
        )
    ) {
        // A stale refusal, a legacy repair or even a previous setup must not add
        // a Windows button to a PC that cannot run Work.
        value["obstacles"] = json!(discovery.obstacles);
        value["one_press"] = Value::Null;
        // Cleaning up an existing session must remain available, even after a downgrade.
        if !recovery {
            value.as_object_mut().unwrap().remove("repair");
        }
        // A legacy console may explicitly request instructions. This is a read-only
        // reply to that request, never an offer on the setup page.
        if let Some(kind) = guidance {
            value["repair"] = repair(kind, blocker);
        }
        return Ok(());
    }
    let without = services::without(h);
    let mut list = obstacles::list(
        discovery.obstacles,
        &obstacles::Work {
            policy: &policy,
            unreadable: unreadable.is_some(),
            ready: state == "ready",
            open,
            game: h
                .background_games
                .get()
                .is_some_and(|games| games.busy() || games.status().is_some()),
            refusal: refusal.map(|id| (id, message.clone())),
            without,
            programs: services::left_out(h)
                .into_iter()
                .map(|app| app.name)
                .collect(),
            folders: services::missing_folders(&policy),
        },
    );
    if discovery.missing.is_some() {
        obstacles::without_windows_changes(&mut list);
    }
    if !local {
        obstacles::at_the_pc_only(&mut list);
    }
    value["one_press"] = json!(obstacles::one_press(&list));
    value["obstacles"] = json!(list);
    match services::changed_in_windows(h) {
        Ok(made) => value["changed_in_windows"] = json!(made),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
            value["setup_state"] = json!("checking");
            value["setup_message"] = json!("Checking the Windows session…");
        }
        Err(error) => {
            tracing::warn!(%error, "could not read the changes Work made in Windows");
            value["setup_state"] = json!("blocked");
            value["setup_message"] = json!(services::NOTE_ERROR);
        }
    }
    if let Some(kind) = guidance {
        let action = repair(kind, blocker);
        value["setup_message"] = action["summary"].clone();
        value["repair"] = action;
    }
    let value_has_session = matches!(
        value["session"]["phase"].as_str(),
        Some("active" | "detached")
    );
    let mut clipboard_blocked = false;
    let mut opens_setup = false;
    if let Some(checks) = value["checks"].as_array_mut() {
        for row in checks.iter_mut() {
            // What only a start answers has nothing to repair yet.
            let pending = row["state"] == json!("pending");
            let kind = match row["id"].as_str() {
                Some("provider") if recovery => {
                    row["state"] = json!("blocked");
                    row["detail"] = json!(message);
                    RetryCleanup
                }
                Some("provider") if discovery.children == Some(false) => EnableChildSessions,
                Some("provider") if discovery.listener == Some(false) => VerifyRdpListener,
                Some("provider")
                    if state == "ready"
                        && discovery.child_busy == Some(true)
                        && value_has_session =>
                {
                    row["state"] = json!("pass");
                    row["detail"] = json!("The supervised child session is running.");
                    continue;
                }
                Some("provider") if pending => continue,
                Some("provider") if runtime.is_none() && row["state"] != json!("pass") => {
                    match next {
                        Some(kind) => kind,
                        None => continue,
                    }
                }
                Some("provider") => continue,
                // Nobody knows whether Work uses sound at all. A refused start keeps its reason.
                Some(id @ ("playback" | "audio"))
                    if unreadable.is_some() && (pending || id == "playback") =>
                {
                    row["state"] = json!("unknown");
                    row["detail"] = json!(
                        "Rubylight could not read the saved setup, so it does not know whether the second desktop uses this."
                    );
                    continue;
                }
                Some("playback") if !policy.playback => {
                    row["state"] = json!("pass");
                    row["detail"] = json!("Playback is off.");
                    continue;
                }
                // Work opened without it, whatever the PC looks like by now.
                Some("playback") if state == "ready" && without.playback.is_some() => {
                    row["state"] = json!("blocked");
                    row["detail"] = json!(obstacles::NO_SOUND);
                    continue;
                }
                Some("audio")
                    if state == "ready" && policy.microphone && without.microphone.is_some() =>
                {
                    row["state"] = json!("blocked");
                    row["detail"] = json!(obstacles::NO_MICROPHONE);
                    continue;
                }
                Some("playback") if state == "ready" => {
                    row["state"] = json!("pass");
                    row["detail"] =
                        json!("The second desktop verified its isolated playback route.");
                    continue;
                }
                Some("audio")
                    if !discovery.windows
                        && !policy.microphone
                        && unreadable.is_none()
                        && !matches!(
                            blocker,
                            Some(StartupBlocker::Audio | StartupBlocker::Microphone)
                        ) =>
                {
                    row["state"] = json!("pass");
                    row["detail"] = json!("Microphone forwarding is off.");
                    continue;
                }
                Some("audio") => {
                    // Work without a microphone can be refused over sound too: keep that reason.
                    if !pending {
                        continue;
                    }
                    if !policy.microphone {
                        row["state"] = json!("pass");
                        row["detail"] = json!("Microphone forwarding is off.");
                    } else if state == "ready" {
                        row["state"] = json!("pass");
                        row["detail"] =
                            json!("The second desktop verified its isolated microphone route.");
                    }
                    continue;
                }
                Some("playback") if pending => continue,
                Some("playback") if discovery.windows => ConfigureVirtualAudio,
                Some("playback") => continue,
                Some("clipboard" | "isolation") if state == "ready" => {
                    row["state"] = json!("pass");
                    row["detail"] = json!("Checked when the second desktop started.");
                    continue;
                }
                Some("clipboard") if discovery.windows && row["state"] == json!("blocked") => {
                    DisableClipboardSync
                }
                Some("isolation") => {
                    if isolation_lost {
                        row["state"] = json!("blocked");
                        row["detail"] = json!(message);
                    }
                    // A refused setup is named on the row of the independent desktop.
                    if next != Some(RevalidatePolicy) {
                        continue;
                    }
                    RevalidatePolicy
                }
                // With Work off, or perhaps off, a new check ends before it asks the encoder.
                Some("encoder")
                    if row["state"] != json!("pass")
                        && next == Some(RevalidatePolicy)
                        && unreadable.is_none() =>
                {
                    RevalidatePolicy
                }
                _ => continue,
            };
            if discovery.missing.is_some()
                && matches!(
                    kind,
                    EnableChildSessions
                        | DisableClipboardSync
                        | VerifyRdpListener
                        | ConfigureVirtualAudio
                )
            {
                continue;
            }
            row["repair"] = repair(kind, blocker);
        }
        clipboard_blocked = checks
            .iter()
            .any(|row| row["id"] == json!("clipboard") && row["state"] == json!("blocked"));
        opens_setup = checks
            .iter()
            .any(|row| row["repair"]["id"] == json!(ConfigureApplications));
    }
    if discovery.missing.is_none() && value.get("repair").is_none() && state != "ready" {
        // The row of the independent desktop can have a repair of its own that comes first.
        if next == Some(ConfigureApplications) && !opens_setup {
            value["repair"] = repair(ConfigureApplications, blocker);
        } else if discovery.children == Some(false) {
            value["repair"] = repair(EnableChildSessions, blocker);
        } else if discovery.windows && clipboard_blocked {
            value["repair"] = repair(DisableClipboardSync, blocker);
        }
    }
    Ok(())
}

/// One app of the list, as the console shows it. An app without a path can't be approved.
#[cfg(windows)]
fn store_app(app: &StoreApp) -> Value {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    json!({
        "name": app.name,
        "path": app.path,
        "icon": app
            .icon
            .as_ref()
            .map(|png| format!("data:image/png;base64,{}", STANDARD.encode(png))),
        "unsupported": app.unsupported.map(Unsupported::code),
    })
}

/// Read when the person opens the list, never with the page: it asks Windows for every package.
pub(super) async fn store_apps(method: Method) -> Response {
    if method != Method::GET {
        return error(StatusCode::METHOD_NOT_ALLOWED, "GET required");
    }
    #[cfg(not(windows))]
    return error(StatusCode::NOT_FOUND, "Store apps require Windows");
    #[cfg(windows)]
    match tokio::task::spawn_blocking(workstation::store_apps::list).await {
        Ok(Ok(apps)) => {
            let apps: Vec<_> = apps.iter().map(store_app).collect();
            response(StatusCode::OK, json!({ "apps": apps }))
        }
        Ok(Err(cause)) => {
            tracing::warn!("the apps from the Microsoft Store can't be listed: {cause:#}");
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Windows did not list the apps from the Microsoft Store. Sign in at the PC, then try again.",
            )
        }
        Err(_) => refused(AccessError::Unavailable),
    }
}

/// A console login alone is insufficient, including one on loopback in a stream.
async fn check_grant(h: &Shared, revision: u64, id: &str, grant: Grant) -> Result<(), Response> {
    if !grant.has_dependencies_met() {
        return Err(refused(AccessError::Invalid));
    }
    if !grant.whole_desktop {
        return Ok(());
    }
    // A disconnected console drops its end even while the modal task is blocked.
    let caller = std::sync::Arc::new(());
    let pending = std::sync::Arc::downgrade(&caller);
    let (h, id) = (h.clone(), id.to_owned());
    match tokio::task::spawn_blocking(move || confirm_desktop(&h, revision, &id, grant, pending))
        .await
    {
        Ok(Ok(DesktopConsent::Allowed)) => Ok(()),
        Ok(Ok(DesktopConsent::CoolingDown)) => Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "The PC declined. Wait 60 seconds before asking again.",
        )),
        Ok(Err(AccessError::Invalid)) => Err(error(
            StatusCode::FORBIDDEN,
            "Second desktop access denied.",
        )),
        Ok(Err(reason)) => Err(refused(reason)),
        Err(_) => Err(refused(AccessError::Unavailable)),
    }
}

pub(super) async fn handle(
    h: Shared,
    local: bool,
    mut method: Method,
    mut body: Bytes,
) -> Response {
    if cfg!(target_os = "macos") {
        if method != Method::GET || !body.is_empty() {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                butterpollo_stream::workstation::MACOS_UNAVAILABLE,
            );
        }
        let (_, checks) = discover(&h);
        return response(
            StatusCode::OK,
            json!({
                "enabled": false, "checks": checks, "background_start": background_start(&h),
                "setup_state": "blocked", "setup_message": butterpollo_stream::workstation::MACOS_UNAVAILABLE,
            }),
        );
    }
    let mut guidance = None;
    if method == Method::POST
        && body.len() <= 1024
        && let Some(cmd) = parse_agent_command(&body)
    {
        use butterpollo_session::mcp_bridge::{AgentActionError, unix_time_ms};
        let Some(bridge) = butterpollo_stream::mcp_bridge::active_bridge(&h) else {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "The host MCP bridge is not active.",
            );
        };
        // Approve may first add a virtual display, which takes seconds.
        let applied = tokio::task::spawn_blocking(move || -> Result<(), AgentActionError> {
            let now_ms = unix_time_ms();
            match cmd {
                AgentCommandKind::Pause => {
                    let _ = bridge.note_human_input(now_ms);
                }
                AgentCommandKind::Takeover => {
                    let _ = bridge.human_takeover(now_ms);
                }
                AgentCommandKind::Approve { request_id } => {
                    bridge
                        .dispatcher()
                        .approve_local_for_request(request_id.as_deref().unwrap_or(""), now_ms)?;
                }
                AgentCommandKind::Deny => {
                    let _ = bridge.deny_local(now_ms);
                }
                AgentCommandKind::Reset => bridge.reset_kill_local(),
            }
            Ok(())
        })
        .await;
        match applied {
            Ok(Ok(())) => {}
            Ok(Err(AgentActionError::Disabled)) => {
                return error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Host AI agent control is disabled.",
                );
            }
            Ok(Err(AgentActionError::Conflict(msg))) => return error(StatusCode::CONFLICT, &msg),
            Ok(Err(AgentActionError::Internal(msg))) => {
                return error(StatusCode::SERVICE_UNAVAILABLE, &msg);
            }
            Err(_) => return refused(AccessError::Unavailable),
        }
        method = Method::GET;
        body = Bytes::new();
    }
    if method == Method::POST
        && body.len() <= 1024
        && let Ok(EndBackgroundGame {
            launch,
            action: EndBackgroundGameAction::StopBackgroundGame,
        }) = serde_json::from_slice(&body)
    {
        let host = h.clone();
        // Closing waits for the game and its Windows session.
        let ended = tokio::task::spawn_blocking(move || {
            let Some(games) = host.background_games.get() else {
                return true;
            };
            let Some(launch) = launch else {
                games.stop(End::Interrupted);
                return true;
            };
            games.stop_play(&launch, End::Interrupted) || !games.busy()
        })
        .await;
        match ended {
            Ok(true) => {}
            Ok(false) => return error(StatusCode::CONFLICT, &Stale::Replaced.to_string()),
            Err(_) => return refused(AccessError::Unavailable),
        }
        method = Method::GET;
        body = Bytes::new();
    }
    if method == Method::POST
        && body.len() <= MAX_POLICY_BYTES + 1024
        && let Ok(command) = serde_json::from_slice::<SetupCommand>(&body)
    {
        use SetupRepairKind::*;
        if !local
            && matches!(
                command,
                SetupCommand::Repair {
                    repair_id: AskForPassword,
                    ..
                }
            )
        {
            return error(StatusCode::FORBIDDEN, obstacles::AT_THE_PC);
        }
        #[cfg(target_os = "linux")]
        if matches!(
            command,
            SetupCommand::Repair {
                repair_id: EnableChildSessions
                    | AskForPassword
                    | DisableClipboardSync
                    | ChangeWindows
                    | VerifyRdpListener
                    | ConfigureVirtualAudio
                    | RestorePcSpeakers
                    | AddVirtualSpeakers,
                ..
            }
        ) {
            return refused(AccessError::Invalid);
        }
        if let SetupCommand::Repair {
            repair_id: kind @ (VerifyRdpListener | ConfigureVirtualAudio | ConfigureApplications),
            ..
        } = &command
        {
            guidance = Some(*kind);
        }
        let host = h.clone();
        let result = tokio::task::spawn_blocking(move || match command {
            SetupCommand::SaveSetup {
                provisioning,
                expected_revision,
            } => services::configure(&host, Some(provisioning), None, expected_revision),
            SetupCommand::Repair {
                repair_id: VerifyRdpListener | ConfigureVirtualAudio | ConfigureApplications,
                ..
            } => Ok(()),
            #[cfg(windows)]
            SetupCommand::Repair {
                repair_id: kind @ (RestorePcSpeakers | AddVirtualSpeakers),
                speakers,
                ..
            } => services::repair_sound(&host, kind, speakers.as_deref()),
            SetupCommand::Repair {
                repair_id: ChangeWindows,
                changes,
                ..
            } => services::change_windows(&host, &changes),
            SetupCommand::Repair { repair_id, .. } => {
                services::configure(&host, None, Some(repair_id), None)
            }
        })
        .await;
        match result {
            Ok(Ok(())) => {
                method = Method::GET;
                body = Bytes::new();
            }
            Ok(Err(services::STALE_SETUP)) => {
                return error(StatusCode::CONFLICT, services::STALE_SETUP);
            }
            Ok(Err(message)) => return error(StatusCode::BAD_REQUEST, message),
            Err(_) => return refused(AccessError::Unavailable),
        }
    }
    if let Some(runtime) = h.work_runtime.get() {
        let op = match method {
            Method::GET if body.is_empty() => Management::Status,
            Method::GET => return refused(AccessError::Invalid),
            Method::POST if body.len() > 16 * 1024 => {
                return error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "The Work request is too large.",
                );
            }
            Method::POST => match serde_json::from_slice(&body) {
                Ok(op) => op,
                Err(_) => return refused(AccessError::Invalid),
            },
            _ => return error(StatusCode::METHOD_NOT_ALLOWED, "Use GET or POST."),
        };
        if let Management::Grant {
            expected_revision,
            id,
            grant,
        } = &op
            && let Err(response) = check_grant(&h, *expected_revision, id, *grant).await
        {
            return response;
        }
        let ending = runtime.clone();
        let status = matches!(op, Management::Status);
        let result = tokio::task::spawn_blocking(move || {
            let mut value = runtime.management(&h, op)?;
            if status {
                let (discovery, checks) = discover(&h);
                value["checks"] = json!(checks);
                enrich(&h, local, &mut value, discovery, guidance)
                    .map_err(|_| rubylight_native_api::error::ErrorCode::Internal)?;
                let config = h
                    .config
                    .read()
                    .map_err(|_| rubylight_native_api::error::ErrorCode::Internal)?;
                value["background_mode"] = json!(match mode::parse(config.get(mode::KEY, "")) {
                    Ok(Mode::Workstation) => "workstation",
                    Ok(Mode::Nucleus) => "coop_helper",
                    Err(_) => "invalid",
                });
                drop(config);
                value["background_start"] = background_start(&h);
                attach_background_game(&h, &mut value);
                attach_agent_hud(&h, &mut value);
            }
            Ok::<_, rubylight_native_api::error::ErrorCode>(value)
        })
        .await;
        use rubylight_native_api::error::ErrorCode;
        // Asked once: the End can be over a moment later.
        if matches!(result, Ok(Err(ErrorCode::SessionBusy)))
            && let Some(why) = ending.ending_why()
        {
            return error(StatusCode::CONFLICT, why);
        }
        return match result {
            Ok(Ok(value)) => response(StatusCode::OK, value),
            Ok(Err(ErrorCode::RevisionConflict | ErrorCode::NotSessionOwner)) => {
                refused(AccessError::Conflict)
            }
            Ok(Err(ErrorCode::InvalidRequest | ErrorCode::InvalidValue)) => {
                refused(AccessError::Invalid)
            }
            Ok(Err(ErrorCode::PermissionRequired)) => {
                error(StatusCode::FORBIDDEN, "Second desktop access denied.")
            }
            _ => refused(AccessError::Unavailable),
        };
    }
    let update = match method {
        Method::GET if body.is_empty() => None,
        Method::GET => return error(StatusCode::BAD_REQUEST, "The setup check takes no body."),
        Method::POST if body.len() > 16 * 1024 => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "The Work permissions request is too large.",
            );
        }
        Method::POST => match serde_json::from_slice::<Update>(&body) {
            Ok(request) => Some(request),
            Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid Work permissions request."),
        },
        _ => return error(StatusCode::METHOD_NOT_ALLOWED, "Use GET or POST."),
    };
    if let Some(Update::Grant {
        expected_revision,
        id,
        grant,
    }) = &update
        && let Err(response) = check_grant(&h, *expected_revision, id, *grant).await
    {
        return response;
    }
    let result = tokio::task::spawn_blocking(move || -> Result<Value, AccessError> {
        let Some(request) = update else {
            let (discovery, mut checks) = discover(&h);
            name_refusal(&h, local, &mut checks);
            let background_mode = {
                let config = h.config.read().map_err(|_| AccessError::Unavailable)?;
                match mode::parse(config.get(mode::KEY, "")) {
                    Ok(Mode::Workstation) => "workstation",
                    Ok(Mode::Nucleus) => "coop_helper",
                    Err(_) => "invalid",
                }
            };
            let paired = h.paired.read().map_err(|_| AccessError::Unavailable)?;
            let access = h.work_access.snapshot(&paired.clients)?;
            // The installed provider has not completed verification.
            drop(paired);
            let mut value = json!({
                "enabled": false, "checks": checks, "access": access,
                "background_mode": background_mode, "background_start": background_start(&h),
            });
            enrich(&h, local, &mut value, discovery, guidance)?;
            attach_agent_hud(&h, &mut value);
            return Ok(value);
        };
        // Keep the pairing list stable through the compare-and-swap. Never
        // hold the pairing lock during provider teardown.
        let paired = h.paired.read().map_err(|_| AccessError::Unavailable)?;
        let (access, change) = h.work_access.update_with_target(&paired.clients, request)?;
        drop(paired);
        if let Some(live) = h.workspaces.get()
            && !match change {
                AccessChange::Device(device) => live.invalidate(Some(&device)),
                AccessChange::All => live.invalidate(None),
                AccessChange::Profile => true,
            }
        {
            // The grant is already saved. Never replay a mutation or claim
            // that an interrupted cleanup succeeded.
            return Err(AccessError::Unavailable);
        }
        Ok(json!(access))
    })
    .await;
    match result {
        Ok(Ok(value)) => response(StatusCode::OK, value),
        Ok(Err(reason)) => refused(reason),
        Err(_) => refused(AccessError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_session::workstation::setup;

    /// Nothing streams, and Steam's speakers are there beside the PC's own.
    fn quiet_pc() -> PcSound {
        PcSound {
            streaming: false,
            speakers: Some("Desk speakers".into()),
            virtual_speakers: butterpollo_win_io::audio_route::work::VirtualSpeakers::Ready,
        }
    }

    fn unavailable() -> Discovery {
        Discovery {
            build: None,
            edition: None,
            service: obstacles::Service::Runs,
            console: None,
            children: None,
            child_busy: None,
            own_child: false,
            listener: None,
            listener_step: None,
            remote_desktop: RemoteDesktop::default(),
            replaced: false,
            routes: RouteChecks {
                playback: Err(PinRefusal::Unknown),
            },
            sound: quiet_pc(),
            controllers: Exposure::Unknown,
            encoder: None,
            clipboard: ClipboardPreflight::Unknown,
        }
    }

    #[test]
    #[cfg(windows)]
    fn a_store_app_is_listed_with_its_icon_or_with_the_reason_it_can_not_open() {
        let paint = StoreApp {
            name: "Paint".into(),
            path: Some(r"C:\Program Files\WindowsApps\Microsoft.Paint_11.0.0.0_x64__8wekyb3d8bbwe\mspaint.exe".into()),
            icon: Some(b"\x89PNG".to_vec()),
            unsupported: None,
        };
        let row = store_app(&paint);
        assert_eq!(row["name"], "Paint");
        assert_eq!(row["path"], json!(paint.path));
        assert_eq!(row["icon"], "data:image/png;base64,iVBORw==");
        assert_eq!(row["unsupported"], Value::Null);
        let calculator = StoreApp {
            name: "Calculator".into(),
            path: None,
            icon: None,
            unsupported: Some(Unsupported::SharedWindow),
        };
        assert_eq!(
            store_app(&calculator),
            json!({"name": "Calculator", "path": null, "icon": null, "unsupported": "shared_window"})
        );
    }

    #[test]
    fn clipboard_preflight_blocks_when_history_or_roaming_is_enabled_and_stays_pending_when_clear()
    {
        for (preflight, expected_state, needle) in [
            (
                ClipboardPreflight::HistoryEnabled,
                State::Blocked,
                "Clipboard history is turned on",
            ),
            (
                ClipboardPreflight::RoamingEnabled,
                State::Blocked,
                "sync across devices is turned on",
            ),
            (
                ClipboardPreflight::BothEnabled,
                State::Blocked,
                "history and sync across devices are turned on",
            ),
            (ClipboardPreflight::Clear, State::Pending, "are off"),
            (
                ClipboardPreflight::Unknown,
                State::Unknown,
                "could not read",
            ),
        ] {
            let mut d = unavailable();
            d.clipboard = preflight;
            let row = d
                .checks()
                .into_iter()
                .find(|c| c.id == "clipboard")
                .unwrap();
            assert_eq!(row.state, expected_state);
            assert!(row.detail.contains(needle));
        }
    }

    #[test]
    fn windows_build_alone_never_confirms_edition_compatibility() {
        let mut d = unavailable();
        d.build = Some(26100);
        assert_eq!(d.checks()[0].state, State::Unknown);
        d.edition = Some(workstation::Edition::Home);
        assert_eq!(d.checks()[0].state, State::Blocked);
        assert!(d.checks()[0].detail.contains("Windows Home"));
        d.edition = Some(workstation::Edition::Education);
        assert_eq!(d.checks()[0].state, State::Pass);
        assert!(d.checks()[0].detail.contains("Windows Education"));
        d.edition = Some(workstation::Edition::Enterprise);
        assert_eq!(d.checks()[0].state, State::Pass);
        d.build = Some(9600);
        assert_eq!(d.checks()[0].state, State::Blocked);
    }

    #[test]
    fn controller_discovery_explains_blockers_without_claiming_private_input() {
        for (exposure, state, detail) in [
            (Exposure::Unknown, State::Unknown, "could not check"),
            (Exposure::Changed, State::Blocked, "changed"),
            (Exposure::Unrestricted, State::Blocked, "local input"),
            (Exposure::OtherSession, State::Blocked, "different session"),
            (Exposure::UnmappedXinput, State::Blocked, "which session"),
            (Exposure::NoneVisible, State::Pending, "no controller"),
            (
                Exposure::SessionScoped,
                State::Pending,
                "for each background game",
            ),
        ] {
            let mut d = unavailable();
            d.controllers = exposure;
            let row = d
                .checks()
                .into_iter()
                .find(|c| c.id == "controllers")
                .unwrap();
            assert_eq!(row.state, state);
            assert!(row.detail.contains(detail));
        }
    }

    #[test]
    fn a_blocked_output_names_the_device_or_its_conflict() {
        let mut d = unavailable();
        for (result, state, guidance) in [
            (Ok(()), State::Pending, "Steam Streaming Speakers"),
            (
                Err(PinRefusal::RenderCandidate),
                State::Blocked,
                "Steam Streaming Speakers",
            ),
            (
                Err(PinRefusal::SharedContainer),
                State::Blocked,
                "dedicated output",
            ),
            (
                Err(PinRefusal::SharedEndpoint),
                State::Blocked,
                "dedicated output",
            ),
            (
                Err(PinRefusal::DefaultOutput),
                State::Blocked,
                "default sound or communications device",
            ),
            (Err(PinRefusal::Notification), State::Blocked, "Refresh"),
            (Err(PinRefusal::Inventory), State::Unknown, "stays off"),
        ] {
            d.routes.playback = result;
            let checks = d.checks();
            let row = checks.iter().find(|row| row.id == "playback").unwrap();
            assert_eq!(row.state, state);
            assert!(row.detail.contains(guidance), "{}", row.detail);
        }
    }

    #[test]
    fn local_audio_devices_never_block_the_private_microphone() {
        let mut d = unavailable();
        for result in [
            Ok(()),
            Err(PinRefusal::SharedContainer),
            Err(PinRefusal::DefaultMicrophone),
            Err(PinRefusal::Unknown),
        ] {
            d.routes.playback = result;
            let checks = d.checks();
            let check = |id| checks.iter().find(|row| row.id == id).unwrap();
            // Pending, never passed: only a started Work session proves it.
            assert_eq!(check("audio").state, State::Pending);
            assert!(check("audio").detail.contains("no virtual microphone"));
        }
    }

    #[test]
    fn a_refused_start_opens_setup_only_when_setup_has_to_change() {
        use SetupRepairKind::{ConfigureApplications, RevalidatePolicy};
        let next_step =
            |policy: &WorkstationProvisioning, blocker| next_step(Some(policy), blocker);
        let mut policy = WorkstationProvisioning::default();
        // The setup's own step asks for an application. A check would end before it began.
        assert_eq!(next_step(&policy, None), None);
        policy.enabled = true;
        assert_eq!(next_step(&policy, None), None);
        policy.presentation_default = PresentationMode::Desktop;
        assert_eq!(next_step(&policy, None), Some(RevalidatePolicy));
        policy.presentation_default = PresentationMode::Apps;
        policy.applications.push(
            serde_json::from_value(json!({"id":1,"name":"Editor","path":"C:\\Editor.exe"}))
                .unwrap(),
        );
        for blocker in [StartupBlocker::Provider, StartupBlocker::Isolation] {
            assert_eq!(next_step(&policy, Some(blocker)), Some(RevalidatePolicy));
        }
        // Editor.exe was moved, or another program took the Work port.
        assert_eq!(
            next_step(&policy, Some(StartupBlocker::Setup)),
            Some(ConfigureApplications)
        );
        // Work is off, and one is approved: the next step is to turn it on.
        policy.enabled = false;
        assert_eq!(next_step(&policy, None), None);
    }

    #[test]
    fn disabled_unknown_and_occupied_providers_are_distinct() {
        let mut d = unavailable();
        assert_eq!(d.checks()[2].state, State::Unknown);
        d.children = Some(false);
        assert_eq!(d.checks()[2].state, State::Blocked);
        assert!(d.checks()[2].detail.contains("second session"));
        d.children = Some(true);
        d.child_busy = Some(true);
        d.listener = Some(true);
        assert!(d.checks()[2].detail.contains("already in use"));
        d.child_busy = Some(false);
        d.listener = Some(false);
        assert_eq!(d.checks()[2].state, State::Blocked);
    }

    #[test]
    fn successful_discovery_never_promotes_audio_or_input_to_verified() {
        for encoder in ["amf", "nvenc", "qsv"] {
            let d = Discovery {
                build: Some(26100),
                edition: Some(workstation::Edition::Pro),
                service: obstacles::Service::Runs,
                console: Some(true),
                children: Some(true),
                child_busy: Some(false),
                own_child: false,
                listener: Some(true),
                remote_desktop: RemoteDesktop::default(),
                listener_step: None,
                replaced: false,
                routes: RouteChecks { playback: Ok(()) },
                sound: quiet_pc(),
                controllers: Exposure::NoneVisible,
                encoder: Some(encoder),
                clipboard: ClipboardPreflight::Clear,
            };
            let checks = d.checks();
            assert!(checks[..4].iter().all(|c| c.state == State::Pass));
            assert!(checks[2].detail.contains("smart card"));
            assert!(
                checks[2]
                    .detail
                    .contains("before child sessions were enabled")
            );
            assert!(checks[4..].iter().all(|c| c.state == State::Pending));
        }
        let d = Discovery {
            encoder: Some("unknown-secret-adapter"),
            ..unavailable()
        };
        assert!(
            !serde_json::to_string(&d.checks())
                .unwrap()
                .contains("secret-adapter")
        );
    }

    #[test]
    fn parse_agent_command_accepts_known_actions_and_rejects_extra_fields() {
        assert_eq!(
            parse_agent_command(br#"{"action":"pause_agent"}"#),
            Some(AgentCommandKind::Pause)
        );
        assert_eq!(
            parse_agent_command(br#"{"op":"takeover_agent"}"#),
            Some(AgentCommandKind::Takeover)
        );
        assert_eq!(
            parse_agent_command(br#"{"action":"approve_agent"}"#),
            Some(AgentCommandKind::Approve { request_id: None })
        );
        assert_eq!(
            parse_agent_command(br#"{"action":"approve_agent","request_id":"req-4"}"#),
            Some(AgentCommandKind::Approve {
                request_id: Some("req-4".to_owned())
            })
        );
        assert_eq!(
            parse_agent_command(br#"{"action":"approve_agent","extra":true}"#),
            None
        );
        assert_eq!(
            parse_agent_command(br#"{"action":"approve_agent","request_id":123}"#),
            None
        );
        assert_eq!(
            parse_agent_command(br#"{"action":"deny_agent"}"#),
            Some(AgentCommandKind::Deny)
        );
        assert_eq!(
            parse_agent_command(br#"{"action":"reset_agent"}"#),
            Some(AgentCommandKind::Reset)
        );
        assert_eq!(
            parse_agent_command(br#"{"op":"reset_agent"}"#),
            Some(AgentCommandKind::Reset)
        );
        assert_eq!(parse_agent_command(br#"{"action":"unknown"}"#), None);
        assert_eq!(
            parse_agent_command(br#"{"action":"pause_agent","extra":true}"#),
            None
        );
        assert_eq!(
            parse_agent_command(br#"{"op":"grant","expected_revision":1}"#),
            None
        );
    }

    #[test]
    fn agent_hud_json_reports_takeover_hotkey_registered_flag() {
        use butterpollo_stream::mcp_bridge::{StreamMcpBridge, install_bridge, remove_bridge};
        use rubylight_native_api::mcp_ipc::AgentGuardConfig;
        use std::sync::Arc;

        let f = butterpollo_stream::state::test_support::Fixture::new();
        assert!(agent_hud_json(&f.host).is_none());

        let cfg = AgentGuardConfig {
            enabled: true,
            panic_hotkey: "Ctrl+Alt+Esc".to_owned(),
            ..Default::default()
        };
        let bridge = Arc::new(StreamMcpBridge::new(Arc::clone(&f.host), cfg, false));
        install_bridge(&f.host, Arc::clone(&bridge));

        let unregistered = agent_hud_json(&f.host).expect("agent HUD present");
        assert_eq!(unregistered["hotkey"], json!("Ctrl+Alt+Esc"));
        assert_eq!(unregistered["takeover_hotkey_registered"], json!(false));

        bridge.set_panic_hotkey_registered_for_test(true);
        let registered = agent_hud_json(&f.host).expect("agent HUD present");
        assert_eq!(registered["takeover_hotkey_registered"], json!(true));

        let _ = remove_bridge(&f.host);
    }

    #[test]
    fn the_owner_sees_and_ends_a_background_game_that_has_no_window_here() {
        use butterpollo_session::workstation::game::play::{Status, Step};
        use butterpollo_stream::state::{Launch, Shared, test_support::Fixture};
        use butterpollo_stream::workstation::games::BackgroundGames;
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct Playing {
            now: Mutex<Option<Status>>,
            told: Mutex<Vec<End>>,
        }
        impl BackgroundGames for Playing {
            fn check(
                &self,
                _: &butterpollo_session::state::Client,
                _: &butterpollo_session::workstation::game::Game,
            ) -> Result<(), &'static str> {
                Ok(())
            }
            fn start(
                &self,
                _: &Shared,
                _: Launch,
                _: butterpollo_session::workstation::game::Game,
                _: (u32, u32),
                _: &mut dyn FnMut(),
            ) -> anyhow::Result<Launch> {
                anyhow::bail!("not in this test")
            }
            fn stop(&self, why: End) {
                self.told.lock().unwrap().push(why);
                *self.now.lock().unwrap() = None;
            }
            fn play(&self) -> Option<String> {
                Some("one".into())
            }
            fn busy(&self) -> bool {
                true
            }
            fn status(&self) -> Option<Status> {
                self.now.lock().unwrap().clone()
            }
        }

        let f = Fixture::new();
        let mut value = json!({});
        attach_background_game(&f.host, &mut value);
        assert_eq!(value, json!({}), "without a provider nothing is offered");

        let playing = Arc::new(Playing::default());
        let games: Arc<dyn BackgroundGames> = playing.clone();
        assert!(f.host.background_games.set(games).is_ok());
        attach_background_game(&f.host, &mut value);
        assert_eq!(value["background_isolated"], true);
        assert_eq!(
            value["background_game"],
            json!({ "step": "starting", "launch": "one" })
        );

        *playing.now.lock().unwrap() = Some(Status {
            device: "gone since".into(),
            app: None,
            step: Step::Closing,
            stuck: true,
        });
        attach_background_game(&f.host, &mut value);
        assert_eq!(
            value["background_game"],
            json!({ "device": null, "app": null, "step": "closing", "stuck": true, "launch": "one" })
        );

        let ends_background_game =
            |bytes: &[u8]| serde_json::from_slice::<EndBackgroundGame>(bytes).is_ok();
        assert!(ends_background_game(
            br#"{"action":"stop_background_game"}"#
        ));
        assert!(ends_background_game(
            br#"{"action":"stop_background_game","launch":"one"}"#
        ));
        for other in [
            &br#"{"action":"stop_background_game","device":"a"}"#[..],
            br#"{"op":"stop_background_game"}"#,
            br#"{"action":"takeover_agent"}"#,
            b"",
        ] {
            assert!(!ends_background_game(other));
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn with_journal() -> butterpollo_stream::state::test_support::Fixture {
        use butterpollo_stream::state::test_support::Fixture;
        use butterpollo_stream::workstation::recovery::{Mutation, RecoveryJournalV2, Step};
        // By its real name: Work takes no short one ("RUNNER~1") for its settings.
        let f = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
        let note = Mutation {
            owner: "test".into(),
            generation: 1,
            step: Step::Desktop,
            resource: "test".into(),
            previous: false.into(),
            desired: true.into(),
        };
        RecoveryJournalV2::open(&f.host.directory)
            .and_then(|mut journal| journal.prepare(1, vec![note]))
            .unwrap();
        f
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn unregistered_journal_not_masked_as_ready() {
        let f = with_journal();
        services::pretend_checked(&f.host, &[]);
        let page = setup_page(&f.host, &unavailable(), Value::Null);
        assert_eq!(page["setup_state"], "blocked");
        assert_eq!(page["repair"]["id"], "retry_cleanup");
        assert!(!page["obstacles"].as_array().unwrap().is_empty());
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn an_open_session_is_no_leftover_and_its_missing_application_is_named() {
        let f = with_journal();
        let said = |phase: &str, repair: Value| {
            let mut value = json!({"session": {"phase": phase}, "repair": repair});
            enrich(&f.host, true, &mut value, unavailable().hints(), None).unwrap();
            let message = value["setup_message"].as_str().unwrap().to_owned();
            let offered = value["repair"]["id"] == "retry_cleanup";
            assert_eq!(
                message.starts_with("Second desktop cleanup is pending"),
                offered
            );
            assert_eq!(
                value["setup_state"] == "blocked",
                offered,
                "{phase}: {message}"
            );
            (!offered).then_some(message)
        };
        let left_over = || json!({"id": "retry_cleanup"});
        for (gone, expected) in [
            (&[][..], "The second desktop is ready."),
            (
                &["Mail"][..],
                "The second desktop is ready, but can't open Mail.",
            ),
        ] {
            services::pretend_checked(&f.host, gone);
            for phase in ["starting", "active", "detached"] {
                let message = said(phase, Value::Null).expect(phase);
                assert!(message.starts_with(expected), "{phase}: {message}");
                assert_eq!(said(phase, left_over()), None, "{phase}");
            }
            // Without a session the same note is what one left behind.
            for phase in ["idle", "blocked"] {
                assert_eq!(said(phase, Value::Null), None, "{phase}");
            }
        }
    }

    /// A PC on which everything that can be read before a start is as Work needs it.
    pub(super) fn prepared() -> Discovery {
        Discovery {
            build: Some(26100),
            edition: Some(workstation::Edition::Pro),
            service: obstacles::Service::Runs,
            console: Some(true),
            children: Some(true),
            child_busy: Some(false),
            own_child: false,
            listener: Some(true),
            remote_desktop: RemoteDesktop::default(),
            listener_step: None,
            replaced: false,
            routes: RouteChecks { playback: Ok(()) },
            sound: quiet_pc(),
            controllers: Exposure::NoneVisible,
            encoder: Some("amf"),
            clipboard: ClipboardPreflight::Clear,
        }
    }

    fn one_application() -> WorkstationProvisioning {
        serde_json::from_value(json!({
            "enabled": false, "port": 55421,
            "applications": [{"id": 1, "name": "Editor", "path": "C:\\Tools\\Editor.exe"}],
        }))
        .unwrap()
    }

    /// A host with this setup saved.
    fn with_setup(
        policy: &WorkstationProvisioning,
    ) -> butterpollo_stream::state::test_support::Fixture {
        use butterpollo_stream::state::test_support::Fixture;
        // By its real name: Work takes no short one ("RUNNER~1") for its settings.
        let f = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
        setup::save_provisioning(&f.host.directory, policy).unwrap();
        assert_eq!(services::provisioning(&f.host).as_ref(), Ok(policy));
        f
    }

    fn setup_page(host: &Shared, discovery: &Discovery, session: Value) -> Value {
        let mut checks = discovery.checks();
        name_refusal(host, true, &mut checks);
        let mut value = json!({ "checks": checks, "session": session });
        enrich(host, true, &mut value, discovery.hints(), None).unwrap();
        value
    }

    fn check<'a>(page: &'a Value, id: &str) -> &'a Value {
        let rows = page["checks"].as_array().unwrap();
        rows.iter().find(|row| row["id"] == id).unwrap()
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn unsupported_windows_never_offers_setup_repairs() {
        use obstacles::Service::*;
        use workstation::Edition::*;
        let f = with_setup(&one_application());
        for (build, edition, service) in [
            (Some(9600), Some(Pro), Runs),
            (Some(26100), Some(Home), Runs),
            (Some(26100), Some(Pro), Portable),
            (Some(26100), None, Runs),
            (None, Some(Pro), Runs),
        ] {
            let mut d = prepared();
            d.build = build;
            d.edition = edition;
            d.service = service;
            d.children = Some(false);
            d.clipboard = ClipboardPreflight::BothEnabled;
            d.listener = Some(false);
            let page = setup_page(&f.host, &d, json!({}));
            assert!(page["repair"].is_null(), "{}", page["repair"]);
            assert!(
                page["checks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|row| row["repair"].is_null())
            );
            assert!(page["one_press"].is_null());
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn enabling_child_sessions_never_predicts_a_sign_out() {
        let f = with_setup(&one_application());
        let d = Discovery {
            children: Some(false),
            ..prepared()
        };
        let page = setup_page(&f.host, &d, Value::Null);
        assert!(page["one_press"].get("requires_sign_out").is_none());
        assert!(
            check(&page, "provider")["repair"]
                .get("requires_sign_out")
                .is_none()
        );
        assert!(!page["obstacles"].to_string().contains("sign_in_again"));
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn no_windows_switches_until_a_usable_encoder_is_known() {
        let f = with_setup(&one_application());
        for encoder in [Some(""), Some("software"), None] {
            let d = Discovery {
                children: Some(false),
                clipboard: ClipboardPreflight::BothEnabled,
                encoder,
                ..prepared()
            };
            let page = setup_page(&f.host, &d, Value::Null);
            assert!(page["one_press"].is_null());
            assert!(page["repair"].is_null());
            assert!(check(&page, "provider")["repair"].is_null());
            assert!(check(&page, "clipboard")["repair"].is_null());
            assert!(
                page["obstacles"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|one| one["action"]["repair"].is_null())
            );
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_listener_still_starting_does_not_ask_for_a_restart() {
        let f = with_setup(&one_application());
        for step in [
            RefusalStep::RemoteDesktopService,
            RefusalStep::RemoteDesktopListener,
        ] {
            let mut d = Discovery {
                listener: None,
                listener_step: Some(step),
                ..prepared()
            };
            let page = setup_page(&f.host, &d, Value::Null);
            assert_eq!(check(&page, "provider")["state"], "pending");
            assert!(check(&page, "provider")["repair"].is_null());
            assert!(!page["obstacles"].to_string().contains("Restart"));
            d.listener = Some(false);
            let page = setup_page(&f.host, &d, Value::Null);
            assert!(page["obstacles"].to_string().contains("Restart"));
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn before_a_start_nothing_that_only_the_start_answers_offers_a_repair() {
        let policy = WorkstationProvisioning {
            playback: true,
            microphone: true,
            ..one_application()
        };
        let f = with_setup(&policy);
        let page = setup_page(&f.host, &prepared(), Value::Null);
        assert_eq!(page["setup_state"], "unconfigured");
        assert_eq!(page.get("repair"), None);
        for id in ["windows", "console", "provider", "encoder"] {
            assert_eq!(check(&page, id)["state"], "pass", "{id}");
            assert_eq!(check(&page, id).get("repair"), None, "{id}");
        }
        for id in ["playback", "audio", "controllers", "isolation", "clipboard"] {
            assert_eq!(check(&page, id)["state"], "pending", "{id}");
            assert_eq!(check(&page, id).get("repair"), None, "{id}");
        }
    }

    /// Step 2 of the setup asks for an application. A check that failed for another reason,
    /// such as a child session in use, must not ask for one too.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn no_check_asks_for_an_application() {
        let blocked = Discovery {
            child_busy: Some(true),
            ..prepared()
        };
        let unanswered = Discovery {
            children: None,
            ..prepared()
        };
        for policy in [WorkstationProvisioning::default(), one_application()] {
            let f = with_setup(&policy);
            for (found, state) in [
                (&prepared(), "pass"),
                (&blocked, "blocked"),
                (&unanswered, "unknown"),
            ] {
                let page = setup_page(&f.host, found, Value::Null);
                assert_eq!(page.get("repair"), None);
                assert_eq!(check(&page, "provider")["state"], state);
                for row in page["checks"].as_array().unwrap() {
                    assert_eq!(row.get("repair"), None, "{row}");
                }
            }
        }
        let offered = repair(SetupRepairKind::ConfigureApplications, None);
        for text in ["label", "summary"] {
            let said = offered[text].as_str().unwrap();
            assert!(said.contains("application"), "{said}");
            assert!(
                !said.contains("full desktop") && !said.contains("whole desktop"),
                "a dead end here: {said}"
            );
        }
    }

    #[test]
    fn a_new_check_is_offered_for_the_encoder_only_while_work_is_on() {
        for encoder in [Some(""), None] {
            let d = Discovery {
                encoder,
                ..prepared()
            };
            for enabled in [false, true] {
                let f = with_setup(&WorkstationProvisioning {
                    enabled,
                    ..one_application()
                });
                let page = setup_page(&f.host, &d, Value::Null);
                let row = check(&page, "encoder");
                assert_ne!(row["state"], "pass");
                let offered = row["repair"]["id"].as_str();
                assert_eq!(offered, enabled.then_some("revalidate_policy"));
            }
        }
    }

    /// RL#332: the page blamed the PIN and sent people out of Windows.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_missing_password_shows_one_button_and_says_when_it_is_asked_each_time() {
        let f = with_setup(&WorkstationProvisioning {
            enabled: true,
            ..one_application()
        });
        for each_time in [false, true] {
            services::pretend_password(&f.host, each_time);
            let page = setup_page(&f.host, &prepared(), Value::Null);
            assert_eq!(page["setup_state"], "blocked");
            let obstacles = page["obstacles"].as_array().unwrap();
            assert_eq!(obstacles.len(), 1, "{obstacles:?}");
            assert_eq!(obstacles[0]["id"], "password");
            assert_eq!(obstacles[0]["action"]["repair"]["id"], "ask_for_password");
            let detail = obstacles[0]["detail"].as_str().unwrap();
            assert_eq!(detail.contains("each time"), each_time, "{detail}");
            assert_eq!(page.get("asking"), None, "nothing is asked right now");
            let mut checks = prepared().checks();
            name_refusal(&f.host, false, &mut checks);
            let mut remote = json!({"checks": checks});
            enrich(&f.host, false, &mut remote, prepared().hints(), None).unwrap();
            assert_eq!(remote["setup_message"], obstacles::AT_THE_PC);
            assert!(!remote.to_string().contains("Credential Guard"));
            let action = &remote["obstacles"][0]["action"];
            assert!(action["repair"].is_null());
            assert_eq!(action["label"], obstacles::AT_THE_PC);
            assert!(!remote.to_string().contains("ask_for_password"));
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_refused_setup_always_leaves_a_way_into_it() {
        let f = with_setup(&WorkstationProvisioning {
            enabled: true,
            ..one_application()
        });
        let reason = services::pretend_refused(&f.host, StartupBlocker::Setup);
        for (found, row, top) in [
            (prepared(), "configure_applications", None),
            (
                Discovery {
                    children: Some(false),
                    listener: None,
                    remote_desktop: RemoteDesktop::default(),
                    ..prepared()
                },
                "enable_child_sessions",
                Some("configure_applications"),
            ),
            (
                Discovery {
                    listener: Some(false),
                    remote_desktop: RemoteDesktop::default(),
                    ..prepared()
                },
                "verify_rdp_listener",
                Some("configure_applications"),
            ),
        ] {
            let page = setup_page(&f.host, &found, Value::Null);
            assert_eq!(page["setup_message"], reason);
            assert_eq!(check(&page, "provider")["repair"]["id"], row);
            assert_eq!(page["repair"]["id"].as_str(), top);
            if top.is_some() {
                assert_eq!(page["repair"]["label"], "Review the second desktop setup");
            }
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn the_child_session_of_the_running_check_is_no_stranger() {
        let f = with_setup(&one_application());
        for (own_child, state, said) in [
            (true, "pass", "The supervised child session is running."),
            (
                false,
                "blocked",
                "A child session is already in use. Rubylight will leave it running.",
            ),
        ] {
            let d = Discovery {
                child_busy: Some(true),
                own_child,
                ..prepared()
            };
            let page = setup_page(&f.host, &d, Value::Null);
            assert_eq!(check(&page, "provider")["state"], state);
            assert_eq!(check(&page, "provider")["detail"], said);
        }
    }

    #[test]
    fn the_clipboard_switch_is_offered_only_for_a_setting_that_is_on() {
        let f = with_setup(&one_application());
        for (found, state, offered) in [
            (ClipboardPreflight::Clear, "pending", false),
            (ClipboardPreflight::Unknown, "unknown", false),
            (ClipboardPreflight::HistoryEnabled, "blocked", true),
            (ClipboardPreflight::RoamingEnabled, "blocked", true),
            (ClipboardPreflight::BothEnabled, "blocked", true),
        ] {
            let d = Discovery {
                clipboard: found,
                ..prepared()
            };
            let page = setup_page(&f.host, &d, Value::Null);
            let row = check(&page, "clipboard");
            assert_eq!(row["state"], state);
            assert_eq!(row["repair"]["id"] == "disable_clipboard_sync", offered);
            assert_eq!(page["repair"]["id"] == "disable_clipboard_sync", offered);
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_refused_start_names_its_reason_on_top_and_on_the_row() {
        let policy = WorkstationProvisioning {
            enabled: true,
            playback: true,
            microphone: true,
            ..one_application()
        };
        use StartupBlocker::*;
        for (blocker, id, repair) in [
            (Setup, "provider", Some("configure_applications")),
            (Provider, "provider", Some("revalidate_policy")),
            (Clipboard, "clipboard", Some("disable_clipboard_sync")),
            (Audio, "playback", Some("configure_virtual_audio")),
            (Microphone, "audio", None),
            (Isolation, "isolation", Some("revalidate_policy")),
        ] {
            let f = with_setup(&policy);
            let reason = services::pretend_refused(&f.host, blocker);
            let page = setup_page(&f.host, &prepared(), Value::Null);
            assert_eq!(page["setup_state"], "blocked", "{blocker:?}");
            assert_eq!(page["setup_message"], reason, "{blocker:?}");
            let row = check(&page, id);
            assert_eq!(row["state"], "blocked", "{blocker:?}");
            let detail = row["detail"].as_str().unwrap();
            assert!(detail.starts_with(reason), "{blocker:?}: {detail}");
            assert_eq!(row["repair"]["id"].as_str(), repair, "{blocker:?}");
            if blocker == Setup {
                // One is approved already: the way into the setup says so.
                let label = row["repair"]["label"].as_str().unwrap();
                assert!(!label.contains("pprove"), "{label}");
                assert_eq!(check(&page, "isolation").get("repair"), None);
            }
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_setup_that_cannot_be_read_is_not_mistaken_for_an_empty_one() {
        let f = with_setup(&one_application());
        std::fs::write(setup::policy_path(&f.host.directory), b"{").unwrap();
        for (blocker, repair) in [
            (StartupBlocker::Provider, "revalidate_policy"),
            (StartupBlocker::Setup, "configure_applications"),
        ] {
            services::pretend_refused(&f.host, blocker);
            let page = setup_page(&f.host, &prepared(), Value::Null);
            assert_eq!(page["setup_state"], "blocked");
            let offered = &check(&page, "provider")["repair"];
            assert_eq!(offered["id"], repair);
            assert_ne!(offered["label"], "Approve an application");
            // Whether Work uses sound is not known, so neither "off" nor a missing device.
            for playback in [Ok(()), Err(PinRefusal::RenderCandidate)] {
                let d = Discovery {
                    routes: RouteChecks { playback },
                    encoder: Some(""),
                    ..prepared()
                };
                let page = setup_page(&f.host, &d, Value::Null);
                for id in ["playback", "audio"] {
                    let row = check(&page, id);
                    assert_eq!(row["state"], "unknown", "{row}");
                    assert!(row["detail"].as_str().unwrap().contains("could not read"));
                    assert_eq!(row.get("repair"), None, "{row}");
                }
                assert_eq!(check(&page, "encoder").get("repair"), None);
            }
        }
    }

    /// Work without sound makes sure that nothing can be heard, and can fail at that too.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_start_refused_over_sound_that_is_off_is_not_shown_as_passed() {
        let f = with_setup(&WorkstationProvisioning {
            enabled: true,
            ..one_application()
        });
        let reason = services::pretend_refused(&f.host, StartupBlocker::Audio);
        let page = setup_page(&f.host, &prepared(), Value::Null);
        assert_eq!(page["setup_message"], reason);
        assert_eq!(check(&page, "audio")["state"], "blocked");
        assert_eq!(check(&page, "audio")["detail"], reason);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_session_that_lost_its_isolation_is_named_on_its_row() {
        let f = with_setup(&one_application());
        services::pretend_checked(&f.host, &[]);
        let page = setup_page(&f.host, &prepared(), json!({"phase": "active"}));
        assert_eq!(check(&page, "isolation")["state"], "pass");
        let page = setup_page(&f.host, &prepared(), json!({"phase": "blocked"}));
        assert_eq!(page["setup_state"], "blocked");
        assert_eq!(check(&page, "isolation")["state"], "blocked");
        assert_eq!(check(&page, "isolation")["detail"], page["setup_message"]);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[tokio::test]
    async fn workstations_endpoint_exposes_agent_controls_without_active_work_session() {
        use butterpollo_session::mcp_bridge::unix_time_ms;
        use butterpollo_stream::mcp_bridge::{StreamMcpBridge, install_bridge, remove_bridge};
        use rubylight_native_api::mcp_ipc::{
            AgentControlAction, AgentGuardConfig, IPC_PROTOCOL_VERSION, McpIpcRequest, McpOp,
            McpProfile,
        };
        use std::sync::Arc;

        let f = butterpollo_stream::state::test_support::Fixture::new();
        assert!(f.host.work_runtime.get().is_none());

        let cfg = AgentGuardConfig {
            enabled: true,
            require_session_approval: true,
            panic_hotkey: "Ctrl+Alt+Esc".to_owned(),
            prefer_spectator_virtual_display: false,
            ..Default::default()
        };
        let bridge = Arc::new(StreamMcpBridge::new(Arc::clone(&f.host), cfg, false));
        install_bridge(&f.host, Arc::clone(&bridge));

        let request_control = |id: u64| {
            let resp = bridge.dispatcher().handle_request(
                McpIpcRequest {
                    id,
                    version: IPC_PROTOCOL_VERSION,
                    profile: McpProfile::ComputerUse,
                    op: McpOp::AgentControl {
                        action: AgentControlAction::RequestControl,
                        reason: Some("console fallback test".to_owned()),
                        limit: None,
                    },
                },
                unix_time_ms(),
            );
            assert!(resp.ok);
        };

        // 1. Awaiting approval with Work unconfigured & no session -> GET returns top-level agent
        //    with a unique monotonic pending_request_id.
        request_control(1);
        let initial = crate::test_support::value(
            handle(Arc::clone(&f.host), true, Method::GET, Bytes::new()).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(initial["enabled"], json!(false));
        assert!(initial.get("session").is_none() || initial["session"].is_null());
        assert_eq!(initial["agent"]["awaiting_approval"], json!(true));
        assert_eq!(initial["agent"]["takeover_hotkey_registered"], json!(false));
        let req_id = initial["agent"]["pending_request_id"]
            .as_str()
            .expect("pending_request_id present while awaiting approval")
            .to_owned();
        assert!(req_id.starts_with("req-") && req_id.len() > 8);

        // Unbound or stale Approve returns 409 Conflict without approving.
        for bad_approve in [
            Bytes::from_static(br#"{"action":"approve_agent"}"#),
            Bytes::from_static(br#"{"action":"approve_agent","request_id":"req-999"}"#),
        ] {
            let resp = handle(Arc::clone(&f.host), true, Method::POST, bad_approve).await;
            assert_eq!(resp.status(), StatusCode::CONFLICT);
        }

        // 2. Approve (with matching request_id), Pause, and Take over all succeed via POST
        //    without an active Work session.
        let approved = crate::test_support::value(
            handle(
                Arc::clone(&f.host),
                true,
                Method::POST,
                Bytes::from(
                    serde_json::to_vec(&json!({
                        "action": "approve_agent",
                        "request_id": req_id,
                    }))
                    .unwrap(),
                ),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(approved["agent"]["active"], json!(true));
        assert_eq!(approved["agent"]["awaiting_approval"], json!(false));
        assert!(approved["agent"].get("pending_request_id").is_none());

        let paused = crate::test_support::value(
            handle(
                Arc::clone(&f.host),
                true,
                Method::POST,
                Bytes::from_static(br#"{"action":"pause_agent"}"#),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(paused["agent"]["paused"], json!(true));

        let killed = crate::test_support::value(
            handle(
                Arc::clone(&f.host),
                true,
                Method::POST,
                Bytes::from_static(br#"{"action":"takeover_agent"}"#),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(killed["agent"]["killed"], json!(true));

        // 3. Reset kill switch via POST {"action":"reset_agent"} and verify Deny works without a Work session.
        let reset = crate::test_support::value(
            handle(
                Arc::clone(&f.host),
                true,
                Method::POST,
                Bytes::from_static(br#"{"action":"reset_agent"}"#),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(reset["agent"]["killed"], json!(false));
        assert_eq!(reset["agent"]["state"], json!("idle"));

        request_control(2);
        let denied = crate::test_support::value(
            handle(
                Arc::clone(&f.host),
                true,
                Method::POST,
                Bytes::from_static(br#"{"action":"deny_agent"}"#),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(denied["agent"]["awaiting_approval"], json!(false));
        assert_eq!(denied["agent"]["active"], json!(false));

        let _ = remove_bridge(&f.host);
    }
}
