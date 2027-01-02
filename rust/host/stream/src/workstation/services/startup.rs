//! Optional, local-only Windows provider provisioning. A startup measurement
//! signs out its own empty child before the listener becomes discoverable.
use super::*;
use crate::workstation::{WorkstationRuntime, recovery::RecoveryJournalV2};
use butterpollo_media_policy::{
    rtsp::{Negotiated, WebRtcCodec},
    workstation::StreamMode,
};
#[cfg(windows)]
use butterpollo_session::workstation::accounts;
use butterpollo_session::workstation::child::ChildDesktop;
use butterpollo_session::workstation::setup::{self, SetupRepairKind, WorkstationProvisioning};
use butterpollo_session::workstation::store_app::Refusal;
use butterpollo_session::workstation::supervisor::{
    Asking, RefusalReason, RefusalStep, extras::Missing, sound_changed,
};
use butterpollo_session::workstation::windows_changes::Switch;
#[cfg(windows)]
use butterpollo_win_io::workstation::clipboard::ClipboardRefusal;
#[cfg(windows)]
use butterpollo_win_io::workstation::store_apps::{Found, installed_program};
use butterpollo_win_io::workstation::supervisor::setup as native;
use butterpollo_win_io::workstation::{
    SignedIn,
    desktop::SignIn,
    identity::ApprovedExecutable,
    signed_in_at_the_screen,
    supervisor::{ApprovedApplication, patience_ends, patiently, provisioned_desktop},
};
use std::sync::OnceLock;
use std::{
    collections::BTreeMap,
    net::{IpAddr, TcpListener},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Instant,
};

#[cfg(target_os = "macos")]
const PARENT: &str = "Second desktop needs a supported desktop environment.";
#[cfg(target_os = "macos")]
const CHECKING: &str = "Checking second desktop settings.";
#[cfg(target_os = "macos")]
const APPS_READY: &str = "Second desktop applications are ready.";
#[cfg(target_os = "macos")]
const RECOVER: &str = "Second desktop recovery isn't available on macOS yet.";

const DISABLED: &str =
    "The second desktop is off. Choose approved applications and turn it on in Setup.";
const CONFIG: &str =
    "Review approved applications, local folder paths and the second desktop port in Setup.";
const PORT_OVERLAP: &str = "The second desktop port overlaps a host service. Choose another port.";
const PORT_TAKEN: &str =
    "The configured second desktop TLS port is unavailable. Choose a free port in Setup.";
#[cfg(target_os = "linux")]
const PARENT: &str =
    "Sign in to a graphical desktop on this PC and check the second desktop again.";
#[cfg(windows)]
const PARENT: &str =
    "Sign in to Windows at this PC, then check again. If that does not help, restart the PC.";
#[cfg(any(windows, all(test, target_os = "linux")))]
const LISTENER: &str = "Windows Remote Desktop must own the loopback RDP listener.";
#[cfg(any(windows, test))]
pub(super) const EDITION: &str =
    "Second desktop requires a verified Windows Pro, Education, or Enterprise edition.";
const NOT_THEIRS: &str = "The second desktop doesn’t start by itself for this Windows account yet. Check again to use it with this account.";
#[cfg(any(windows, test))]
pub(super) const NOT_INSTALLED: &str =
    "Start the installed host service in the signed-in console session.";
#[cfg(windows)]
const REPLACED: &str = "Another program is configured to handle Remote Desktop. The second desktop needs the built-in Windows service.";
#[cfg(any(windows, all(test, target_os = "linux")))]
const RDP_SOCKET: &str = "The second desktop could not connect to Remote Desktop on this PC (516).";
/// Windows had no sign-in to pass on to Work, and only whoever sits at the PC can help it.
const PASSWORD: &str = "Windows needs your password before the second desktop can open.";
/// The same at every start, so the reason has to be said.
const PASSWORD_EACH_TIME: &str = "Credential Guard is running. Windows may ask for your password each time the second desktop opens.";
const PASSWORD_CLOSED: &str =
    "The window for your Windows password was closed, so the second desktop did not open.";
const PASSWORD_LATE: &str = "The sign-in window timed out. Try again.";
const PASSWORD_LOCKED: &str = "This PC was locked. Unlock it and try again.";
const PASSWORD_FRONT: &str =
    "Another window came to the front, so Windows did not ask for your password.";
/// It asked, and still did not open the session.
const PASSWORD_REFUSED: &str =
    "Windows did not open the second desktop with this password. Restart the PC, then try again.";
/// The PC's sound changed after the password opened the session, so the check could not
/// retry silently without keeping the password.
const PASSWORD_SOUND_CHANGED: &str = "This PC's sound was changing during the check of the second desktop. Press once more to try again.";
const ACL: &str = "The second desktop can't use its settings: there is a link on the way to Rubylight's settings folder. Put a normal folder there, then check again.";
pub const STALE_SETUP: &str = "Second desktop settings changed or are being saved. Refresh Setup and review the current settings before saving again.";
#[cfg(target_os = "linux")]
const CHECKING: &str = "Checking the private Linux desktop and the saved second desktop settings.";
#[cfg(windows)]
const CHECKING: &str = "Checking the isolated Windows child and the saved second desktop settings.";
const READY: &str = "The second desktop is ready.";
const NOTHING_OPENS: &str = RefusalReason::Application.text();
#[cfg(target_os = "linux")]
const APPS_READY: &str = "Second desktop applications are ready. The private desktop did not produce a verified picture.";
#[cfg(windows)]
const APPS_READY: &str = "Second desktop applications are ready. Windows could not verify isolated full desktop capture. Check the child monitor and hardware encoder, then run verification again.";
const BUSY: &str =
    "Save your changes, end the current second desktop session, then apply these settings again.";
const MEASURE: &str = RefusalReason::WorkerCheck.text();
const CLIPBOARD_HISTORY: &str = RefusalReason::ClipboardHistory.text();
const CLIPBOARD_ROAMING: &str = RefusalReason::ClipboardRoaming.text();
const CLIPBOARD_PRIVACY: &str = RefusalReason::ClipboardPrivacy.text();
/// Windows' clipboard service did not answer yet, so the settings themselves are not
/// blamed (and one-press does not re-offer switches that are already off).
#[cfg(windows)]
const CLIPBOARD_UNAVAILABLE: &str =
    "Windows was not ready to confirm the clipboard settings yet. Try again.";
#[cfg(any(windows, test, feature = "test-support"))]
const OWNER_SIGN_IN: &str = RefusalReason::OwnerSignIn.text();
const OWNER_IDENTITY: &str = RefusalReason::OwnerIdentity.text();
const OWNER_REDIRECTION: &str = RefusalReason::OwnerRedirection.text();
const OWNER_PLAYBACK: &str = RefusalReason::OwnerPlayback.text();
const OWNER_MICROPHONE: &str = RefusalReason::OwnerMicrophone.text();
const OWNER_SECURITY_KEY: &str = RefusalReason::OwnerSecurityKey.text();
const CHILD_AUDIO: &str = RefusalReason::ChildAudio.text();
const CHILD_MICROPHONE: &str = RefusalReason::ChildMicrophone.text();
const CHILD_DESKTOP: &str = RefusalReason::ChildDesktop.text();
/// The host crashed or was ended while a background game ran.
const GAME_LEFT: &str = "A background game from before Rubylight restarted is still open on this PC, in a Windows session of its own that shows no window. To close it, save your work, sign out of Windows and sign in again. What the game has not saved is lost.";
#[cfg(target_os = "linux")]
const RECOVER: &str = "Rubylight could not confirm that the previous second desktop closed. Check for an existing session before retrying cleanup.";
#[cfg(windows)]
const RECOVER: &str = "Second desktop recovery could not confirm cleanup. Check the existing Windows child session and recovery journal locally.";

/// Which readiness check row best explains the last startup refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupBlocker {
    /// The saved setup itself: a moved or removed application, a folder or
    /// the port. Only a change in Setup clears it, never a new check.
    Setup,
    Provider,
    Clipboard,
    Audio,
    Microphone,
    Isolation,
}

pub fn blocker(path: &Path) -> Option<StartupBlocker> {
    use StartupBlocker::*;
    let reason = readiness(path);
    match reason {
        DISABLED | CHECKING | READY | APPS_READY => None,
        CONFIG | NOTHING_OPENS | PORT_OVERLAP | PORT_TAKEN => Some(Setup),
        _ if [
            CLIPBOARD_HISTORY,
            CLIPBOARD_ROAMING,
            CLIPBOARD_PRIVACY,
            #[cfg(windows)]
            CLIPBOARD_UNAVAILABLE,
        ]
        .contains(&reason) =>
        {
            Some(Clipboard)
        }
        _ if [CHILD_AUDIO, OWNER_PLAYBACK].contains(&reason) => Some(Audio),
        _ if [OWNER_MICROPHONE, CHILD_MICROPHONE].contains(&reason) => Some(Microphone),
        _ if [
            OWNER_IDENTITY,
            OWNER_REDIRECTION,
            OWNER_SECURITY_KEY,
            CHILD_DESKTOP,
            MEASURE,
        ]
        .contains(&reason) =>
        {
            Some(Isolation)
        }
        _ => Some(Provider),
    }
}

/// The name that Setup's list of obstacles has for a `reason` of [`readiness`] or
/// [`provisioning`]. `None`: nothing is in the way, or the check is not over.
pub fn named(reason: &'static str) -> Option<&'static str> {
    #[cfg(any(windows, all(test, target_os = "linux")))]
    match reason {
        RDP_SOCKET | LISTENER => return Some("remote_desktop_listener"),
        _ => {}
    }
    Some(match reason {
        DISABLED | CHECKING | READY | APPS_READY => return None,
        #[cfg(windows)]
        REPLACED => "remote_desktop_replaced",
        #[cfg(windows)]
        EDITION => "windows_edition",
        #[cfg(windows)]
        NOT_INSTALLED => "host_service",
        PARENT => "second_session",
        _ if asks_for_password(reason) => "password",
        CONFIG => "setup",
        NOTHING_OPENS => "programs",
        PORT_OVERLAP | PORT_TAKEN => "port",
        ACL => "settings_folder",
        GAME_LEFT => "game_left",
        RECOVER => "cleanup",
        _ if [CLIPBOARD_HISTORY, CLIPBOARD_ROAMING, CLIPBOARD_PRIVACY].contains(&reason) => {
            "clipboard"
        }
        _ => "check",
    })
}

/// Whether a press for the password is what helps against `reason`.
fn asks_for_password(reason: &str) -> bool {
    [
        PASSWORD,
        PASSWORD_EACH_TIME,
        PASSWORD_CLOSED,
        PASSWORD_LATE,
        PASSWORD_LOCKED,
        PASSWORD_FRONT,
        PASSWORD_REFUSED,
        PASSWORD_SOUND_CHANGED,
    ]
    .contains(&reason)
}

/// Work waits for somebody at the PC to type the Windows password, and nothing else is missing.
/// That holds while the window for it is open too.
pub fn needs_password(h: &Shared) -> bool {
    let now = readiness(&h.directory);
    asks_for_password(now) || now == CHECKING && asking(h).is_some()
}

/// Where the question for the password stands, while a check asks for it.
pub fn asking(h: &Shared) -> Option<Asking> {
    #[cfg(windows)]
    return h.work_setup.offered.lock().unwrap().newest.asking();
    #[cfg(not(windows))]
    {
        let _ = h;
        None
    }
}

/// The same for a start that Windows has just refused. `None`: something else is in the way.
#[cfg(windows)]
pub(in crate::workstation) fn password_for_a_device(
    h: &Shared,
    error: &butterpollo_session::workstation::provider::ProviderError,
) -> Option<&'static str> {
    let refusal = butterpollo_session::workstation::supervisor::Refusal::from_error(error)?;
    if !refusal.needs_password() {
        return None;
    }
    report(&h.directory, measurement_reason(error, false));
    Some(rubylight_native_api::workstation_refusals::PASSWORD_NEEDED)
}

/// Credential Guard is asked for only once Windows has refused the sign-in, so it is never blamed
/// for a listener that did not answer, nor on a PC where Work starts. `asked`: somebody typed the
/// password, or was to.
#[cfg(any(windows, all(test, target_os = "linux")))]
fn sign_in_reason(
    error: &butterpollo_session::workstation::provider::ProviderError,
    asked: bool,
    guarded: impl FnOnce() -> Option<bool>,
) -> &'static str {
    let Some(refusal) = butterpollo_session::workstation::supervisor::Refusal::from_error(error)
    else {
        return OWNER_SIGN_IN;
    };
    let password = refusal.needs_password();
    match refusal.step {
        Some(RefusalStep::Disconnected) if refusal.status == Some(516) => RDP_SOCKET,
        _ if asked && password => PASSWORD_REFUSED,
        _ if password && guarded() == Some(true) => PASSWORD_EACH_TIME,
        _ if password => PASSWORD,
        _ => OWNER_SIGN_IN,
    }
}

#[cfg(windows)]
fn clipboard_refusal(
    error: &butterpollo_session::workstation::provider::ProviderError,
) -> Option<ClipboardRefusal> {
    let refusal = butterpollo_session::workstation::supervisor::Refusal::from_error(error)?;
    if !matches!(
        refusal.reason,
        RefusalReason::ClipboardHistory
            | RefusalReason::ClipboardRoaming
            | RefusalReason::ClipboardPrivacy
    ) {
        return None;
    }
    refusal.status.and_then(ClipboardRefusal::from_tag)
}

/// `asked`: the check was to let Windows ask for the password.
fn measurement_reason(
    error: &butterpollo_session::workstation::provider::ProviderError,
    asked: bool,
) -> &'static str {
    let refusal = butterpollo_session::workstation::supervisor::Refusal::from_error(error);
    let unanswered = refusal
        .filter(|_| asked)
        .and_then(|refusal| refusal.unanswered());
    match unanswered {
        Some(RefusalStep::PasswordLate) => return PASSWORD_LATE,
        Some(RefusalStep::PasswordLocked) => return PASSWORD_LOCKED,
        Some(RefusalStep::PasswordFront) => return PASSWORD_FRONT,
        Some(_) => return PASSWORD_CLOSED,
        None => {}
    }
    if asked && refusal.is_some_and(sound_changed) {
        return PASSWORD_SOUND_CHANGED;
    }
    match RefusalReason::from_error(error) {
        #[cfg(windows)]
        Some(RefusalReason::OwnerSignIn) => {
            // Fixed words and yes or no. 2055 alone names no cause.
            tracing::warn!(
                facts = ?workstation::sign_in::facts(),
                "How this PC is signed in to, for the refused Work sign-in"
            );
            sign_in_reason(error, asked, workstation::credential_guard::running)
        }
        #[cfg(windows)]
        Some(
            reason @ (RefusalReason::ClipboardHistory
            | RefusalReason::ClipboardRoaming
            | RefusalReason::ClipboardPrivacy),
        ) => {
            if let Some(detail) = clipboard_refusal(error) {
                tracing::warn!(
                    clipboard = detail.code(),
                    unavailable_yet = detail.unavailable_yet(),
                    "Work clipboard privacy check refused"
                );
                if reason == RefusalReason::ClipboardPrivacy && detail.unavailable_yet() {
                    return CLIPBOARD_UNAVAILABLE;
                }
            }
            reason.text()
        }
        Some(reason) => reason.text(),
        None => MEASURE,
    }
}
static STATUS: LazyLock<Mutex<BTreeMap<PathBuf, &'static str>>> = LazyLock::new(Default::default);
fn report(path: &Path, message: &'static str) {
    STATUS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(path.into(), message);
}
pub fn readiness(path: &Path) -> &'static str {
    if cfg!(target_os = "macos") {
        return crate::workstation::MACOS_UNAVAILABLE;
    }
    STATUS
        .lock()
        .ok()
        .and_then(|m| m.get(path).copied())
        .unwrap_or(DISABLED)
}

/// Whether the check that ends with a listener is still under way.
pub fn checking(path: &Path) -> bool {
    readiness(path) == CHECKING
}

/// Whether the check under way has asked Windows for a child session. Windows had none right
/// before, so one that is open now is the check's own.
pub fn check_opens_child(h: &Shared) -> bool {
    checking(&h.directory) && h.work_setup.asked.load(Ordering::Acquire)
}

#[derive(Default)]
pub(crate) struct Setup {
    // Lives on Host even before first registration. No global peers or host ownership cycle.
    transport: OnceLock<(IpAddr, Arc<dyn BrowserPeers>)>,
    pub(super) busy: AtomicBool,
    /// Status reads the note outside the setup claim. Never let a status handle
    /// prevent a replacement, or race the file's final removal.
    pub(super) windows_note: std::sync::RwLock<()>,
    #[cfg(windows)]
    listener_since: Mutex<Option<Instant>>,
    revision: AtomicU64,
    /// End of the last local prompt attempt. Checked while holding the setup claim.
    last_prompt: Mutex<Option<Instant>>,
    /// Counts the checks, so that waiting for the end of an earlier one stops.
    checks: AtomicU64,
    /// The check under way found no child session in Windows and then asked for its own.
    asked: AtomicBool,
    /// A check began once more by itself, and none has succeeded since.
    repeated: AtomicBool,
    /// The check whose child session Windows is still closing, for the first rounds of asking.
    closing: AtomicU64,
    /// Windows' answer in a test: whether the check's child session is gone.
    #[cfg(test)]
    gone: OnceLock<fn(&Shared) -> bool>,
    /// Windows' switches in a test.
    #[cfg(test)]
    pub(super) windows: OnceLock<
        fn() -> Box<dyn butterpollo_session::workstation::windows_changes::Windows + Send>,
    >,
    /// The PC a test stands on instead of this one.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) pretended: Mutex<Option<butterpollo_session::nucleus::mode::Facts>>,
    /// The approved applications, and which of them Work goes on without.
    offered: Mutex<Offered>,
}

/// The check decides which applications Work offers. Every later session opens
/// them again, and one can be gone or in use by then.
#[derive(Default)]
struct Offered {
    applications: Vec<LeftOut>,
    checked: Vec<u64>,
    newest: WorkerLink,
}

/// An approved application Work goes on without.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    pub id: u64,
    pub name: String,
    /// Why, where Rubylight knows it: an app from the Microsoft Store.
    pub reason: Option<Refusal>,
}

/// The approved applications that the last check or the newest session could not open.
pub fn left_out(h: &Shared) -> Vec<LeftOut> {
    let offered = h.work_setup.offered.lock().unwrap();
    let newest = offered.newest.left_out();

    let missing = |app: &LeftOut| match newest.get(&app.id) {
        // The app can have changed since the check.
        Some(&reason) => Some(LeftOut {
            reason: reason.or(app.reason),
            ..app.clone()
        }),
        None => offered.checked.contains(&app.id).then(|| app.clone()),
    };
    offered.applications.iter().filter_map(missing).collect()
}

/// The shared folders that are not on this PC any more. Work opens without them.
pub fn missing_folders(policy: &WorkstationProvisioning) -> Vec<String> {
    let gone = |path: &Path| {
        // Only a plain no counts: what this service may not see can still be there.
        path.metadata()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    let folders = policy.shared_folders.iter();
    folders
        .filter(|folder| gone(&folder.path))
        .map(|folder| folder.name.clone())
        .collect()
}

/// The extras that the last check or the newest session had to go without.
pub fn without(h: &Shared) -> Missing {
    h.work_setup.offered.lock().unwrap().newest.without().get()
}

fn note_left_out(
    h: &Shared,
    policy: &WorkstationProvisioning,
    refused: &BTreeMap<u64, Refusal>,
    opens: impl Fn(u64) -> bool,
    newest: WorkerLink,
) -> std::result::Result<(), &'static str> {
    let applications = policy.applications.iter();
    let checked: Vec<_> = applications
        .clone()
        .map(|app| app.id)
        .filter(|&id| !opens(id))
        .collect();
    let empty = checked.len() == policy.applications.len();
    *h.work_setup.offered.lock().unwrap() = Offered {
        checked,
        applications: applications
            .map(|app| LeftOut {
                id: app.id,
                name: app.display_name(),
                reason: refused.get(&app.id).copied(),
            })
            .collect(),
        newest,
    };
    if empty && policy.presentation_default == setup::PresentationMode::Apps {
        return Err(NOTHING_OPENS);
    }
    Ok(())
}

impl Setup {
    pub(crate) fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_busy_for_test(&self, busy: bool) {
        self.busy.store(busy, Ordering::Release);
    }
}

/// Whether Windows is just closing a check's child session. The note alone doesn't say that: an
/// open session has one too, and one that Windows never confirms as closed keeps it for hours.
pub(crate) fn still_closing(h: &Shared) -> bool {
    let check = h.work_setup.closing.load(Ordering::Acquire);
    check != 0 && check == h.work_setup.checks.load(Ordering::Acquire)
}

pub(crate) fn cleanup_pending_at(path: &Path) -> bool {
    readiness(path) == RECOVER || noted(path)
}

/// Whether the journal holds something to undo, or can't be read.
pub(super) fn noted(path: &Path) -> bool {
    RecoveryJournalV2::open(path).map_or(true, |journal| journal.checkpoint() > 0)
}

/// What the console offers to retry. A check that is under way and an `open` session have their
/// note too, from before Windows opens the session, and nothing is left behind yet.
pub fn cleanup_pending(h: &Shared, open: bool) -> bool {
    let dir = &h.directory;
    !checking(dir) && (readiness(dir) == RECOVER || !open && noted(dir))
}

/// Let a test stand behind a check that passed, with `gone` missing from the newest session.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend_checked(h: &Shared, gone: &[&str]) {
    let applications: Vec<_> = (1..)
        .zip(gone)
        .map(|(id, name)| LeftOut {
            id,
            name: name.to_string(),
            reason: None,
        })
        .collect();
    let newest = WorkerLink::default();
    newest.leave_out(applications.iter().map(|app| (app.id, None)).collect());
    report(&h.directory, READY);
    *h.work_setup.offered.lock().unwrap() = Offered {
        applications,
        checked: Vec::new(),
        newest,
    };
}

/// Let a test stand behind a start that was refused, with the reason that blames `row`.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend_refused(h: &Shared, row: StartupBlocker) -> &'static str {
    let reason = match row {
        StartupBlocker::Setup => NOTHING_OPENS,
        StartupBlocker::Provider => OWNER_SIGN_IN,
        StartupBlocker::Clipboard => CLIPBOARD_PRIVACY,
        StartupBlocker::Audio => CHILD_AUDIO,
        StartupBlocker::Microphone => CHILD_MICROPHONE,
        StartupBlocker::Isolation => CHILD_DESKTOP,
    };
    report(&h.directory, reason);
    reason
}

/// Let a test stand where only the Windows password is missing, `each_time` with Credential Guard.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend_password(h: &Shared, each_time: bool) {
    let reason = if each_time {
        PASSWORD_EACH_TIME
    } else {
        PASSWORD
    };
    report(&h.directory, reason);
}

#[cfg(all(test, not(target_os = "macos")))]
pub(crate) fn set_cleanup_pending_for_test(path: &Path, pending: bool) {
    report(path, if pending { RECOVER } else { DISABLED });
}
pub fn setup_state(h: &Shared) -> (&'static str, String) {
    let message = readiness(&h.directory);
    let state = match message {
        CHECKING => "checking",
        DISABLED => "unconfigured",
        READY | APPS_READY => "ready",
        _ => "blocked",
    };
    let names = left_out(h)
        .into_iter()
        .map(|app| app.name)
        .collect::<Vec<_>>()
        .join(", ");
    if state == "ready" && !names.is_empty() {
        return (
            state,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            format!(
                "The second desktop is ready, but can't open {names}. Check the paths and permissions of the approved programs in Setup."
            ),
            #[cfg(windows)]
            format!(
                "The second desktop is ready, but can't open {names}. Either the file was moved, Windows does not let it open the file, or it was just being updated. Check the approved applications in Setup."
            ),
        );
    }
    (state, message.into())
}

pub fn provisioning_revision(h: &Shared) -> u64 {
    h.work_setup.revision.load(Ordering::Acquire)
}

pub fn provisioning(h: &Shared) -> std::result::Result<WorkstationProvisioning, &'static str> {
    let dir = &h.directory;
    let path = setup::policy_path(dir);
    if !native::policy_exists(&path).map_err(|_| ACL)? {
        return Ok(WorkstationProvisioning {
            #[cfg(target_os = "linux")]
            presentation_default: setup::PresentationMode::Desktop,
            ..Default::default()
        });
    }
    let _dir = native::pin_policy(dir, true).map_err(|_| ACL)?;
    let _file = native::pin_policy(&path, false).map_err(|_| ACL)?;
    setup::load_provisioning(dir)
        .map_err(|_| CONFIG)?
        .ok_or(CONFIG)
}

/// Report the same effective bindings that protect setup saves, including
/// command-line port overrides and both enabled WebRTC listeners.
pub fn host_reserved_ports(h: &Shared) -> std::result::Result<(u16, Vec<u16>), &'static str> {
    let config = h.config.read().map_err(|_| CONFIG)?;
    let mut extra = Vec::new();
    #[cfg(windows)]
    extra.push(3389);
    extra.extend(config.dsu_server_port());
    if config.webrtc_server() {
        extra.extend([config.webrtc_port(), config.webrtc_media_port()]);
    }
    let base = match h.port_override {
        Some(port) => port,
        None => config.port().map_err(|_| CONFIG)?,
    };
    Ok((base, extra))
}

fn validate(h: &Shared, policy: &WorkstationProvisioning) -> std::result::Result<(), &'static str> {
    policy.validate().map_err(|_| CONFIG)?;
    #[cfg(target_os = "linux")]
    if policy.background_games
        || policy
            .applications
            .iter()
            .any(|app| !app.path.is_absolute())
        || policy
            .shared_folders
            .iter()
            .any(|dir| !dir.path.is_absolute())
    {
        return Err(CONFIG);
    }
    let (base, extra) = host_reserved_ports(h)?;
    policy
        .validate_against_host_ports(base, &extra)
        .map_err(|_| PORT_OVERLAP)
}

pub fn start(h: &Shared, bind: IpAddr, browser: Arc<dyn BrowserPeers>) {
    if cfg!(target_os = "macos") {
        return;
    }
    // The console is already listening. Publish the transport only after recovery has
    // finished, even if a second caller tries to start the provider at the same time.
    let mut first = false;
    h.work_setup.transport.get_or_init(|| {
        changes::recover(h);
        first = true;
        (bind, browser)
    });
    if first {
        let _ = set_up(h, None, None, &[], None, false);
    }
}

/// Work opens the desktop of whoever is at the PC, so it begins by itself only for an account that
/// somebody turned it on with. Never with the account's name or number: neither belongs in a log.
#[cfg(windows)]
fn somebody_else_is_there(h: &Shared) -> bool {
    if !provisioning(h).is_ok_and(|policy| policy.enabled) {
        return false;
    }
    let account = match workstation::account_at_the_screen() {
        Ok(Some(account)) => account,
        Ok(None) => return false,
        // Only the service can tell, and only its host opens Work.
        Err(_) => return butterpollo_win_io::process::is_system(),
    };
    !accounts::starts_for(
        &h.directory,
        &account,
        butterpollo_win_io::process::profile_sids,
    )
}
#[cfg(not(windows))]
fn somebody_else_is_there(_: &Shared) -> bool {
    // Every account has a host and a setup of its own.
    false
}

/// Somebody at the console turned Work on or checked it again, and that counts for who is at the
/// PC now. With Work off nobody is kept.
#[cfg(windows)]
fn note_account(h: &Shared, enabled: bool) {
    let noted = if !enabled {
        accounts::forget(&h.directory)
    } else if let Ok(Some(account)) = workstation::account_at_the_screen() {
        accounts::add(&h.directory, &account)
    } else {
        Ok(())
    };
    if let Err(error) = noted {
        tracing::warn!(%error, "who turned Work on could not be noted, so it may not start by itself");
    }
}
#[cfg(not(windows))]
fn note_account(_: &Shared, _: bool) {}

pub(super) struct Checking(Shared, bool);

impl Checking {
    fn request_prompt(&mut self, now: Instant) -> std::result::Result<(), &'static str> {
        let h = &self.0;
        if !asks_for_password(readiness(&h.directory)) || asking(h).is_some() {
            return Err(STALE_SETUP);
        }
        if h.work_setup
            .last_prompt
            .lock()
            .unwrap()
            .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(5))
        {
            return Err("Wait five seconds before asking Windows again.");
        }
        self.1 = true;
        Ok(())
    }
}

impl Drop for Checking {
    fn drop(&mut self) {
        // A check that broke off without a word, by a panic, must not count as under way for ever:
        // that would hide what it left behind.
        if checking(&self.0.directory) {
            report(&self.0.directory, MEASURE);
        }
        if self.1 {
            *self.0.work_setup.last_prompt.lock().unwrap() = Some(Instant::now());
        }
        self.0.work_setup.busy.store(false, Ordering::Release);
    }
}

pub(super) fn claim_setup(
    h: &Shared,
    expected_revision: Option<u64>,
) -> std::result::Result<Checking, &'static str> {
    let setup = &h.work_setup;
    if setup.busy.swap(true, Ordering::AcqRel) {
        return Err(if expected_revision.is_some() {
            STALE_SETUP
        } else {
            CHECKING
        });
    }
    let guard = Checking(h.clone(), false);
    if expected_revision.is_some_and(|expected| expected != provisioning_revision(h)) {
        return Err(STALE_SETUP);
    }
    if crate::updater::installing(h) {
        return Err(
            "Rubylight is installing an update. Wait for it to restart before changing second desktop settings.",
        );
    }
    Ok(guard)
}

/// Changes exactly `switches` in Windows, after somebody said yes to them, and checks Work again.
pub fn change_windows(h: &Shared, switches: &[Switch]) -> std::result::Result<(), &'static str> {
    let repair = Some(SetupRepairKind::ChangeWindows);
    set_up(h, None, repair, switches, None, true)
}

/// What somebody at the console asked for.
pub fn configure(
    h: &Shared,
    save: Option<WorkstationProvisioning>,
    repair: Option<SetupRepairKind>,
    expected_revision: Option<u64>,
) -> std::result::Result<(), &'static str> {
    set_up(h, save, repair, &[], expected_revision, true)
}

fn set_up(
    h: &Shared,
    save: Option<WorkstationProvisioning>,
    repair: Option<SetupRepairKind>,
    switches: &[Switch],
    expected_revision: Option<u64>,
    by_hand: bool,
) -> std::result::Result<(), &'static str> {
    use SetupRepairKind::*;
    if cfg!(target_os = "macos") {
        return Err(crate::workstation::MACOS_UNAVAILABLE);
    }
    let setup = &h.work_setup;
    let (bind, browser) = setup
        .transport
        .get()
        .cloned()
        .ok_or("The installed host is still starting. Try again shortly.")?;
    let mut guard = claim_setup(h, expected_revision)?;
    if repair == Some(AskForPassword) {
        // Never retire a working runtime, change accounts or alter settings for a stale press.
        if !by_hand || save.is_some() || somebody_else_is_there(h) {
            return Err(STALE_SETUP);
        }
        guard.request_prompt(Instant::now())?;
    }
    // A changed setting doesn't ask for the desktop of whoever is there while Work is on.
    let by_hand = by_hand && (save.is_none() || !provisioning(h).is_ok_and(|now| now.enabled));
    if let Some(policy) = &save {
        validate(h, policy)?;
        policy.to_json_pretty().map_err(|_| CONFIG)?;
    }
    #[cfg(target_os = "linux")]
    if matches!(
        repair,
        Some(
            EnableChildSessions
                | VerifyRdpListener
                | ChangeWindows
                | DisableClipboardSync
                | AskForPassword
        )
    ) {
        return Err(CONFIG);
    }
    changes::make(h, &changes::of_repair(repair, switches))?;
    if let Some(policy) = save {
        let _dir = native::pin_policy(&h.directory, true).map_err(|_| ACL)?;
        let path = setup::policy_path(&h.directory);
        if native::policy_exists(&path).map_err(|_| ACL)? {
            native::pin_policy(&path, false).map_err(|_| ACL)?;
        }
        let existing = provisioning(h).ok();
        let mut shares_only = false;
        if let Some(runtime) = h.work_runtime.get() {
            let mut existing = provisioning(h)?;
            existing.shared_folders.clone_from(&policy.shared_folders);
            shares_only = existing == policy && policy.enabled;
            if !shares_only {
                runtime.retire(h).map_err(|_| BUSY)?;
            }
        }
        changes::before_saving(h, existing.as_ref(), &policy, true)?;
        if setup::save_provisioning(&h.directory, &policy).is_err() {
            changes::before_saving(h, existing.as_ref(), &policy, false)?;
            let message = "Second desktop settings could not be saved. Check profile permissions and available space.";
            if h.work_runtime.get().is_none() {
                report(&h.directory, message);
            }
            return Err(message);
        }
        // The atomic replacement is visible even if verification or startup fails.
        let saved_revision = next_revision(setup)?;
        if provisioning(h).as_ref() != Ok(&policy) {
            report(&h.directory, ACL);
            return Err(ACL);
        }
        if policy.enabled && !existing.is_some_and(|policy| policy.enabled) {
            changes::mark_for_restore(h, false)?;
        }
        if by_hand || !policy.enabled {
            note_account(h, policy.enabled);
        }
        if shares_only && let Some(runtime) = h.work_runtime.get() {
            if runtime.update_policy(h, saved_revision, policy).is_err() {
                runtime.interrupt();
                report(&h.directory, RECOVER);
                return Err(RECOVER);
            }
            report(
                &h.directory,
                if runtime.capabilities().desktop_presentation {
                    READY
                } else {
                    APPS_READY
                },
            );
            return Ok(());
        }
    } else if let Some(runtime) = h.work_runtime.get() {
        if matches!(repair, Some(RetryCleanup)) {
            runtime.retry_cleanup().map_err(|_| RECOVER)?;
        }
        runtime.retire(h).map_err(|_| BUSY)?;
    }
    if by_hand
        && repair != Some(AskForPassword)
        && let Ok(policy) = provisioning(h)
    {
        note_account(h, policy.enabled);
    }
    let check = begin(h);
    let host = h.clone();
    std::thread::Builder::new()
        .name("work-startup".into())
        .spawn(move || {
            let retry = repair == Some(RetryCleanup);
            check_for_whoever_signs_in(
                &host,
                guard,
                check,
                by_hand,
                &Pc {
                    signed_in: &signed_in_at_the_screen,
                    somebody_else: &|| somebody_else_is_there(&host),
                    look: Duration::from_secs(1),
                    install: &|by_itself| {
                        let (retry, ask) = (retry && !by_itself, may_ask(repair, by_itself));
                        install(&host, bind, browser.clone(), retry, by_itself, ask)
                    },
                    pause: &settle_pause,
                    gone: &|| confirm_child_gone(&host, &browser),
                    again: &|| {
                        let _ = set_up(&host, None, None, &[], None, false);
                    },
                },
            );
        })
        .map_err(|_| {
            report(
                &h.directory,
                "The second desktop startup check could not start.",
            );
            "The second desktop startup check could not start."
        })?;
    Ok(())
}

/// Windows asks for the password only after a press for just that, and never for a check that began
/// by itself.
fn may_ask(pressed: Option<SetupRepairKind>, by_itself: bool) -> bool {
    pressed == Some(SetupRepairKind::AskForPassword) && !by_itself
}

/// [`nothing_runs`], and no game in the background either: it ends when a device of the PC's sound
/// changes, and it starts without the gate.
#[cfg(any(windows, all(test, target_os = "linux")))]
fn sound_is_free(h: &Shared) -> Option<std::sync::MutexGuard<'_, ()>> {
    let plays =
        (h.background_games.get()).is_some_and(|games| games.busy() || games.status().is_some());
    nothing_runs(h).filter(|_| !plays)
}

#[cfg(windows)]
const SOUND_IN_USE: &str =
    "A stream, a game or the second desktop uses this PC now. End it first, then try again.";
/// Puts the PC's sound right for Work, after somebody pressed for it, and checks Work again.
/// `speakers` is the device they said yes to.
#[cfg(windows)]
pub fn repair_sound(
    h: &Shared,
    kind: SetupRepairKind,
    speakers: Option<&str>,
) -> std::result::Result<(), &'static str> {
    use butterpollo_win_io::audio_route::work;
    if h.work_setup.transport.get().is_none() {
        return Err("The installed host is still starting. Try again shortly.");
    }
    changes::check_windows(h)?;
    // No stream or game starts while Windows' devices change, and none that runs loses its sound.
    let guard = claim_setup(h, None)?;
    let gate = sound_is_free(h).ok_or(SOUND_IN_USE)?;
    let (done, failed) = match (kind, speakers) {
        (SetupRepairKind::RestorePcSpeakers, Some(name)) => (
            work::restore_speakers(&h.directory, name),
            "Windows did not switch to these speakers. Nothing else changed. Choose your speakers in the Windows sound settings, then check again.",
        ),
        (SetupRepairKind::AddVirtualSpeakers, _) => {
            let config = h.config.read().map_err(|_| CONFIG)?.clone();
            (
                work::add_virtual_speakers(&config, &h.directory),
                "Steam’s virtual speakers could not be added. Stream a game to a device once with Steam open, then check again.",
            )
        }
        _ => return Err(CONFIG),
    };
    if let Err(error) = done {
        tracing::warn!(error = %format!("{error:#}"), ?kind, "the PC's sound could not be put right for Work");
        return Err(failed);
    }
    drop((gate, guard));
    configure(h, None, None, None)
}

/// Why a check ended, and what is left to say once Windows confirms that its child session is
/// gone. `None`: only that session was in the way, so the check is worth repeating.
#[derive(Debug, PartialEq, Eq)]
struct Stopped {
    now: &'static str,
    after: Option<&'static str>,
    signing_in: bool,
}
impl From<&'static str> for Stopped {
    fn from(now: &'static str) -> Self {
        let after = (now != RECOVER).then_some(now);
        Self {
            now,
            after,
            signing_in: false,
        }
    }
}

/// The PC around a check. A test stands in for it.
struct Pc<'a> {
    signed_in: &'a dyn Fn() -> Option<SignedIn>,
    /// Whether nobody turned Work on with the account that is at the PC.
    somebody_else: &'a dyn Fn() -> bool,
    /// Between two looks at who is signed in.
    look: Duration,
    /// The check itself, and whether it began without anybody asking for it.
    install: &'a dyn Fn(bool) -> std::result::Result<(), Stopped>,
    pause: &'a dyn Fn(u32) -> Duration,
    gone: &'a dyn Fn() -> bool,
    again: &'a dyn Fn(),
}

/// A check that began by itself and found something else beginning.
const GAVE_WAY: Stopped = Stopped {
    now: PARENT,
    after: None,
    signing_in: false,
};

/// Looks in a row that have to find the same person there, so that Windows has their desktop up.
const UP: u32 = 8;
/// Growing waits (in consecutive 1 s unlocked looks) while Windows is still switching
/// from the sign-in screen to the user's desktop after a restart or PIN sign-in.
const SIGN_IN_WAIT: [u32; 4] = [UP, 15, 25, 40];

/// Windows starts the host before anybody has signed in, and without a sign-in there is nothing
/// to check. So the check runs again for whoever signs in then, and repeats a few times with
/// growing pauses while Windows is still bringing up their desktop, until ready or a real reason.
/// Signing out ends this host, and the service starts another one, which does the same. What
/// nobody asked for (`by_hand`) is only for those who turned Work on.
fn check_for_whoever_signs_in(
    h: &Shared,
    mut guard: Checking,
    mut check: u64,
    by_hand: bool,
    pc: &Pc,
) {
    // After an update Windows signs the person in by itself and locks the PC until they come. That
    // is nobody yet: no session opens behind a lock.
    let mut nobody = (pc.signed_in)().is_none_or(|person| person.locked);
    let mut by_itself = false;
    let mut signing_in_retries = 0usize;
    loop {
        let asked = by_hand && !by_itself;
        let result = if !asked && (pc.somebody_else)() {
            tracing::info!("Work does not start by itself for this Windows account");
            Err(NOT_THEIRS.into())
        } else {
            (pc.install)(by_itself)
        };
        let wait = match &result {
            Ok(()) => None,
            // Turning Work on is a check of its own.
            Err(stopped) => {
                // Somebody can be signing in just as the host starts, or right
                // after a restart and PIN sign-in, and has no desktop yet.
                if *stopped == GAVE_WAY || (nobody && stopped.now != DISABLED) {
                    Some((UP, false))
                } else if !asked && stopped.signing_in && signing_in_retries < SIGN_IN_WAIT.len() {
                    let need = SIGN_IN_WAIT[signing_in_retries];
                    signing_in_retries += 1;
                    Some((need, true))
                } else {
                    None
                }
            }
        };
        end_check(h, guard, check, result, pc.pause, pc.gone, pc.again);
        let Some((need, retried)) = wait else {
            return;
        };
        if retried {
            tracing::info!(
                attempt = signing_in_retries,
                wait_s = need,
                "Work waits for Windows sign-in to finish before checking again"
            );
        }
        let Some(claimed) = after_sign_in(h, check, pc, need) else {
            return;
        };
        guard = claimed;
        (nobody, by_itself) = (false, true);
        tracing::info!("Work is checked now that somebody has signed in");
        check = begin(h);
    }
}

/// The setup for a check that nobody asked for, as soon as somebody sits at the PC and nothing
/// runs on it. `None` once `check` is no longer the last one, or the host ends.
fn after_sign_in(h: &Shared, check: u64, pc: &Pc, need: u32) -> Option<Checking> {
    let (mut who, mut looks) = (None, 0);
    let over = || !is_last(h, check);
    loop {
        std::thread::sleep(pc.look);
        if over() {
            return None;
        }
        // Another person, a lock or a sign-out starts the count anew.
        let there = (pc.signed_in)()
            .filter(|person| !person.locked)
            .map(|person| person.since);
        looks = if there.is_some() && there == who {
            looks + 1
        } else {
            0
        };
        who = there;
        if looks < need {
            continue;
        }
        // Somebody saves the setup or an update is being installed: look again later.
        let Ok(guard) = claim_setup(h, None) else {
            continue;
        };
        if over() {
            return None;
        }
        if nothing_runs(h).is_some() {
            return Some(guard);
        }
    }
}

/// Holds back every start of a stream or game for as long as it is kept. Asked with the setup
/// claimed, which counts as Work by itself.
fn nothing_runs(h: &Shared) -> Option<std::sync::MutexGuard<'_, ()>> {
    let gate = h.launch_transition.try_lock().ok()?;
    let work = h.work_runtime.get().is_some_and(|work| work.is_busy());
    // Only an update being installed is asked about after Work, and none was when the setup was
    // claimed. Nothing else hides behind that answer.
    let free = matches!(
        crate::power_action::busy_beside_gate(h),
        None | Some(butterpollo_session::power_action::Busy::Work)
    );
    (free && !work).then_some(gate)
}

/// Runs the check's session, and once more if it says so. Whatever has begun since the check
/// did, or during its first session, goes before a check that nobody asked for. Its session gets
/// the gate and keeps it until it says that it opens, which is where every other check stands
/// beside a stream too.
fn in_turn<T>(
    h: &Shared,
    by_itself: bool,
    mut session: impl FnMut(
        u64,
        Option<std::sync::MutexGuard<'_, ()>>,
    ) -> std::result::Result<(T, bool), Stopped>,
) -> std::result::Result<T, Stopped> {
    let mut generation = 1;
    loop {
        let gate = if by_itself {
            Some(nothing_runs(h).ok_or(GAVE_WAY)?)
        } else {
            None
        };
        let (found, again) = session(generation, gate)?;
        if !again {
            return Ok(found);
        }
        tracing::warn!("Work startup measurement begins once more");
        generation += 1;
    }
}

pub(super) fn is_off(h: &Shared) -> bool {
    readiness(&h.directory) == DISABLED
}

fn begin(h: &Shared) -> u64 {
    h.work_setup.asked.store(false, Ordering::Release);
    // What the last check went without says nothing about this one.
    h.work_setup.offered.lock().unwrap().newest = WorkerLink::default();
    report(&h.directory, CHECKING);
    h.work_setup.checks.fetch_add(1, Ordering::AcqRel) + 1
}

pub(super) fn is_last(h: &Shared, check: u64) -> bool {
    !h.stop.load(Ordering::Acquire)
        && !h.restart.load(Ordering::Acquire)
        && h.work_setup.checks.load(Ordering::Acquire) == check
}

/// Say how the check ended. A child session that did not provably end is asked after once
/// others may change the setup again, also with Work turned off since.
fn end_check(
    h: &Shared,
    guard: Checking,
    check: u64,
    result: std::result::Result<(), Stopped>,
    pause: impl Fn(u32) -> Duration,
    gone: impl Fn() -> bool,
    again: impl FnOnce(),
) {
    let Err(stopped) = result else {
        h.work_setup.repeated.store(false, Ordering::Release);
        tracing::info!("Work passed its startup check");
        let whole = h
            .work_runtime
            .get()
            .is_some_and(|r| r.capabilities().desktop_presentation);
        report(&h.directory, if whole { READY } else { APPS_READY });
        return;
    };
    report(&h.directory, stopped.now);
    if !cleanup_pending_at(&h.directory) {
        changes::put_back(h, check);
        return;
    }
    h.work_setup.closing.store(check, Ordering::Release);
    drop(guard);
    settle(h, check, &stopped, pause, gone, again);
    stop_closing(h, check);
}

/// From here on `check` is over for everybody who asks. A later check's own mark stays.
fn stop_closing(h: &Shared, check: u64) {
    let closing = &h.work_setup.closing;
    let _ = closing.compare_exchange(check, 0, Ordering::AcqRel, Ordering::Acquire);
}

/// Windows can take longer to close a child session than the check waits for it. Asked only once,
/// the note of it kept the host busy, and every update waiting, until somebody pressed
/// "Retry cleanup". So ask again until Windows confirms the end or another check begins.
fn settle(
    h: &Shared,
    check: u64,
    stopped: &Stopped,
    pause: impl Fn(u32) -> Duration,
    gone: impl Fn() -> bool,
    again: impl FnOnce(),
) {
    let current = || is_last(h, check);
    for round in 0.. {
        if round == SOON {
            stop_closing(h, check);
        }
        let until = Instant::now() + pause(round);
        while Instant::now() < until && current() {
            std::thread::sleep((pause(round) / 8).min(Duration::from_secs(1)));
        }
        if !current() {
            return;
        }
        // Somebody saves the setup or an update is being installed: look again later.
        let Ok(guard) = claim_setup(h, None) else {
            continue;
        };
        if current() && gone() {
            // The setup may have something newer to say.
            let unchanged = readiness(&h.directory) == stopped.now;
            if unchanged {
                report(&h.directory, stopped.after.unwrap_or(MEASURE));
            }
            tracing::info!(
                round,
                reason = stopped.after,
                "Windows confirmed the end of the Work check's child session"
            );
            changes::put_back(h, check);
            drop(guard);
            // Once only, or a PC that always closes late would open sessions for ever. Never beside
            // a stream or game that starts or runs by now: the check captures and encodes too.
            if unchanged
                && stopped.after.is_none()
                && crate::power_action::idle(h).is_some()
                && !h.work_setup.repeated.swap(true, Ordering::AcqRel)
            {
                again();
            }
            h.maintain_wake().notify_one();
            return;
        }
    }
}

/// The rounds of the first minute. A session that is still there then may stay for hours.
const SOON: u32 = 10;
/// Close together at first, for a session that is just signing out, then once a minute.
pub(in crate::workstation) fn settle_pause(round: u32) -> Duration {
    Duration::from_secs(match round {
        0..=4 => 2,
        5..SOON => 10,
        _ => 60,
    })
}

/// Only looks. A child session that is still there is never adopted or ended from here.
fn confirm_child_gone(h: &Shared, browser: &Arc<dyn BrowserPeers>) -> bool {
    #[cfg(test)]
    if let Some(gone) = h.work_setup.gone.get() {
        return gone(h);
    }
    let Ok(_dir) = native::pin_policy(&h.directory, true) else {
        return false;
    };
    let host = Arc::downgrade(h);
    let desk = provider(host, false, false, 0, Approved::new(), browser.clone());
    clear_note(&h.directory, &desk).is_ok()
}

/// An empty note says nothing about a close that was not confirmed, so Windows is asked in any case.
/// All it can name belongs to the child session. Without one, a damaged or unknown note has nothing
/// left to say and must not keep the host busy for ever.
fn clear_note(profile: &Path, desk: &impl Recovery) -> anyhow::Result<()> {
    desk.restore_if_owned(&desktop(1))?;
    RecoveryJournalV2::open(profile)
        .and_then(|mut journal| journal.unwind(0, desk))
        .or_else(|error| {
            tracing::warn!(%error, "the damaged Work recovery journal is set aside");
            RecoveryJournalV2::set_aside(profile)
        })
}

fn next_revision(setup: &Setup) -> std::result::Result<u64, &'static str> {
    setup
        .revision
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
        .map(|n| n + 1)
        .map_err(|_| RECOVER)
}

fn provider(
    host: Weak<Host>,
    playback: bool,
    microphone: bool,
    initial: u64,
    apps: Approved,
    browser: Arc<dyn BrowserPeers>,
) -> DesktopServices {
    // Internal identities are never inserted into the local launch catalog.
    let mut ids = (1..=(1u64 << 53) - 1)
        .rev()
        .filter(|id| !apps.contains_key(id));
    let desktop_id = ids.next().expect("bounded application catalog");
    let terminal_id = ids.next().expect("bounded application catalog");
    DesktopServices {
        desktop_id,
        terminal_id,
        surfaces: Mutex::default(),
        browser_app: AtomicU64::default(),
        browser_surface: Default::default(),
        desktop_verified: AtomicBool::new(false),
        selected: Arc::default(),
        transfers: Mutex::default(),
        #[cfg(target_os = "linux")]
        worker: host
            .upgrade()
            .map(|h| WorkerLink::in_profile(&h.directory))
            .unwrap_or_default(),
        #[cfg(any(windows, target_os = "macos"))]
        worker: WorkerLink::default(),
        host,
        playback,
        microphone,
        initial,
        apps,
        admission: Mutex::default(),
        started: AtomicBool::new(false),
        playback_route: Arc::default(),
        microphone_route: Arc::default(),
        listening: Arc::default(),
        observed: Mutex::default(),
        silence: Mutex::default(),
        counters: Mutex::default(),
        epoch: Arc::new(AtomicU64::new(1)),
        uploads: Mutex::default(),
        policy: Mutex::default(),
        browser,
        sockets: Mutex::default(),
        browser_live: Arc::default(),
        browser_viewers: Mutex::default(),
        browser_drivers: Mutex::default(),
        decision: Mutex::default(),
        for_game: false,
        games: OnceLock::new(),
    }
}

pub(super) struct NoBrowser;
impl BrowserPeers for NoBrowser {
    fn signal(&self, _: u64, _: BrowserSession, _: &Value) -> anyhow::Result<Option<Value>> {
        anyhow::bail!("a background game has no browser")
    }
    fn video(&self, _: &Attachment, _: &AccessUnit) -> bool {
        false
    }
    fn pending(&self, _: &Attachment) -> bool {
        false
    }
    fn close(&self, _: u64) {}
    fn interrupt(&self) {}
}

/// The services of one background game. Its worker refuses everything that
/// belongs to Work, and no device can attach to them.
pub(in crate::workstation) fn for_game(
    host: Weak<Host>,
    app: u32,
    video: butterpollo_media_policy::workstation::app_video::AppVideo,
) -> DesktopServices {
    let apps = Approved::from([(app.into(), Default::default())]);
    let mut services = provider(host, true, false, app.into(), apps, Arc::new(NoBrowser));
    services.worker = services.worker.with_video(video).for_game(app);
    #[cfg(windows)]
    {
        services.worker = services.worker.drawn(60);
    }
    services.for_game = true;
    services
}

fn install(
    h: &Shared,
    bind: IpAddr,
    browser: Arc<dyn BrowserPeers>,
    cleanup: bool,
    by_itself: bool,
    ask: bool,
) -> std::result::Result<(), Stopped> {
    let policy = provisioning(h)?;
    validate(h, &policy)?;
    if cleanup {
        let _dir = native::pin_policy(&h.directory, true).map_err(|_| ACL)?;
        let services = provider(
            Arc::downgrade(h),
            false,
            false,
            0,
            Approved::new(),
            browser.clone(),
        );
        clear_note(&h.directory, &services).map_err(|_| RECOVER)?;
    }
    if !policy.enabled {
        return Err(DISABLED.into());
    }
    let _dir = native::pin_policy(&h.directory, true).map_err(|_| ACL)?;
    if policy.applications.is_empty()
        && policy.presentation_default == setup::PresentationMode::Apps
    {
        return Err(CONFIG.into());
    }
    #[cfg(windows)]
    {
        // The host starts the codec probe before Work. Only the background startup
        // check waits for it, never the console or the path that restores Windows.
        h.wait_for_startup_codecs_blocking(RDP_PATIENCE);
        changes::check_windows(h)?;
    }
    let desk = provider(
        Arc::downgrade(h),
        false,
        false,
        0,
        Approved::new(),
        browser.clone(),
    );
    check_left_game(&h.directory, &desk)?;
    #[cfg(windows)]
    workstation::inventory()
        .and_then(|i| i.check_child_parent())
        .map_err(|error| refused_check("child_parent_err", &error, PARENT))?;
    #[cfg(windows)]
    if workstation::rdp::replacement_configured() {
        tracing::warn!(
            stage = "rdp_err",
            reason = REPLACED,
            "Work startup check failed"
        );
        return Err(REPLACED.into());
    }
    #[cfg(windows)]
    once_up(
        workstation::rdp::check,
        workstation::rdp::may_come_up,
        || live(h),
        RDP_PATIENCE,
        Duration::from_millis(500),
    )
    .map_err(|error| refused_check("rdp_err", &error, LISTENER))?;
    #[cfg(any(windows, target_os = "macos"))]
    let config = h.config.read().map_err(|_| CONFIG)?.clone();
    #[cfg(target_os = "linux")]
    let config = {
        native::preflight()?;
        h.config.read().map_err(|_| CONFIG)?.clone()
    };
    let picture = policy.picture.unwrap_or_default();
    let mode = StreamMode::from(picture);
    browser.set_mode(mode);
    let video = Negotiated::webrtc(
        mode.width,
        mode.height,
        mode.fps,
        WebRtcCodec::H264,
        false,
        mode.bitrate_kbps,
        2,
    );
    #[cfg(target_os = "linux")]
    let (config, card) = super::card::choose(config, &video)?;
    let needs_one = policy.presentation_default == setup::PresentationMode::Apps;
    let mut apps = Approved::new();
    let mut images = vec![];
    let refused = BTreeMap::new();
    #[cfg(windows)]
    let mut refused = refused;
    // One wait for all of them together, as at each session's start.
    let until = patience_ends();
    for app in &policy.applications {
        // One that is gone must not take the others with it.
        #[cfg(not(windows))]
        let program = app.path.as_path();
        #[cfg(windows)]
        let program = match installed_program(&app.path) {
            Ok(program) => program,
            Err(reason) => {
                // Without a reason it is only left out.
                refused.extend(reason.map(|reason| (app.id, reason)));
                continue;
            }
        };
        #[cfg(windows)]
        let program = &program;
        let Ok(image) = pin_application(program, until) else {
            continue;
        };
        images.push(
            ApprovedApplication::new(
                app.id,
                #[cfg(windows)]
                &app.path,
                &image,
                &video,
                &config,
            )
            .map_err(|_| CONFIG)?,
        );
        apps.insert(app.id, Default::default());
    }
    note_left_out(
        h,
        &policy,
        &refused,
        |id| apps.contains_key(&id),
        WorkerLink::default(),
    )?;
    let mut services = provider(
        Arc::downgrade(h),
        policy.playback,
        policy.microphone,
        images.first().map_or(0, ApprovedApplication::id),
        apps,
        browser,
    );
    let mut video =
        butterpollo_media_policy::workstation::app_video::AppVideo::project(&video, &config)
            .map_err(|_| CONFIG)?;
    video.own_size = picture.matches_device();
    services.worker = services.worker.with_video(video);
    #[cfg(windows)]
    {
        services.worker = services.worker.drawn(mode.fps);
    }
    // Without the sound server's programs there is nothing to try.
    #[cfg(target_os = "linux")]
    if !native::installed(true) {
        services.worker.without().set(Missing {
            playback: policy.playback.then(|| RefusalReason::ChildAudio.into()),
            microphone: policy
                .microphone
                .then(|| RefusalReason::ChildMicrophone.into()),
        });
    }
    #[cfg(target_os = "linux")]
    if let Some(node) = card {
        let host = Arc::downgrade(h);
        services.worker = services.worker.with_card(node, move |trouble| {
            if let Some(h) = host.upgrade() {
                super::card::told(&h.warnings, trouble);
            }
        });
    }
    h.work_setup.revision.fetch_max(1, Ordering::AcqRel);
    services.policy = Mutex::new((provisioning_revision(h), policy.clone()));
    if policy.presentation_default == setup::PresentationMode::Desktop {
        services
            .selected
            .store(services.desktop_id, Ordering::Release);
    }
    if cleanup_pending_at(&h.directory) {
        clear_note(&h.directory, &services).map_err(|_| RECOVER)?;
    }
    let mut journal = RecoveryJournalV2::open(&h.directory).map_err(|_| RECOVER)?;
    // The page shows where the question for the password stands.
    h.work_setup.offered.lock().unwrap().newest = services.worker.clone();
    #[cfg(windows)]
    prepare_sound_with(policy.playback, || {
        butterpollo_win_io::audio_route::prepare_workstation_speakers(&config, &h.directory, || {
            live(h)
        })
    })?;
    let mut check = provisioned_desktop(
        if ask {
            SignIn::LocalWindowsPrompt
        } else {
            SignIn::Automatic
        },
        images.clone(),
        services.worker.clone(),
        policy.playback,
        policy.microphone,
        needs_one,
    )
    .map_err(|_| CONFIG)?;
    if !live(h) {
        return Err(DISABLED.into());
    }
    // Somebody typed the password for this session, and a new one would ask once more.
    let mut kept = None;
    let (proof, closed, restored, unopened, prompted) =
        in_turn(h, by_itself, |generation, gate| {
            journal
                .prepare(generation, vec![desktop(generation)])
                .map_err(|_| RECOVER)?;
            h.work_setup.asked.store(true, Ordering::Release);
            drop(gate);
            let proof = measure(&mut check, &services, generation);
            let unopened = check.unopened_applications().to_vec();
            #[cfg(windows)]
            let mut unopened = unopened;
            #[cfg(windows)]
            if proof.is_ok() {
                for id in not_started(&mut check, &services, &images, &unopened, generation) {
                    refused.insert(id, Refusal::NotStarted);
                    unopened.push(id);
                }
            }
            if ask && proof.is_ok() {
                kept = Some(generation);
                return Ok(((proof, true, true, unopened, true), false));
            }
            let closed = end_checked(&mut check, generation);
            // Always perform the independent ownership check, even on a failed
            // helper acknowledgement. An uncertain desktop remains journalled.
            let restored = journal.unwind(0, &services).is_ok();
            let prompted = check.prompted();
            // The first sound of a PC that has just started can stir its virtual speakers.
            let again = match &proof {
                Err(error) => closed && restored && check.opens_once_more(error),
                Ok(_) => false,
            };
            let proof = match proof {
                Err(error) if !again => {
                    Err(check.refusal(&error).map_or(error, |why| why.into_error()))
                }
                other => other,
            };
            Ok(((proof, closed, restored, unopened, prompted), again))
        })?;
    services.apps.retain(|id, _| !unopened.contains(id));
    // Publish even a sole worker or rehearsal refusal. Recovery failures still take priority.
    let offered = note_left_out(
        h,
        &policy,
        &refused,
        |id| services.apps.contains_key(&id),
        services.worker.clone(),
    );
    let proof = measurement_result(proof, closed, restored, prompted)?;
    let may_open = || -> std::result::Result<TcpListener, Stopped> {
        policy.check_runnable(services.capabilities().desktop_presentation).map_err(|_| {
            #[cfg(windows)]
            { "Windows could not verify isolated full desktop capture. Check the child display, WGC and hardware encoder in Setup." }
            #[cfg(target_os="linux")]
            {            CHILD_DESKTOP }
            #[cfg(target_os = "macos")]
            { crate::workstation::MACOS_UNAVAILABLE }
        })?;
        if !live(h) || provisioning(h)? != policy {
            return Err(DISABLED.into());
        }
        offered?;
        TcpListener::bind((bind, policy.port)).map_err(|_| PORT_TAKEN.into())
    };
    let socket = may_open().or_else(|stopped| {
        // Nothing is left open that no device can reach.
        if let Some(generation) = kept {
            let closed = end_checked(&mut check, generation);
            let restored = journal.unwind(0, &services).is_ok();
            measurement_result(Ok(()), closed, restored, ask)?;
        }
        Err(stopped)
    })?;
    images.retain(|image| !unopened.contains(&image.id()));
    services.initial = images.first().map_or(0, ApprovedApplication::id);
    // The game's sound needs the same isolated output, just measured.
    if policy.background_games
        && services.playback_on()
        && let Some(games) = crate::workstation::games::windows::provide(h, &proof)
    {
        let _ = services.games.set(games);
    }
    let desktop = if kept.is_some() {
        check.keep(&unopened);
        check
    } else {
        drop(check);
        provisioned_desktop(
            SignIn::Automatic,
            images,
            services.worker.clone(),
            policy.playback,
            policy.microphone,
            needs_one,
        )
        .map_err(|_| CONFIG)?
    };
    WorkstationRuntime::register(h, &proof, Arc::new(services), socket, desktop, kept).map_err(
        |_| "Second desktop registration failed. Check the TLS identity, local policy and recovery journal.",
    )?;
    Ok(())
}

/// Before opening a second desktop check (and before Windows asks for the
/// password), ensure virtual speakers are installed and the PC's sound has
/// rested. While waiting, readiness stays [`CHECKING`] with no password
/// prompt open. Returns `Err(DISABLED)` only if the host stopped mid-wait.
#[cfg(any(windows, all(test, target_os = "linux")))]
fn prepare_sound_with(
    playback: bool,
    prepare: impl FnOnce() -> butterpollo_session::workstation::supervisor::SoundSettle,
) -> std::result::Result<(), Stopped> {
    if !playback {
        return Ok(());
    }
    if prepare() == butterpollo_session::workstation::supervisor::SoundSettle::Stopped {
        return Err(DISABLED.into());
    }
    Ok(())
}

/// After a restart this host can be there before Windows' Remote Desktop service. Nobody asked
/// again then, and Work stayed off until somebody pressed "Check again".
#[cfg(windows)]
const RDP_PATIENCE: Duration = Duration::from_secs(20);

/// Only a transient refusal gets the same grace period as the real startup check.
/// A successful check or a definite refusal ends it immediately.
#[cfg(windows)]
pub fn listener_starting(h: &Shared, transient: bool) -> bool {
    let mut since = h.work_setup.listener_since.lock().unwrap();
    if !transient {
        *since = None;
        return false;
    }
    since.get_or_insert_with(Instant::now).elapsed() < RDP_PATIENCE
}

/// Repeats `check` for as long as only something that is still starting is missing. Everything
/// else is an answer at once.
#[cfg(any(windows, all(test, target_os = "linux")))]
fn once_up(
    check: impl Fn() -> anyhow::Result<()>,
    may_come_up: impl Fn(&anyhow::Error) -> bool,
    live: impl Fn() -> bool,
    patience: Duration,
    look: Duration,
) -> anyhow::Result<()> {
    let started = Instant::now();
    loop {
        match check() {
            Err(error) if may_come_up(&error) && live() && started.elapsed() < patience => {
                std::thread::sleep(look);
            }
            result => return result,
        }
    }
}

/// Asked before the general check, which only says that some session is open.
fn check_left_game(
    profile: &Path,
    desk: &impl crate::workstation::recovery::Recovery,
) -> std::result::Result<(), &'static str> {
    match crate::workstation::games::windows::left_behind(profile, desk) {
        Ok(false) => Ok(()),
        Ok(true) => {
            tracing::warn!(
                "a background game of an earlier run is still open in its own Windows session; Work and background games stay off until the PC's user signs out of Windows"
            );
            Err(GAME_LEFT)
        }
        Err(error) => {
            tracing::warn!(%error, "the background game's recovery journal can't be read");
            Err(RECOVER)
        }
    }
}

/// Log which step and Windows number refused a check that runs before the
/// helper does. Never the error's text, which can hold paths or identities.
fn refused_check(stage: &'static str, error: &anyhow::Error, reason: &'static str) -> &'static str {
    let refusal = workstation::refusal::classify(error, RefusalReason::OwnerConsole);
    tracing::warn!(
        stage,
        step = refusal.step.map(RefusalStep::code),
        status = refusal.status,
        reason,
        "Work startup check failed"
    );
    reason
}

fn pin_application(
    #[cfg(windows)] program: &Found,
    #[cfg(not(windows))] program: &Path,
    until: Instant,
) -> std::result::Result<ApprovedExecutable, &'static str> {
    patiently(program, until).map_err(|error| refused_check("application_err", &error, CONFIG))
}

/// Whether Windows confirmed the end of the check's session. On a busy PC it can name the session
/// as connected for longer than the helper waits before the sign-out. The helper goes on from there
/// when it is asked again. Nobody else may sign that session out later, and it would block Work.
pub(in crate::workstation) fn end_checked(check: &mut impl ChildDesktop, generation: u64) -> bool {
    end_with_patience(check, generation, std::thread::sleep)
}

fn end_with_patience(
    check: &mut impl ChildDesktop,
    generation: u64,
    pause: impl Fn(Duration),
) -> bool {
    // The owner retains proof across transient pre-logoff failures. Keep it
    // alive for a bounded retry window even if verify_closed returns at once.
    (0..=10).any(|round| {
        if round != 0 {
            pause(Duration::from_secs(1));
        }
        check.end(generation).is_ok()
    })
}

fn measurement_result<T>(
    proof: Result<T>,
    closed: bool,
    restored: bool,
    asked: bool,
) -> std::result::Result<T, Stopped> {
    // What the check itself found is not lost behind an end that comes later.
    let unclosed = |after| Stopped {
        now: RECOVER,
        signing_in: false,
        after,
    };
    if !restored {
        let stage = if proof.is_err() {
            "measurement_and_restore_err"
        } else if !closed {
            "close_and_restore_err"
        } else {
            "restore_err"
        };
        tracing::warn!(stage, reason = RECOVER, "Work startup recovery incomplete");
        return Err(unclosed(
            proof.err().map(|error| measurement_reason(&error, asked)),
        ));
    }
    let proof = proof.map_err(|err| {
        let reason = measurement_reason(&err, asked);
        tracing::warn!(
            stage = "measurement_err",
            reason,
            "Work startup measurement failed"
        );
        let mut stopped = Stopped::from(reason);
        // Right after a restart the second desktop can take longer to come up than one check waits.
        stopped.signing_in = !asked
            && butterpollo_session::workstation::supervisor::Refusal::from_error(&err).is_some_and(
                |r| {
                    r.reason == RefusalReason::ChildDesktop
                        || r.reason == RefusalReason::OwnerConsole
                            && matches!(
                                r.step,
                                Some(RefusalStep::InputDesktop | RefusalStep::ConsoleSignIn)
                            )
                },
            );
        stopped
    })?;
    if !closed {
        tracing::warn!(
            stage = "close_err",
            reason = RECOVER,
            "Work startup close unconfirmed"
        );
        return Err(unclosed(None));
    }
    Ok(proof)
}

#[cfg(windows)]
/// Offer only the Store apps that passed the check in both sessions. An interrupted check
/// cannot establish that the package Windows has now is still the one the worker holds.
fn not_started(
    d: &mut impl ChildDesktop,
    services: &DesktopServices,
    images: &[ApprovedApplication],
    unopened: &[u64],
    generation: u64,
) -> Vec<u64> {
    let started = Instant::now();
    let session = d
        .pinned_worker(generation)
        .ok()
        .flatten()
        .map(|pin| ProviderSession {
            generation,
            identity: pin.target,
        });
    let opened = images
        .iter()
        .filter(|app| app.is_store_app() && !unopened.contains(&app.id()));
    let refused: Vec<u64> = opened
        .filter(|app| {
            let tried = session.as_ref().map(|session| {
                services
                    .worker
                    .rehearse(session, app, &|| services.active())
                    .map_err(|error| {
                        // Not Windows' answer: something stopped the try itself.
                        tracing::warn!(
                            application = app.id(),
                            "Work could not try an app from the Microsoft Store: {error:#}"
                        );
                    })
            });
            tried != Some(Ok(true))
        })
        .map(ApprovedApplication::id)
        .collect();
    tracing::debug!(
        elapsed_ms = started.elapsed().as_millis() as u64,
        refused = refused.len(),
        "Work tried its apps from the Microsoft Store"
    );
    refused
}

fn measure(
    d: &mut impl ChildDesktop,
    services: &DesktopServices,
    generation: u64,
) -> Result<IsolationEvidence> {
    let started = Instant::now();
    let step = |stage: &'static str| {
        tracing::warn!(
            stage,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "Work startup measurement step failed"
        );
        Unavailable
    };
    let link = &services.worker;
    let pair = d.connect(generation).inspect_err(|err| {
        #[cfg(windows)]
        let clipboard = clipboard_refusal(err).map(ClipboardRefusal::code);
        #[cfg(not(windows))]
        let clipboard: Option<&'static str> = None;
        tracing::warn!(
            stage = "connect_err",
            reason = RefusalReason::from_error(err)
                .map(RefusalReason::code)
                .unwrap_or("unspecified"),
            clipboard,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "Work startup measurement step failed"
        );
    })?;
    let pin = d
        .pinned_worker(generation)
        .map_err(|_| step("pin_err"))?
        .ok_or_else(|| step("pin_missing"))?;
    let session = ProviderSession {
        generation,
        identity: pin.target.clone(),
    };
    let first = link.observe(&session).map_err(|_| step("observe1_err"))?;
    require(
        first.session == pin && d.recheck(generation).map_err(|_| step("recheck1_err"))? == pair,
    )
    .map_err(|_| step("session_mismatch1"))?;
    let verified = first.verify().map_err(|_| step("verify_err"))?;
    let probe = link
        .call(
            &session,
            Operation::Desktop {
                app: services.desktop_id,
                generation: session.generation,
            },
            &|| services.active(),
        )
        .map_err(|_| step("desktop_probe_err"))?;
    services.desktop_verified.store(
        matches!(probe, Answer::Frame(n) if n != 0),
        Ordering::Release,
    );
    let next = link.observe(&session).map_err(|_| step("observe2_err"))?;
    verified
        .revalidate(&next)
        .map_err(|_| step("revalidate_err"))?;
    require(
        d.recheck(generation).map_err(|_| step("recheck2_err"))? == pair
            && d.pinned_worker(generation)
                .map_err(|_| step("pin2_err"))?
                .as_ref()
                == Some(&pin),
    )
    .map_err(|_| step("session_mismatch2"))?;
    Ok(next)
}
#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;
    use butterpollo_session::workstation::store_app::Unsupported;

    #[test]
    fn a_session_that_windows_closes_slowly_is_asked_to_end_once_more() {
        use butterpollo_session::workstation::{
            SessionEvidence, child::ChildSessions, provider::ProviderError,
        };
        struct Slow(u32, u32);
        impl ChildDesktop for Slow {
            fn connect(&mut self, _: u64) -> Result<ChildSessions> {
                unreachable!()
            }
            fn recheck(&mut self, _: u64) -> Result<ChildSessions> {
                unreachable!()
            }
            fn pinned_worker(&self, _: u64) -> Result<Option<SessionEvidence>> {
                unreachable!()
            }
            fn end(&mut self, generation: u64) -> Result<()> {
                assert_eq!(generation, 4);
                self.1 += 1;
                if self.1 > self.0 {
                    Ok(())
                } else {
                    Err(ProviderError::Unavailable)
                }
            }
        }
        for (refused, ended, asked) in [(0, true, 1), (1, true, 2), (9, true, 10), (20, false, 11)]
        {
            let mut check = Slow(refused, 0);
            let waited = std::cell::Cell::new(Duration::ZERO);
            assert_eq!(
                end_with_patience(&mut check, 4, |d| waited.set(waited.get() + d)),
                ended
            );
            assert_eq!(waited.get(), Duration::from_secs(u64::from(asked - 1)));
            assert_eq!(check.1, asked);
        }
    }

    #[test]
    fn two_writers_of_one_setup_revision_have_exactly_one_winner() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let gate = std::sync::Barrier::new(2);
        // Exercise the same writer guard without requiring an elevated
        // test process to own the disposable profile as Administrators.
        let save = |port| {
            gate.wait();
            let _guard = claim_setup(host, Some(0))?;
            setup::save_provisioning(
                &host.directory,
                &WorkstationProvisioning {
                    port,
                    ..Default::default()
                },
            )
            .unwrap();
            next_revision(&host.work_setup)?;
            Ok::<_, &'static str>(port)
        };
        let (a, b) = std::thread::scope(|scope| {
            let other = scope.spawn(|| save(55422));
            let local = save(55423);
            (other.join().unwrap(), local)
        });
        let winner = match (a, b) {
            (Ok(port), Err(STALE_SETUP)) | (Err(STALE_SETUP), Ok(port)) => port,
            _ => panic!("expected exactly one accepted save"),
        };
        assert_eq!(provisioning_revision(host), 1);
        assert!(matches!(claim_setup(host, Some(0)), Err(STALE_SETUP)));
        assert_eq!(
            setup::load_provisioning(&host.directory)
                .unwrap()
                .unwrap()
                .port,
            winner
        );
        assert!(claim_setup(host, Some(1)).is_ok());
        assert!(claim_setup(host, None).is_ok());
    }
    #[test]
    fn cleanup_preserves_the_original_failure_when_restoration_is_confirmed() {
        for closed in [false, true] {
            assert_eq!(
                measurement_result::<()>(Err(Unavailable), closed, true, false),
                Err(MEASURE.into())
            );
            assert_eq!(
                measurement_result::<()>(Err(Unavailable), closed, false, false),
                Err(Stopped {
                    now: RECOVER,
                    signing_in: false,
                    after: Some(MEASURE)
                })
            );
        }
        assert_eq!(
            measurement_result(Ok(()), false, true, false),
            Err(RECOVER.into())
        );
        assert_eq!(measurement_result(Ok(()), true, true, false), Ok(()));
    }
    #[test]
    fn owner_refusals_select_the_failed_check_without_masking_uncertain_cleanup() {
        use RefusalReason::*;
        use StartupBlocker::*;
        let path = Path::new("workstation-owner-blocker-test");
        for (reason, row) in [
            (OwnerConsole, Provider),
            (OwnerControl, Provider),
            (OwnerSignIn, Provider),
            (OwnerIdentity, Isolation),
            (OwnerRedirection, Isolation),
            (OwnerPlayback, Audio),
            (OwnerMicrophone, Microphone),
            (ChildMicrophone, Microphone),
            (OwnerSecurityKey, Isolation),
        ] {
            let message = reason.text();
            let proof = Err::<(), _>(reason.into_error());
            assert_eq!(
                measurement_result(proof.clone(), false, true, false),
                Err(message.into())
            );
            assert_eq!(
                measurement_result(proof, true, false, false),
                Err(Stopped {
                    now: RECOVER,
                    signing_in: false,
                    after: Some(message)
                }),
                "the check's own reason comes back once the end is confirmed"
            );
            report(path, message);
            assert_eq!(blocker(path), Some(row));
        }
        report(path, DISABLED);
    }

    /// An updater or a virus scanner that has a program for a moment doesn't
    /// cost Work that program.
    #[cfg(windows)]
    #[test]
    fn the_check_waits_for_a_program_that_is_being_updated() {
        let fixture = crate::state::test_support::Fixture::new();
        let folder = std::fs::canonicalize(&fixture.host.directory).unwrap();
        let folder = folder.to_str().unwrap().trim_start_matches(r"\\?\");
        let program = Path::new(folder).join("app.exe");
        std::fs::write(&program, b"MZ").unwrap();
        let found = installed_program(&program).unwrap();
        let writer = std::fs::OpenOptions::new()
            .write(true)
            .open(&program)
            .unwrap();
        let updater = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(writer);
        });
        pin_application(&found, Instant::now() + Duration::from_secs(30)).unwrap();
        updater.join().unwrap();
    }

    fn sign_in_failure(step: RefusalStep, status: i32) -> ProviderError {
        let mut r = RefusalReason::OwnerSignIn.at(step);
        r.status = Some(status);
        r.into_error()
    }

    #[test]
    fn a_silent_start_that_windows_refuses_asks_for_the_password() {
        let socket = sign_in_failure(RefusalStep::Disconnected, 516);
        for asked in [false, true] {
            assert_eq!(
                sign_in_reason(&socket, asked, || panic!("no sign-in yet")),
                RDP_SOCKET
            );
        }
        for error in [
            sign_in_failure(RefusalStep::Disconnected, 2055),
            sign_in_failure(RefusalStep::Disconnected2055, 5),
            // `SEC_E_NO_CREDENTIALS`.
            sign_in_failure(
                RefusalStep::Disconnected2055Credentials,
                0x8009_030E_u32.cast_signed(),
            ),
        ] {
            assert_eq!(sign_in_reason(&error, false, || None), PASSWORD);
            assert_eq!(
                sign_in_reason(&error, false, || Some(true)),
                PASSWORD_EACH_TIME
            );
            let guard = || panic!("the password was typed, so this is another reason");
            assert_eq!(sign_in_reason(&error, true, guard), PASSWORD_REFUSED);
        }
    }

    /// Each end of the question has its own sentence, and the button again.
    #[test]
    fn a_question_without_an_answer_says_what_happened_and_can_be_asked_again() {
        let closed = sign_in_failure(RefusalStep::Disconnected, 7943);
        let late = RefusalReason::OwnerSignIn.at(RefusalStep::PasswordLate);
        let front = RefusalReason::OwnerSignIn.at(RefusalStep::PasswordFront);
        let lock = RefusalReason::OwnerSignIn.at(RefusalStep::PasswordLocked);
        let locked_before = RefusalReason::OwnerConsole.at(RefusalStep::InputDesktop);
        for (error, says) in [
            (closed.clone(), PASSWORD_CLOSED),
            (late.into_error(), PASSWORD_LATE),
            (front.into_error(), PASSWORD_FRONT),
            (lock.into_error(), PASSWORD_LOCKED),
            (locked_before.into_error(), PASSWORD_LOCKED),
        ] {
            let end = measurement_result::<()>(Err(error), true, true, true);
            assert_eq!(end, Err(says.into()));
            assert_eq!(named(says), Some("password"), "{says}");
        }
        // Without a question nobody has closed a window.
        let silent = measurement_result::<()>(Err(closed), true, true, false);
        assert_ne!(silent, Err(PASSWORD_CLOSED.into()));
    }

    #[test]
    fn only_a_press_for_it_lets_windows_ask_for_the_password() {
        use SetupRepairKind::*;
        assert!(may_ask(Some(AskForPassword), false));
        assert!(!may_ask(Some(AskForPassword), true));
        for other in [None, Some(RevalidatePolicy), Some(EnableChildSessions)] {
            assert!(!may_ask(other, false), "{other:?}");
        }
    }

    #[test]
    fn only_a_pending_question_can_open_and_a_second_press_has_to_wait() {
        let f = crate::state::test_support::Fixture::new();
        let host = &f.host;
        let mut claim = claim_setup(host, None).unwrap();
        report(&host.directory, READY);
        assert!(claim.request_prompt(Instant::now()).is_err());
        report(&host.directory, PASSWORD);
        claim.request_prompt(Instant::now()).unwrap();
        assert!(claim_setup(host, None).is_err());
        report(&host.directory, PASSWORD_CLOSED);
        drop(claim);
        let mut next = claim_setup(host, None).unwrap();
        let now = Instant::now();
        assert!(next.request_prompt(now).is_err());
        next.request_prompt(now + Duration::from_secs(5)).unwrap();
    }

    /// The PC's page gets the button, the device its sentence.
    #[cfg(windows)]
    #[test]
    fn a_device_hears_that_the_password_is_missing_and_the_page_shows_it() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        report(&host.directory, READY);
        let other = RefusalReason::OwnerControl.into_error();
        assert_eq!(password_for_a_device(host, &other), None);
        assert!(!needs_password(host));
        assert_eq!(readiness(&host.directory), READY);
        let refused = sign_in_failure(RefusalStep::Disconnected, 2055);
        let said = password_for_a_device(host, &refused).unwrap();
        assert_eq!(
            rubylight_native_api::workstation_refusals::code_for(said),
            Some("password_needed")
        );
        assert!(needs_password(host));

        // The same while somebody is typing it, but not during any other check.
        report(&host.directory, CHECKING);
        assert!(!needs_password(host));
        let question = host.work_setup.offered.lock().unwrap().newest.clone();
        question.ask(Some(Asking::Windows));
        assert!(needs_password(host));
    }

    #[cfg(windows)]
    #[test]
    fn listener_starting_has_one_deadline_until_a_definite_result() {
        let f = crate::state::test_support::Fixture::new();
        let host = &f.host;
        assert!(listener_starting(host, true));
        *host.work_setup.listener_since.lock().unwrap() = Some(Instant::now() - RDP_PATIENCE);
        assert!(!listener_starting(host, true));
        assert!(!listener_starting(host, true));
        assert!(!listener_starting(host, false));
        assert!(listener_starting(host, true));
    }

    #[test]
    fn a_remote_desktop_service_that_is_still_starting_is_waited_for() {
        let looks = std::cell::Cell::new(0);
        let run = |ready_at: u32, starting: bool, live_until: u32, patience| {
            looks.set(0);
            once_up(
                || {
                    looks.set(looks.get() + 1);
                    if looks.get() >= ready_at {
                        Ok(())
                    } else {
                        Err(anyhow::anyhow!("not up"))
                    }
                },
                |_| starting,
                || looks.get() < live_until,
                patience,
                Duration::ZERO,
            )
            .is_ok()
        };
        let long = Duration::from_secs(60);
        assert_eq!((run(4, true, 99, long), looks.get()), (true, 4));
        // Remote Desktop off or somebody else on its port: no wait changes that.
        assert_eq!((run(4, false, 99, long), looks.get()), (false, 1));
        // The host ends, or the service never comes.
        assert_eq!((run(4, true, 2, long), looks.get()), (false, 2));
        assert_eq!((run(4, true, 99, Duration::ZERO), looks.get()), (false, 1));
    }

    #[test]
    fn credential_guard_is_named_only_when_windows_refused_the_sign_in_and_it_runs() {
        use RefusalStep::*;
        let reason = |error: &ProviderError, guarded: &dyn Fn() -> Option<bool>| {
            sign_in_reason(error, false, guarded)
        };
        let refused = sign_in_failure(Disconnected, 2055);
        assert_eq!(reason(&refused, &|| Some(true)), PASSWORD_EACH_TIME);
        for unsaid in [Some(false), None] {
            assert_eq!(reason(&refused, &|| unsaid), PASSWORD);
        }
        // A disconnect without a Windows logon failure cannot authorize a
        // prompt, even on a PC known to run Credential Guard.
        for step in [Disconnected, ExtendedDisconnect, ConnectTimeout, Connect] {
            let other = RefusalReason::OwnerSignIn.at(step).into_error();
            let asked = || panic!("nothing to ask about {step:?}");
            assert_eq!(reason(&other, &asked), OWNER_SIGN_IN);
        }
    }

    #[test]
    fn a_missing_application_or_taken_port_blames_the_setup() {
        let fixture = crate::state::test_support::Fixture::new();
        let missing = fixture.host.directory.join("moved-away.exe");
        #[cfg(windows)]
        let missing = installed_program(&missing).unwrap();
        let refused = pin_application(&missing, Instant::now());
        assert_eq!(refused.err(), Some(CONFIG));
        let path = Path::new("workstation-setup-blocker-test");
        for message in [CONFIG, PORT_TAKEN, PORT_OVERLAP] {
            report(path, message);
            assert_eq!(blocker(path), Some(StartupBlocker::Setup), "{message}");
        }
        for message in [PARENT, LISTENER] {
            report(path, message);
            assert_eq!(blocker(path), Some(StartupBlocker::Provider), "{message}");
        }
        report(path, DISABLED);
    }

    #[test]
    fn measurement_result_maps_typed_refusal_reasons_to_actionable_messages() {
        assert_eq!(
            measurement_result::<()>(
                Err(RefusalReason::ClipboardHistory.into_error()),
                true,
                true,
                false
            ),
            Err(CLIPBOARD_HISTORY.into())
        );
        assert_eq!(
            measurement_result::<()>(
                Err(RefusalReason::ClipboardRoaming.into_error()),
                true,
                true,
                false
            ),
            Err(CLIPBOARD_ROAMING.into())
        );
        assert_eq!(
            measurement_result::<()>(
                Err(RefusalReason::ClipboardPrivacy.into_error()),
                true,
                true,
                false
            ),
            Err(CLIPBOARD_PRIVACY.into())
        );
        assert_eq!(
            measurement_result::<()>(
                Err(RefusalReason::ChildAudio.into_error()),
                true,
                true,
                false
            ),
            Err(CHILD_AUDIO.into())
        );
        assert_eq!(
            measurement_result::<()>(
                Err(RefusalReason::ChildDesktop.into_error()),
                true,
                true,
                false
            ),
            // Nobody asked, so it is worth another check by itself.
            Err(Stopped {
                signing_in: true,
                ..CHILD_DESKTOP.into()
            })
        );
        let dir = std::path::Path::new("workstation-blocker-test");
        report(dir, DISABLED);
        assert_eq!(blocker(dir), None);
        report(dir, CLIPBOARD_HISTORY);
        assert_eq!(blocker(dir), Some(StartupBlocker::Clipboard));
        report(dir, CHILD_AUDIO);
        assert_eq!(blocker(dir), Some(StartupBlocker::Audio));
        report(dir, CHILD_DESKTOP);
        assert_eq!(blocker(dir), Some(StartupBlocker::Isolation));
        report(dir, PASSWORD);
        assert_eq!(blocker(dir), Some(StartupBlocker::Provider));
        report(dir, DISABLED);
    }

    #[derive(Default)]
    struct Closed(AtomicBool);
    impl BrowserPeers for Closed {
        fn signal(&self, _: u64, _: BrowserSession, _: &Value) -> anyhow::Result<Option<Value>> {
            panic!("unbound browser")
        }
        fn pending(&self, _: &Attachment) -> bool {
            false
        }
        fn video(&self, _: &Attachment, _: &AccessUnit) -> bool {
            panic!("unbound video")
        }
        fn close(&self, _: u64) {}
        fn interrupt(&self) {
            self.0.store(true, Ordering::Release)
        }
    }
    #[test]
    fn windows_services_require_a_live_supervisor_and_keep_unowned_recovery_pending() {
        let peers = Arc::new(Closed::default());
        let provider = provider(Weak::new(), false, false, 1, Approved::new(), peers.clone());
        let session = ProviderSession {
            generation: 1,
            identity: butterpollo_session::workstation::SessionIdentity {
                provider: "native child session".into(),
                session_id: 1,
                account: "unverified".into(),
                logon_id: 1,
                desktop: r"WinSta0\Default".into(),
                worker_pid: std::process::id(),
                worker_created: 1,
            },
        };
        assert!(provider.observe(&session).is_err());
        assert!(provider.inventory(&session).is_err());
        assert!(
            provider
                .first_frame(&session, PresentationId::new())
                .is_err()
        );
        assert!(provider.revision(&session).is_err());
        assert!(provider.approved().is_none());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut reader = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let connection = Arc::new(listener.accept().unwrap().0);
        provider
            .sockets
            .lock()
            .unwrap()
            .push(Arc::downgrade(&connection));
        let guard = provider.observed.lock().unwrap();
        provider.interrupt();
        assert!(peers.0.load(Ordering::Acquire));
        assert_eq!(std::io::Read::read(&mut reader, &mut [0u8; 1]).unwrap(), 0);
        drop(guard);
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let mut j = RecoveryJournalV2::open(&dir).unwrap();
        let mut unowned = desktop(1);
        unowned.owner = "different-owner".into();
        j.prepare(1, vec![unowned]).unwrap();
        assert!(j.unwind(0, &provider).is_err());
        assert_eq!(RecoveryJournalV2::open(&dir).unwrap().checkpoint(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_game_left_by_a_crashed_host_is_named_with_the_way_to_end_it() {
        use crate::workstation::recovery::{Mutation, Outcome, Recovery};
        struct Pc(bool);
        impl Recovery for Pc {
            fn restore_if_owned(&self, m: &Mutation) -> anyhow::Result<Outcome> {
                assert_eq!(*m, desktop(1));
                ensure!(!self.0, "its session is still there");
                Ok(Outcome::AlreadyReleased)
            }
        }
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let games = dir.join("background-game");
        std::fs::create_dir(&dir).unwrap();
        // No game ever ran: nothing is looked at or written, whatever else is open.
        assert_eq!(check_left_game(&dir, &Pc(true)), Ok(()));
        assert!(!games.exists());

        std::fs::create_dir(&games).unwrap();
        let note = || {
            let mut journal = RecoveryJournalV2::open(&games).unwrap();
            journal.prepare(1, vec![desktop(1)]).unwrap();
        };
        note();
        for _ in 0..2 {
            assert_eq!(check_left_game(&dir, &Pc(true)), Err(GAME_LEFT));
        }
        report(&dir, GAME_LEFT);
        assert_eq!(blocker(&dir), Some(StartupBlocker::Provider));
        assert!(GAME_LEFT.contains("background game") && GAME_LEFT.contains("sign out of Windows"));
        // After the sign-out the note goes, so a later session is not blamed on a game.
        assert_eq!(check_left_game(&dir, &Pc(false)), Ok(()));
        assert_eq!(check_left_game(&dir, &Pc(true)), Ok(()));

        std::fs::write(games.join("workstation-recovery-v2.json"), b"{").unwrap();
        assert_eq!(check_left_game(&dir, &Pc(true)), Err(RECOVER));
        // Windows says that no such session is open: a damaged note must not
        // keep Work closed for ever. It stays beside the new one.
        assert_eq!(check_left_game(&dir, &Pc(false)), Ok(()));
        assert!(!games.exists() && dir.join("background-game.damaged").exists());
        std::fs::create_dir(&games).unwrap();
        note();
        assert_eq!(check_left_game(&dir, &Pc(true)), Err(GAME_LEFT));
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn policy_cannot_supply_isolation_credentials_or_duplicate_approvals() {
        let mut p = serde_json::json!({"enabled":true,"port":55421,"applications":[{"id":1,"path":"C:\\Work\\app.exe"}]});
        let parses = |v: &Value| {
            WorkstationProvisioning::parse_json(&serde_json::to_vec(v).unwrap()).is_ok()
        };
        assert!(parses(&p));
        p["evidence"] = true.into();
        assert!(!parses(&p));
        p.as_object_mut().unwrap().remove("evidence");
        let duplicate = p["applications"][0].clone();
        p["applications"].as_array_mut().unwrap().push(duplicate);
        assert!(!parses(&p));
        assert!(WorkstationProvisioning::parse_json(&[0; setup::MAX_POLICY_BYTES + 1]).is_err());
    }

    #[test]
    fn a_sole_refused_store_app_keeps_its_reason_when_apps_mode_cannot_open() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let policy = WorkstationProvisioning {
            presentation_default: setup::PresentationMode::Apps,
            applications: vec![setup::ApprovedAppConfig {
                id: 7,
                name: "Paint".into(),
                path: r"C:\Program Files\WindowsApps\Contoso.Paint_1.0.0.0_x64__8wekyb3d8bbwe\Paint.exe".into(),
            }],
            ..Default::default()
        };
        let refused = [(7, Refusal::NotStarted)].into();
        assert_eq!(
            note_left_out(host, &policy, &refused, |_| false, WorkerLink::default()),
            Err(NOTHING_OPENS)
        );
        assert_eq!(
            left_out(host),
            [LeftOut {
                id: 7,
                name: "Paint".into(),
                reason: Some(Refusal::NotStarted)
            }]
        );
    }

    #[test]
    fn an_app_that_windows_refused_at_the_check_is_named_with_its_reason() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let policy = WorkstationProvisioning {
            applications: [(1, "One"), (2, "Two"), (3, "Three")]
                .map(|(id, name)| setup::ApprovedAppConfig {
                    id,
                    name: name.into(),
                    path: format!(r"C:\Program Files\{name}\{name}.exe").into(),
                })
                .into(),
            ..Default::default()
        };
        let refused = [(2, Refusal::NotStarted)].into();
        note_left_out(host, &policy, &refused, |id| id == 1, WorkerLink::default()).unwrap();
        let named: Vec<_> = left_out(host)
            .into_iter()
            .map(|app| (app.name, app.reason.map(Refusal::code)))
            .collect();
        assert_eq!(
            named,
            [("Two".into(), Some("not_started")), ("Three".into(), None)]
        );
    }

    /// Windows, which confirms the end of the child session only when asked the nth time.
    struct SlowPc {
        asked: std::sync::atomic::AtomicU32,
        gone_at: u32,
    }
    impl Recovery for SlowPc {
        fn restore_if_owned(&self, _: &Mutation) -> anyhow::Result<Outcome> {
            let asked = self.asked.fetch_add(1, Ordering::AcqRel) + 1;
            anyhow::ensure!(asked >= self.gone_at, "a child session is still there");
            Ok(Outcome::AlreadyReleased)
        }
    }
    fn slow_pc(gone_at: u32) -> SlowPc {
        SlowPc {
            asked: Default::default(),
            gone_at,
        }
    }
    fn leave_note(host: &Shared) {
        RecoveryJournalV2::open(&host.directory)
            .unwrap()
            .prepare(1, vec![desktop(1)])
            .unwrap();
    }
    fn begin_check(host: &Shared) -> (Checking, u64) {
        let check = host.work_setup.checks.fetch_add(1, Ordering::AcqRel) + 1;
        (claim_setup(host, None).ok().unwrap(), check)
    }

    #[test]
    fn a_check_whose_child_session_closes_late_leaves_the_host_free() {
        let unclosed = |after| Stopped {
            now: RECOVER,
            signing_in: false,
            after,
        };
        for (note, result, says) in [
            (true, unclosed(Some(OWNER_PLAYBACK)), OWNER_PLAYBACK),
            // Work was turned off with the note of an earlier check still there.
            (true, DISABLED.into(), DISABLED),
            // Only the close was unconfirmed: no note, and still busy.
            (false, unclosed(Some(MEASURE)), MEASURE),
        ] {
            let fixture = crate::state::test_support::Fixture::new();
            let host = &fixture.host;
            if note {
                leave_note(host);
            }
            let pc = slow_pc(4);
            let (guard, check) = begin_check(host);
            end_check(
                host,
                guard,
                check,
                Err(result),
                |_| Duration::ZERO,
                || {
                    assert!(host.workstation_busy(), "busy until Windows confirms");
                    clear_note(&host.directory, &pc).is_ok()
                },
                || panic!("{says}: the check's own finding would not change"),
            );
            assert!(pc.asked.load(Ordering::Acquire) >= 4);
            assert!(!host.workstation_busy(), "{says}");
            assert_eq!(readiness(&host.directory), says);
        }
    }

    #[test]
    fn a_child_session_that_stays_keeps_its_note_until_another_check_or_the_host_ends() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        leave_note(host);
        for end in [0, 1] {
            let pc = slow_pc(u32::MAX);
            let (guard, check) = begin_check(host);
            end_check(
                host,
                guard,
                check,
                Err(RECOVER.into()),
                |_| Duration::ZERO,
                || {
                    let gone = clear_note(&host.directory, &pc).is_ok();
                    assert!(pc.asked.load(Ordering::Acquire) <= 5, "asked for ever");
                    if pc.asked.load(Ordering::Acquire) == 5 {
                        if end == 0 {
                            host.work_setup.checks.fetch_add(1, Ordering::AcqRel);
                        } else {
                            host.stop.store(true, Ordering::Release);
                        }
                    }
                    gone
                },
                || panic!("another check began or the host ends"),
            );
            assert_eq!(pc.asked.load(Ordering::Acquire), 5);
            assert!(host.workstation_busy());
            assert_eq!(readiness(&host.directory), RECOVER);
        }
    }

    #[test]
    fn a_newer_word_of_the_setup_stays() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        leave_note(host);
        let (guard, check) = begin_check(host);
        end_check(
            host,
            guard,
            check,
            Err(RECOVER.into()),
            |_| Duration::ZERO,
            || {
                report(&host.directory, PORT_TAKEN);
                clear_note(&host.directory, &slow_pc(1)).is_ok()
            },
            || panic!("the setup said something newer"),
        );
        assert!(!host.workstation_busy());
        assert_eq!(readiness(&host.directory), PORT_TAKEN);
    }

    #[test]
    fn a_check_stopped_only_by_a_late_close_is_repeated_once() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let repeats = std::cell::Cell::new(0);
        let check = |result| {
            let (guard, check) = begin_check(host);
            end_check(
                host,
                guard,
                check,
                result,
                |_| Duration::ZERO,
                || clear_note(&host.directory, &slow_pc(1)).is_ok(),
                || {
                    assert!(!host.workstation_busy(), "the next check can begin");
                    repeats.set(repeats.get() + 1);
                },
            );
        };
        for _ in 0..3 {
            leave_note(host);
            check(measurement_result(Ok(()), false, false, false));
            assert_eq!(repeats.get(), 1);
            assert_eq!(readiness(&host.directory), MEASURE);
        }
        // A check that succeeded in between gives the next late close its own repeat.
        check(Ok(()));
        check(measurement_result(Ok(()), false, true, false));
        assert_eq!(repeats.get(), 2);
    }

    #[test]
    fn a_check_goes_on_for_the_first_minute_of_waiting_for_its_session() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let checking = || crate::workstation::games::work_facts(host).checking;
        leave_note(host);
        assert!(
            !checking(),
            "the note alone, such as that of an open session"
        );
        for (gone_at, repeats) in [(2, true), (SOON + 3, false)] {
            host.work_setup.repeated.store(false, Ordering::Release);
            leave_note(host);
            let (guard, check) = begin_check(host);
            let pc = slow_pc(gone_at);
            let again = std::cell::Cell::new(None);
            end_check(
                host,
                guard,
                check,
                measurement_result(Ok(()), false, false, false),
                |round| {
                    assert_eq!(checking(), round < SOON, "round {round}");
                    Duration::ZERO
                },
                || clear_note(&host.directory, &pc).is_ok(),
                || again.set(Some(checking())),
            );
            assert_eq!(
                again.get(),
                Some(repeats),
                "without a gap before the next check"
            );
            assert!(!checking());
        }
        host.work_setup.closing.store(1, Ordering::Release);
        assert!(!checking(), "another check began since");
    }

    #[test]
    fn a_late_close_repeats_no_check_beside_a_game_that_starts_or_runs() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let game = host.apps.read().unwrap()[0].clone();
        let repeats = std::cell::Cell::new(0);
        for (now, repeated) in [("starts", 0), ("runs", 0), ("ended", 1)] {
            // A launch holds this while it prepares, before anything counts as running.
            let _launch = (now == "starts").then(|| host.launch_transition.lock().unwrap());
            leave_note(host);
            let (guard, check) = begin_check(host);
            end_check(
                host,
                guard,
                check,
                measurement_result(Ok(()), false, false, false),
                |_| Duration::ZERO,
                || {
                    *host.current_app.lock().unwrap() = (now == "runs").then(|| {
                        crate::process::RunningApp::with_environment(&game, Default::default())
                            .unwrap()
                    });
                    clear_note(&host.directory, &slow_pc(1)).is_ok()
                },
                || repeats.set(repeats.get() + 1),
            );
            assert_eq!(repeats.get(), repeated, "a game {now}");
            assert_eq!(readiness(&host.directory), MEASURE);
            assert!(!host.workstation_busy());
        }
    }

    /// A PC whose screen shows what `script` says, look by look. The last one stays.
    struct Screen<'a> {
        script: Vec<Option<SignedIn>>,
        looks: std::cell::Cell<usize>,
        /// By itself or asked for, check by check.
        checks: std::cell::RefCell<Vec<bool>>,
        /// What happens before a look.
        before: &'a dyn Fn(usize),
        /// What the check says.
        says: &'a dyn Fn(bool) -> std::result::Result<(), Stopped>,
    }
    const SIGN_IN: &str = OWNER_SIGN_IN;
    fn person(since: i64) -> Option<SignedIn> {
        Some(SignedIn {
            since,
            locked: false,
        })
    }
    fn locked(since: i64) -> Option<SignedIn> {
        Some(SignedIn {
            since,
            locked: true,
        })
    }
    fn at_least(rounds: u32, now: Option<SignedIn>) -> Vec<Option<SignedIn>> {
        vec![now; rounds as usize]
    }
    /// Runs one check and all that follow it by themselves. The looks it took.
    fn sit_down<'a>(
        host: &Shared,
        script: impl IntoIterator<Item = Vec<Option<SignedIn>>>,
        says: &'a dyn Fn(bool) -> std::result::Result<(), Stopped>,
        before: &'a dyn Fn(usize),
    ) -> (usize, Vec<bool>) {
        sit_down_as(host, true, &|| false, script, says, before)
    }
    fn sit_down_as<'a>(
        host: &Shared,
        by_hand: bool,
        somebody_else: &dyn Fn() -> bool,
        script: impl IntoIterator<Item = Vec<Option<SignedIn>>>,
        says: &'a dyn Fn(bool) -> std::result::Result<(), Stopped>,
        before: &'a dyn Fn(usize),
    ) -> (usize, Vec<bool>) {
        let screen = Screen {
            script: script.into_iter().flatten().collect(),
            looks: Default::default(),
            checks: Default::default(),
            before,
            says,
        };
        let here = IpAddr::from([127, 0, 0, 1]);
        let _ = (host.work_setup.transport).set((here, Arc::new(NoBrowser)));
        let guard = claim_setup(host, None).ok().unwrap();
        check_for_whoever_signs_in(
            host,
            guard,
            begin(host),
            by_hand,
            &Pc {
                somebody_else,
                signed_in: &|| {
                    let look = screen.looks.get();
                    assert!(look < 300, "waits for ever");
                    screen.looks.set(look + 1);
                    (screen.before)(look);
                    screen.script[look.min(screen.script.len() - 1)]
                },
                look: Duration::ZERO,
                install: &|by_itself| {
                    assert_eq!(readiness(&host.directory), CHECKING);
                    // "Check again" starts no second one beside it.
                    assert_eq!(configure(host, None, None, None), Err(CHECKING));
                    screen.checks.borrow_mut().push(by_itself);
                    (screen.says)(by_itself)
                },
                pause: &|_| Duration::ZERO,
                gone: &|| true,
                again: &|| panic!("nothing closed late"),
            },
        );
        assert!(!host.workstation_busy());
        (screen.looks.get(), screen.checks.into_inner())
    }
    fn needs_a_person(by_itself: bool) -> std::result::Result<(), Stopped> {
        if by_itself {
            Ok(())
        } else {
            Err(PARENT.into())
        }
    }
    const NOBODY: Option<SignedIn> = None;

    /// A PC with two accounts: Anna turned Work on for her devices, and Ben sits down at it.
    #[test]
    fn work_never_begins_by_itself_on_the_desktop_of_somebody_else() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let (anna, ben) = (person(7), person(8));
        for script in [
            vec![at_least(1, ben)],
            vec![at_least(3, NOBODY), at_least(1, ben)],
            vec![at_least(20, locked(8)), at_least(1, ben)],
        ] {
            // Before the sign-in nobody is there, and the check finds that by itself.
            let nobody = std::cell::Cell::new(script[0][0].is_none());
            let else_there = || !nobody.take();
            let (_, checks) =
                sit_down_as(host, false, &else_there, script, &needs_a_person, &|_| ());
            assert!(!checks.contains(&true), "no session opens for Ben");
            assert_eq!(readiness(&host.directory), NOT_THEIRS);
            assert_eq!(setup_state(host).0, "blocked");
        }
        // Anna's own sign-in goes on by itself, as before.
        let script = [at_least(3, NOBODY), at_least(1, anna)];
        let (_, checks) = sit_down_as(host, false, &|| false, script, &needs_a_person, &|_| ());
        assert_eq!(checks, [false, true]);
        // And Ben can press for it himself.
        let script = [at_least(1, ben)];
        let (_, checks) = sit_down_as(host, true, &|| true, script, &|_| Ok(()), &|_| ());
        assert_eq!(checks, [false]);
        // What he pressed for before he signed in is not for whoever comes then.
        let script = [at_least(3, NOBODY), at_least(1, ben)];
        let (_, checks) = sit_down_as(host, true, &|| true, script, &needs_a_person, &|_| ());
        assert_eq!(checks, [false]);
        assert_eq!(readiness(&host.directory), NOT_THEIRS);
    }

    struct Plays;
    impl crate::workstation::games::BackgroundGames for Plays {
        fn check(
            &self,
            _: &butterpollo_session::state::Client,
            _: &butterpollo_session::workstation::game::Game,
        ) -> std::result::Result<(), &'static str> {
            Ok(())
        }
        fn start(
            &self,
            _: &Shared,
            _: crate::state::Launch,
            _: butterpollo_session::workstation::game::Game,
            _: (u32, u32),
            _: &mut dyn FnMut(),
        ) -> anyhow::Result<crate::state::Launch> {
            anyhow::bail!("not in this test")
        }
        fn busy(&self) -> bool {
            true
        }
    }

    /// A repair of the sound changes devices that a stream or game is playing through.
    #[test]
    fn the_sound_is_repaired_only_while_nothing_plays() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let _setup = claim_setup(host, None).ok().unwrap();
        let gate = sound_is_free(host).unwrap();
        assert!(
            host.launch_transition.try_lock().is_err(),
            "no stream starts in the middle of it"
        );
        drop(gate);
        let starts = host.launch_transition.lock().unwrap();
        assert!(sound_is_free(host).is_none());
        drop(starts);
        let game: Arc<dyn crate::workstation::games::BackgroundGames> = Arc::new(Plays);
        assert!(host.background_games.set(game).is_ok());
        assert!(sound_is_free(host).is_none());
    }

    #[test]
    fn whoever_signs_in_after_the_host_started_gets_one_check() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let up = UP as usize + 1;
        // Nobody at the start, nobody for a while, then somebody.
        let script = || [at_least(6, NOBODY), at_least(1, person(7))];
        let (looks, checks) = sit_down(host, script(), &needs_a_person, &|_| ());
        assert_eq!(checks, [false, true]);
        assert_eq!(looks, 6 + up, "a moment after the sign-in, not at it");
        // Whatever that check finds is the last word: a sign-in that Windows refused, child sessions
        // still off, a session nobody can confirm.
        for word in [SIGN_IN, PARENT, MEASURE, OWNER_PLAYBACK] {
            let says = |by_itself| Err(if by_itself { word } else { PARENT }.into());
            let (_, checks) = sit_down(host, script(), &says, &|_| ());
            assert_eq!(checks, [false, true], "{word}");
            assert_eq!(readiness(&host.directory), word);
        }
    }

    #[test]
    fn a_check_with_somebody_there_waits_for_nobody() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        // Locking, unlocking or signing out later changes nothing about it.
        for then in [person(7), locked(7), NOBODY, person(8)] {
            for word in [SIGN_IN, PARENT, MEASURE] {
                let script = [at_least(1, person(7)), at_least(1, then)];
                let (looks, checks) = sit_down(host, script, &|_| Err(word.into()), &|_| ());
                assert_eq!((looks, checks), (1, vec![false]), "{word}");
            }
        }
        // Nor when it passed, or Work is off and nobody is there.
        for (now, says) in [
            (person(7), Ok(())),
            (locked(7), Ok(())),
            (NOBODY, Ok(())),
            (NOBODY, Err(DISABLED)),
        ] {
            let says = |_| says.map_err(Stopped::from);
            let (looks, checks) = sit_down(host, [at_least(1, now)], &says, &|_| ());
            assert_eq!((looks, checks), (1, vec![false]));
        }
    }

    /// Windows names the person before their desktop is up. Work stayed off until somebody pressed
    /// "Check again".
    #[test]
    fn a_host_that_starts_in_the_middle_of_a_sign_in_checks_once_more() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let run = |by_hand, says: &dyn Fn(bool) -> std::result::Result<(), Stopped>| {
            let script = [at_least(1, person(7))];
            sit_down_as(host, by_hand, &|| false, script, says, &|_| ())
        };
        let refused = |step| {
            measurement_result(
                Err(RefusalReason::OwnerConsole.at(step).into_error()),
                true,
                true,
                false,
            )
        };
        for step in [RefusalStep::LimitedUser, RefusalStep::ChildSlot] {
            assert_eq!(run(false, &|_| refused(step)).1, [false]);
        }
        let early = |by_itself| {
            if by_itself {
                Ok(())
            } else {
                refused(RefusalStep::InputDesktop)
            }
        };
        let (looks, checks) = run(false, &early);
        assert_eq!((looks, checks), (1 + UP as usize + 1, vec![false, true]));
        // Bounded retries with growing pauses, and whoever pressed the button has the answer at once.
        let never = |_| refused(RefusalStep::ConsoleSignIn);
        let (never_looks, never_checks) = run(false, &never);
        let mut expected = vec![false];
        expected.extend(std::iter::repeat_n(true, SIGN_IN_WAIT.len()));
        assert_eq!(never_checks, expected);
        let expected_looks: usize = 1 + SIGN_IN_WAIT.iter().map(|&n| n as usize + 1).sum::<usize>();
        assert_eq!(never_looks, expected_looks);
        assert_eq!(run(true, &never).1, [false]);
        // A second desktop that came up too slowly on a PC still busy with its start: again by itself.
        let slow = |asked| {
            measurement_result::<()>(
                Err(RefusalReason::ChildDesktop.into_error()),
                true,
                true,
                asked,
            )
        };
        let (_, slow_checks) = run(false, &|by_itself| {
            if by_itself { Ok(()) } else { slow(false) }
        });
        assert_eq!(slow_checks, [false, true]);
        assert!(!slow(true).unwrap_err().signing_in);
    }

    /// Fault 2 replay: password opened the session, then first-sound virtual
    /// speakers stirred (`owner_playback/playback_setting/1030624854`).
    /// Must report the honest sound-changed message with the password button,
    /// and never blame a right password with `PASSWORD_REFUSED`.
    #[test]
    fn a_prompted_check_stopped_by_stirring_speakers_says_so_honestly_and_never_blames_the_password()
     {
        for step in [RefusalStep::PlaybackSetting, RefusalStep::PlaybackLate] {
            let stirred = butterpollo_session::workstation::supervisor::Refusal {
                status: Some(1_030_624_854),
                ..RefusalReason::OwnerPlayback.at(step)
            }
            .into_error();
            let end = measurement_result::<()>(Err(stirred), true, true, true);
            assert_eq!(end, Err(PASSWORD_SOUND_CHANGED.into()));
            assert_ne!(end, Err(PASSWORD_REFUSED.into()));
            assert!(asks_for_password(PASSWORD_SOUND_CHANGED));
            assert_eq!(named(PASSWORD_SOUND_CHANGED), Some("password"));
        }
        // Without a prompt, PlaybackSetting keeps the ordinary playback refusal.
        let unprompted = measurement_result::<()>(
            Err(RefusalReason::OwnerPlayback
                .at(RefusalStep::PlaybackSetting)
                .into_error()),
            true,
            true,
            false,
        );
        assert_eq!(unprompted, Err(OWNER_PLAYBACK.into()));
    }

    /// Fault 3 replay (`step1-reboot-stuck-log.txt`): host starts before sign-in
    /// (`child_slot` -> `PARENT`), user signs in with PIN, automatic check runs
    /// while Windows is still switching desktops (`owner_console/input_desktop`),
    /// repeats with growing pauses, and succeeds once the desktop is up — or
    /// stops cleanly on a real refusal or after exhausting retries.
    #[test]
    fn after_reboot_and_pin_sign_in_early_input_desktop_retries_with_growing_pauses() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let refused_input_desktop = || {
            measurement_result(
                Err(RefusalReason::OwnerConsole
                    .at(RefusalStep::InputDesktop)
                    .into_error()),
                true,
                true,
                false,
            )
        };
        assert!(SIGN_IN_WAIT.windows(2).all(|w| w[0] < w[1]));

        // 1. Reboot (NOBODY) -> PIN sign-in -> input_desktop twice -> desktop ready on 3rd try.
        let attempts = std::cell::Cell::new(0usize);
        let script = [at_least(3, NOBODY), at_least(1, person(7))];
        let (looks, checks) = sit_down_as(
            host,
            false,
            &|| false,
            script,
            &|by_itself| {
                if !by_itself {
                    return Err(PARENT.into());
                }
                let n = attempts.get() + 1;
                attempts.set(n);
                if n < 3 {
                    refused_input_desktop()
                } else {
                    Ok(())
                }
            },
            &|_| (),
        );
        assert_eq!(checks, [false, true, true, true]);
        assert_eq!(
            looks,
            3 + (UP as usize + 1) + (SIGN_IN_WAIT[0] as usize + 1) + (SIGN_IN_WAIT[1] as usize + 1)
        );
        assert_eq!(setup_state(host).0, "ready");

        // 2. Real refusal after an early input_desktop ends at once without further retries.
        let attempts = std::cell::Cell::new(0usize);
        let script = [at_least(2, NOBODY), at_least(1, person(7))];
        let (_, checks) = sit_down_as(
            host,
            false,
            &|| false,
            script,
            &|by_itself| {
                if !by_itself {
                    return Err(PARENT.into());
                }
                let n = attempts.get() + 1;
                attempts.set(n);
                if n == 1 {
                    refused_input_desktop()
                } else {
                    Err(PASSWORD.into())
                }
            },
            &|_| (),
        );
        assert_eq!(checks, [false, true, true]);
        assert_eq!(readiness(&host.directory), PASSWORD);

        // 3. Persistent input_desktop ends after SIGN_IN_WAIT.len() retries.
        let script = [at_least(2, NOBODY), at_least(1, person(7))];
        let (_, checks) = sit_down_as(
            host,
            false,
            &|| false,
            script,
            &|by_itself| {
                if !by_itself {
                    Err(PARENT.into())
                } else {
                    refused_input_desktop()
                }
            },
            &|_| (),
        );
        let mut expected = vec![false, true];
        expected.extend(std::iter::repeat_n(true, SIGN_IN_WAIT.len()));
        assert_eq!(checks, expected);
        assert_eq!(
            readiness(&host.directory),
            RefusalReason::OwnerConsole.text()
        );
    }

    /// Fault 5 replay (`step1-clipboard-log.txt`): when Windows' clipboard service
    /// could not be asked yet (`settings_query_unavailable` / `runtime`), startup
    /// tells it apart from enabled clipboard settings and does not re-offer
    /// one-press clipboard switches that are already off.
    #[cfg(windows)]
    #[test]
    fn clipboard_query_unavailability_is_told_apart_from_enabled_settings() {
        use butterpollo_session::workstation::supervisor::Refusal as SupervisorRefusal;
        for detail in [
            ClipboardRefusal::SettingsQueryUnavailable,
            ClipboardRefusal::Runtime,
            ClipboardRefusal::HistorySubscription,
            ClipboardRefusal::RoamingSubscription,
        ] {
            let err = SupervisorRefusal {
                reason: RefusalReason::ClipboardPrivacy,
                step: None,
                status: Some(detail.tag()),
            }
            .into_error();
            assert_eq!(
                measurement_result::<()>(Err(err), true, true, false),
                Err(CLIPBOARD_UNAVAILABLE.into()),
                "{detail:?}"
            );
            assert_eq!(named(CLIPBOARD_UNAVAILABLE), Some("check"));
            let dir = Path::new("workstation-clipboard-unavailable-test");
            report(dir, CLIPBOARD_UNAVAILABLE);
            assert_eq!(blocker(dir), Some(StartupBlocker::Clipboard));
            report(dir, DISABLED);
        }

        // Enabled settings still produce their own messages and "clipboard" obstacle.
        for (detail, reason, expected) in [
            (
                ClipboardRefusal::HistoryEnabled,
                RefusalReason::ClipboardHistory,
                CLIPBOARD_HISTORY,
            ),
            (
                ClipboardRefusal::RoamingEnabled,
                RefusalReason::ClipboardRoaming,
                CLIPBOARD_ROAMING,
            ),
        ] {
            let err = SupervisorRefusal {
                reason,
                step: None,
                status: Some(detail.tag()),
            }
            .into_error();
            assert_eq!(
                measurement_result::<()>(Err(err), true, true, false),
                Err(expected.into())
            );
            assert_eq!(named(expected), Some("clipboard"));
        }
    }

    /// After an update Windows signs in by itself and locks. Work stayed off until somebody
    /// pressed "Check again".
    #[test]
    fn a_pc_that_starts_locked_gets_its_check_once_it_is_unlocked() {
        let fixture = crate::state::test_support::Fixture::new();
        let script = [at_least(40, locked(7)), at_least(1, person(7))];
        let (looks, checks) = sit_down(&fixture.host, script, &needs_a_person, &|_| ());
        assert_eq!(checks, [false, true]);
        assert_eq!(looks, 40 + UP as usize + 1);
    }

    /// What stays after a restart: the setup that the person saved with the button,
    /// whatever the check said then. The next host begins with it.
    #[test]
    fn work_that_was_turned_on_is_still_on_for_the_next_host() {
        use crate::state::test_support::Fixture;
        let folder = std::fs::canonicalize(Fixture::profile()).unwrap();
        let on = WorkstationProvisioning {
            enabled: true,
            ..Default::default()
        };
        let asks = |host: &Shared| provisioning(host).is_ok_and(|policy| policy.enabled);
        // Kept until the end, or the folder goes with it.
        let before = Fixture::load(folder.clone());
        setup::save_provisioning(&before.host.directory, &on).unwrap();
        let after = Fixture::load(folder);
        let host = &after.host;
        let says = |by_itself| {
            assert!(asks(host));
            needs_a_person(by_itself)
        };
        let script = [at_least(3, NOBODY), at_least(1, person(7))];
        let (_, checks) = sit_down(host, script, &says, &|_| ());
        assert_eq!(checks, [false, true]);
        assert_ne!(setup_state(host).0, "blocked");
    }

    /// Setup's list of obstacles has a name for every refusal, and none where nothing is wrong.
    #[test]
    fn every_refusal_has_a_name_in_the_list_of_obstacles() {
        for fine in [DISABLED, CHECKING, READY, APPS_READY] {
            assert_eq!(named(fine), None);
        }
        for (reason, name) in [
            (PASSWORD, "password"),
            (PASSWORD_EACH_TIME, "password"),
            (PASSWORD_REFUSED, "password"),
            (LISTENER, "remote_desktop_listener"),
            (RDP_SOCKET, "remote_desktop_listener"),
            (PARENT, "second_session"),
            (CONFIG, "setup"),
            (NOTHING_OPENS, "programs"),
            (PORT_TAKEN, "port"),
            (PORT_OVERLAP, "port"),
            (ACL, "settings_folder"),
            (GAME_LEFT, "game_left"),
            (RECOVER, "cleanup"),
            (CHILD_DESKTOP, "check"),
            (MEASURE, "check"),
        ] {
            assert_eq!(named(reason), Some(name), "{reason}");
        }
    }

    #[test]
    fn a_shared_folder_that_is_gone_is_named_and_one_that_is_there_is_not() {
        let fixture = crate::state::test_support::Fixture::new();
        let folder = |id, name: &str, path| setup::SharedFolderConfig {
            id,
            name: name.into(),
            path,
            read_only: false,
        };
        let here = fixture.host.directory.clone();
        let policy = WorkstationProvisioning {
            shared_folders: vec![
                folder(1, "Plans", here.join("gone")),
                folder(2, "Here", here),
            ],
            ..Default::default()
        };
        assert_eq!(missing_folders(&policy), ["Plans"]);
    }

    #[test]
    fn a_lock_a_sign_out_or_somebody_else_starts_the_wait_anew() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let up = UP as usize + 1;
        for between in [locked(7), NOBODY, person(8)] {
            let script = [
                at_least(2, NOBODY),
                at_least(UP, person(7)),
                at_least(1, between),
                at_least(1, person(9)),
            ];
            let (looks, checks) = sit_down(host, script, &needs_a_person, &|_| ());
            assert_eq!(checks, [false, true]);
            assert_eq!(looks, 2 + UP as usize + 1 + up, "{between:?}");
        }
        // Locked right after the sign-in, and unlocked much later: that sign-in's one check.
        let script = [
            at_least(2, NOBODY),
            at_least(1, person(7)),
            at_least(90, locked(7)),
            at_least(1, person(7)),
        ];
        let (looks, checks) = sit_down(host, script, &needs_a_person, &|_| ());
        assert_eq!((looks, checks), (93 + up, vec![false, true]));
    }

    #[test]
    fn signing_out_during_that_check_leaves_no_wait_behind() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let up = UP as usize + 1;
        for next in [NOBODY, person(8), locked(7)] {
            let script = [
                at_least(1, NOBODY),
                at_least(up as u32, person(7)),
                at_least(1, next),
            ];
            let says = |by_itself| Err(if by_itself { MEASURE } else { PARENT }.into());
            let (looks, checks) = sit_down(host, script, &says, &|_| ());
            assert_eq!((looks, checks), (1 + up, vec![false, true]), "{next:?}");
        }
    }

    #[test]
    fn a_wait_ends_with_another_check_or_the_host() {
        for end in ["check again", "work turned off", "stop", "restart"] {
            let fixture = crate::state::test_support::Fixture::new();
            let host = &fixture.host;
            let script = [at_least(5, NOBODY), at_least(1, person(7))];
            let (_, checks) = sit_down(host, script, &needs_a_person, &|look| {
                if look != 7 {
                    return;
                }
                match end {
                    "stop" => host.stop.store(true, Ordering::Release),
                    "restart" => host.restart.store(true, Ordering::Release),
                    _ => {
                        let guard = claim_setup(host, None).ok().unwrap();
                        let check = begin(host);
                        let says = if end == "work turned off" {
                            DISABLED
                        } else {
                            SIGN_IN
                        };
                        let gone = || true;
                        let pause = |_| Duration::ZERO;
                        end_check(host, guard, check, Err(says.into()), pause, gone, || ());
                    }
                }
            });
            assert_eq!(checks, [false], "{end}");
        }
    }

    #[test]
    fn whatever_runs_or_begins_goes_before_a_check_that_nobody_asked_for() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let game = host.apps.read().unwrap()[0].clone();
        let runs = |on: bool| {
            *host.current_app.lock().unwrap() = on.then(|| {
                crate::process::RunningApp::with_environment(&game, Default::default()).unwrap()
            });
        };
        let script = || [at_least(1, NOBODY), at_least(1, person(7))];
        let up = UP as usize + 1;
        // It runs before anybody signs in, and ends at the 40th look.
        let (looks, checks) = sit_down(host, script(), &needs_a_person, &|look| match look {
            0 => runs(true),
            40 => runs(false),
            _ => (),
        });
        assert_eq!((looks, checks), (41, vec![false, true]));

        // It begins after "nothing runs" and before the check opens its session.
        let late = std::cell::Cell::new(true);
        let says = |by_itself: bool| {
            if !by_itself {
                return Err(PARENT.into());
            }
            if late.take() {
                runs(true);
            }
            nothing_runs(host).map(|_| ()).ok_or(GAVE_WAY)
        };
        let (looks, checks) = sit_down(host, script(), &says, &|look| {
            if look == 60 {
                runs(false);
            }
        });
        assert_eq!((looks, checks), (61, vec![false, true, true]));

        // One that is only being prepared holds the gate, and the check holds back the next.
        let starts = std::cell::RefCell::new(Some(host.launch_transition.lock().unwrap()));
        assert!(nothing_runs(host).is_none());
        let (looks, checks) = sit_down(host, script(), &needs_a_person, &|look| {
            if look == 30 {
                starts.take();
            }
        });
        assert_eq!((looks, checks), (31, vec![false, true]));
        assert!(looks > up);
        let gate = nothing_runs(host).unwrap();
        assert!(host.launch_transition.try_lock().is_err());
        drop(gate);
    }

    #[test]
    fn whatever_begins_during_the_first_session_goes_before_the_second() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let game = host.apps.read().unwrap()[0].clone();
        let _setup = claim_setup(host, None).ok().unwrap();
        for by_itself in [true, false] {
            for (begins, again) in [(false, false), (false, true), (true, false), (true, true)] {
                *host.current_app.lock().unwrap() = None;
                let mut sessions = Vec::new();
                let result = in_turn(host, by_itself, |generation, gate| {
                    // Nothing can start until the check says that it opens this session.
                    assert_eq!(gate.is_some(), by_itself);
                    assert_eq!(host.launch_transition.try_lock().is_err(), by_itself);
                    drop(gate);
                    sessions.push(generation);
                    if begins {
                        *host.current_app.lock().unwrap() = Some(
                            crate::process::RunningApp::with_environment(&game, Default::default())
                                .unwrap(),
                        );
                    }
                    Ok((generation, again && generation == 1))
                });
                let gives_way = by_itself && begins && again;
                let last = if again && !gives_way { 2 } else { 1 };
                assert_eq!(sessions, (1..=last).collect::<Vec<_>>());
                assert_eq!(result, if gives_way { Err(GAVE_WAY) } else { Ok(last) });
                assert!(host.launch_transition.try_lock().is_ok());
            }
        }
    }

    /// The PC's host starts at its sign-in screen. Without Work set up nothing waits there.
    #[test]
    fn without_work_nobody_is_waited_for() {
        use crate::state::test_support::Fixture;
        let fixture = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
        let host = &fixture.host;
        let script = [at_least(1, NOBODY), at_least(1, person(7))];
        let (looks, checks) = sit_down(
            host,
            script,
            &|by_itself| {
                let bind = IpAddr::from([127, 0, 0, 1]);
                install(host, bind, Arc::new(NoBrowser), false, by_itself, false)
            },
            &|_| (),
        );
        assert_eq!((looks, checks), (1, vec![false]));
        assert_eq!(readiness(&host.directory), DISABLED);
    }

    #[test]
    fn a_damaged_or_unknown_note_goes_once_windows_has_no_child_session() {
        let fixture = crate::state::test_support::Fixture::new();
        let dir = &fixture.host.directory;
        let file = dir.join("workstation-recovery-v2.json");
        leave_note(&fixture.host);
        let known = std::fs::read_to_string(&file).unwrap();
        let other_owner = known.replace(&desktop(1).owner, "somebody else");
        let newer = known.replace("\"version\": 2", "\"version\": 3");
        assert!(other_owner != known && newer != known);
        struct Pc(bool);
        impl Recovery for Pc {
            fn restore_if_owned(&self, m: &Mutation) -> anyhow::Result<Outcome> {
                ensure!(*m == desktop(1), "unknown Work ownership");
                ensure!(!self.0, "a child session is still there");
                Ok(Outcome::AlreadyReleased)
            }
        }
        for note in ["{", &other_owner, &newer] {
            std::fs::write(&file, note).unwrap();
            assert!(clear_note(dir, &Pc(true)).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), note);
            assert!(fixture.host.workstation_busy());
            clear_note(dir, &Pc(false)).unwrap();
            assert!(!fixture.host.workstation_busy());
            let aside = std::fs::read_to_string(file.with_extension("damaged")).unwrap();
            assert_eq!(aside, note);
        }
    }

    #[test]
    fn the_host_asks_after_an_old_note_as_soon_as_it_starts() {
        use crate::state::test_support::Fixture;
        // Work's setup is read only from a folder without short names such as RUNNER~1 in its path.
        let fixture = Fixture::load(std::fs::canonicalize(Fixture::profile()).unwrap());
        let host = &fixture.host;
        leave_note(host);
        let answer: fn(&Shared) -> bool = |host| clear_note(&host.directory, &slow_pc(1)).is_ok();
        assert!(host.work_setup.gone.set(answer).is_ok());
        start(host, IpAddr::from([127, 0, 0, 1]), Arc::new(NoBrowser));
        assert!(host.workstation_busy());
        let deadline = Instant::now() + Duration::from_secs(20);
        while host.workstation_busy() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            !host.workstation_busy(),
            "Work is off, and the note is gone"
        );
        assert_eq!(readiness(&host.directory), DISABLED);
    }

    #[test]
    fn a_note_without_entries_does_not_replace_asking_windows() {
        let fixture = crate::state::test_support::Fixture::new();
        let dir = &fixture.host.directory;
        assert!(clear_note(dir, &slow_pc(2)).is_err());
        assert!(clear_note(dir, &slow_pc(1)).is_ok());
    }

    #[test]
    fn a_check_under_way_has_nothing_to_clean_up_yet() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        report(&host.directory, CHECKING);
        leave_note(host);
        assert!(!cleanup_pending(host, false));
        assert_eq!(setup_state(host).0, "checking");
        assert!(host.workstation_busy(), "updates still wait for it");
        for over in [RECOVER, DISABLED] {
            report(&host.directory, over);
            assert!(cleanup_pending(host, false));
        }

        let (guard, _) = begin_check(host);
        report(&host.directory, CHECKING);
        assert!(!cleanup_pending(host, false));
        drop(guard);
        assert_eq!(setup_state(host).0, "blocked", "it broke off");
        assert!(cleanup_pending(host, false));
    }

    #[test]
    fn an_open_session_has_nothing_to_clean_up_yet() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        report(&host.directory, READY);
        leave_note(host);
        assert!(!cleanup_pending(host, true));
        assert!(cleanup_pending(host, false), "its session is gone");
        assert!(host.workstation_busy(), "updates still wait for it");
        report(&host.directory, RECOVER);
        assert!(cleanup_pending(host, true), "a proven leftover stays one");
    }

    #[test]
    fn cleanup_pending_detects_persisted_recovery_journal_even_when_disabled_and_unregistered() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        assert_eq!(readiness(&host.directory), DISABLED);
        assert!(host.work_runtime.get().is_none());

        // Absent journal: returns false and must NOT create a journal file on disk.
        let journal_path = host.directory.join("workstation-recovery-v2.json");
        assert!(!journal_path.exists());
        assert!(!cleanup_pending_at(&host.directory));
        assert!(!host.workstation_busy());
        assert!(!journal_path.exists());

        // Persisted non-empty journal: both cleanup_pending_at and Host::workstation_busy()
        // return true even when readiness == DISABLED and no WorkstationRuntime is registered.
        let mut journal = RecoveryJournalV2::open(&host.directory).unwrap();
        journal.prepare(1, vec![desktop(1)]).unwrap();
        assert!(journal_path.exists());
        assert_eq!(readiness(&host.directory), DISABLED);
        assert!(cleanup_pending_at(&host.directory));
        assert!(host.workstation_busy());

        // Once unwound/empty, both return false again.
        struct NoopRecovery;
        impl crate::workstation::recovery::Recovery for NoopRecovery {
            fn restore_if_owned(
                &self,
                _: &crate::workstation::recovery::Mutation,
            ) -> anyhow::Result<crate::workstation::recovery::Outcome> {
                Ok(crate::workstation::recovery::Outcome::Restored)
            }
        }
        journal.unwind(0, &NoopRecovery).unwrap();
        assert_eq!(journal.checkpoint(), 0);
        assert!(!cleanup_pending_at(&host.directory));
        assert!(!host.workstation_busy());

        // Unparseable/corrupt journal on disk: fail closed (true).
        std::fs::write(&journal_path, b"{not-valid-json").unwrap();
        assert!(cleanup_pending_at(&host.directory));
        assert!(host.workstation_busy());
    }

    #[test]
    fn only_a_check_that_found_no_child_session_calls_an_open_one_its_own() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        report(&host.directory, CHECKING);
        assert!(!check_opens_child(host), "it has not looked yet");
        host.work_setup.asked.store(true, Ordering::Release);
        assert!(check_opens_child(host));
        for over in [READY, PARENT, RECOVER] {
            report(&host.directory, over);
            assert!(!check_opens_child(host), "{over}");
        }
    }

    /// Rubylight#341: one application Windows does not let Work open stopped all of Work,
    /// and nothing said which.
    #[test]
    fn a_ready_work_names_the_applications_it_goes_on_without() {
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        report(&host.directory, READY);
        assert_eq!(setup_state(host), ("ready", READY.to_owned()));
        let app = |id, name: &str, path: &str| setup::ApprovedAppConfig {
            id,
            name: name.into(),
            path: path.into(),
        };
        let policy = WorkstationProvisioning {
            applications: vec![
                app(1, "Mail", r"C:\Mail\mail.exe"),
                app(2, "Editor", r"C:\Editor\editor.exe"),
                app(3, "", r"C:\Notes\Notes.exe"),
            ],
            ..Default::default()
        };
        let refused = BTreeMap::from([(1, Refusal::Unsupported(Unsupported::SharedWindow))]);
        let newest = WorkerLink::default();
        note_left_out(host, &policy, &refused, |id| id != 1, newest.clone()).unwrap();
        let expect = |names: &str, reasons: &[(u64, Option<Refusal>)]| {
            let (state, message) = setup_state(host);
            assert!(state == "ready" && message.contains(&format!("can't open {names}. ")));
            let found: Vec<_> = left_out(host)
                .iter()
                .map(|app| (app.id, app.reason))
                .collect();
            assert_eq!(found, reasons);
        };
        let mail = (1, Some(Refusal::Unsupported(Unsupported::SharedWindow)));
        expect("Mail", &[mail]);
        // A session after the check found another one gone, the one after that has it back.
        newest.leave_out([(2, Some(Refusal::Missing)), (3, None)].into());
        expect(
            "Mail, Editor, Notes.exe",
            &[mail, (2, Some(Refusal::Missing)), (3, None)],
        );
        newest.leave_out(Default::default());
        expect("Mail", &[mail]);
        report(&host.directory, MEASURE);
        assert_eq!(setup_state(host), ("blocked", MEASURE.to_owned()));
    }

    #[test]
    fn sound_settles_while_checking_before_password_prompt_and_never_blocks_noisy_pc() {
        use butterpollo_session::workstation::supervisor::SoundSettle;
        let fixture = crate::state::test_support::Fixture::new();
        let host = &fixture.host;
        let _check = begin(host);
        // During the wait, the user sees the existing checking status with no password prompt yet.
        assert_eq!(setup_state(host), ("checking", CHECKING.to_owned()));
        assert!(asking(host).is_none());

        // Playback enabled: both Still and TimedOut proceed to the check.
        for outcome in [SoundSettle::Still, SoundSettle::TimedOut] {
            let mut waited = false;
            prepare_sound_with(true, || {
                waited = true;
                assert_eq!(setup_state(host).0, "checking");
                assert!(asking(host).is_none());
                outcome
            })
            .unwrap();
            assert!(waited);
        }
        // Host stop/cancel aborts cleanly without opening a password prompt.
        assert_eq!(
            prepare_sound_with(true, || SoundSettle::Stopped),
            Err(DISABLED.into())
        );
        // Playback disabled: never waits for virtual speakers.
        prepare_sound_with(false, || panic!("playback is off")).unwrap();

        // Wiring pin: install() prepares and settles speakers strictly before
        // provisioned_desktop() can open a password prompt.
        let src = include_str!("startup.rs");
        let install_fn = src.split("\nfn install(").nth(1).unwrap();
        let prepare_pos = install_fn
            .find("prepare_sound_with(policy.playback,")
            .expect("install() must prepare and settle speakers before opening check");
        let prompt_pos = install_fn
            .find("let mut check = provisioned_desktop(")
            .unwrap();
        assert!(
            prepare_pos < prompt_pos,
            "speakers must install and settle before the password prompt opens"
        );
    }
}
