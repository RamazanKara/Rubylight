//! Everything that keeps Work from opening, or costs it an extra, in one list: what a look at the
//! PC finds and what the last check said, each thing once. The order is the order to do them in:
//! what blocks comes first, what a press here settles before what the person does, and signing out
//! of Windows last, so that one sign-out is enough for all of it.

use super::repair;
#[cfg(any(windows, test))]
use super::{Discovery, Exposure};
#[cfg(any(windows, test))]
use butterpollo_session::workstation::supervisor::RefusalStep;
use butterpollo_session::workstation::{
    setup::{SetupRepairKind, WorkstationProvisioning},
    supervisor::extras::Missing,
};
#[cfg(any(windows, test))]
use butterpollo_win_io::{
    audio_route::{
        work::{PcSound, VirtualSpeakers},
        workstation::PinRefusal,
    },
    workstation::{Edition, supervisor::setup::ClipboardPreflight},
};
use serde::Serialize;
use serde_json::{Value, json};

/// Who can settle it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Solver {
    /// Rubylight, as part of turning Work on.
    #[cfg_attr(
        not(windows),
        allow(dead_code, reason = "only Windows has such a switch")
    )]
    Rubylight,
    /// Rubylight, but only after a press for this one thing: it changes what the person sees or
    /// hears outside of Work.
    Button,
    Person,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Action {
    /// The button, or what the person has to do.
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair: Option<Value>,
    /// The part of the console that has the answer: `setup` or `encoder`.
    #[serde(skip_serializing_if = "Option::is_none")]
    open: Option<&'static str>,
}

/// The `id` never changes: other pages and Nightjar tell the obstacles apart by it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Obstacle {
    pub id: &'static str,
    /// Else Work opens and goes without this one thing.
    pub blocks: bool,
    solver: Solver,
    detail: String,
    action: Action,
}

impl Obstacle {
    fn new(
        id: &'static str,
        blocks: bool,
        solver: Solver,
        detail: impl Into<String>,
        action: Action,
    ) -> Self {
        Self {
            id,
            blocks,
            solver,
            detail: detail.into(),
            action,
        }
    }

    /// Something in the way that the person has to settle outside of Rubylight.
    fn person(id: &'static str, detail: impl Into<String>, label: &str) -> Self {
        Self::new(id, true, Solver::Person, detail, tell(label))
    }

    /// Something the person settles on a page of this console.
    fn page(id: &'static str, detail: impl Into<String>, label: &str, open: &'static str) -> Self {
        let action = Action {
            open: Some(open),
            ..tell(label)
        };
        Self::new(id, true, Solver::Person, detail, action)
    }

    fn button(
        id: &'static str,
        detail: impl Into<String>,
        label: impl Into<String>,
        kind: SetupRepairKind,
    ) -> Self {
        Self::new(id, true, Solver::Button, detail, press(label, kind))
    }

    /// Work opens all the same.
    fn extra(self) -> Self {
        Self {
            blocks: false,
            ..self
        }
    }

    fn place(&self) -> (bool, u8) {
        let by = match self.solver {
            _ if SIGN_OUT.contains(&self.id) => 3,
            Solver::Rubylight => 0,
            Solver::Button => 1,
            Solver::Person => 2,
        };
        (!self.blocks, by)
    }
}

/// What a new sign-in settles.
const SIGN_OUT: [&str; 2] = [SIGN_IN_AGAIN, "game_left"];
const SIGN_IN_AGAIN: &str = "sign_in_again";
const NEW_SIGN_IN: &str =
    "Save your work, sign out of Windows and sign in again with your password.";

fn tell(label: &str) -> Action {
    Action {
        label: label.to_owned(),
        repair: None,
        open: None,
    }
}

fn press(label: impl Into<String>, kind: SetupRepairKind) -> Action {
    let label = label.into();
    let mut repair = repair(kind, None);
    repair["label"] = json!(label);
    Action {
        label,
        repair: Some(repair),
        open: None,
    }
}

/// What Work itself knows, next to the look at the PC.
pub(super) struct Work<'a> {
    pub policy: &'a WorkstationProvisioning,
    /// The setup could not be read, so nobody knows what it asks for.
    pub unreadable: bool,
    /// The check passed, so that devices can start it.
    pub ready: bool,
    /// Its desktop is open now.
    pub open: bool,
    /// Another session beside the person's own belongs to a background game.
    pub game: bool,
    /// The last check got past the sign-in, so how the person signed in was good enough.
    pub signed_in: bool,
    /// What the last check, or the host since, says is in the way.
    pub refusal: Option<(&'static str, String)>,
    pub without: Missing,
    /// Approved programs that could not be opened.
    pub programs: Vec<String>,
    /// Shared folders that are not there.
    pub folders: Vec<String>,
}

/// One list of `found`, which is what the PC itself shows, and what Work says.
pub(super) fn list(found: Vec<Obstacle>, work: &Work) -> Vec<Obstacle> {
    // Before Work is on, nobody has said yet what it should have.
    let wants = |asked: bool| asked || !work.policy.enabled || work.unreadable;
    let (sound, microphone) = (wants(work.policy.playback), work.policy.microphone);
    let left_open = matches!(work.refusal, Some(("game_left" | "cleanup", _)));
    let mut list: Vec<_> = found
        .into_iter()
        .filter(|one| match one.id {
            SOUND => sound && (!work.open || work.without.playback.is_some()),
            "controllers" => work.policy.background_games,
            _ if work.open => false,
            "second_session" if work.game || left_open => false,
            SIGN_IN_AGAIN => !work.signed_in && !work.ready,
            // A check that passed knows better than the last look at the encoder. Everything else
            // can have changed since then, and then the next start fails.
            "encoder" => !work.ready,
            _ => true,
        })
        .collect();
    if let Some((id, message)) = &work.refusal {
        add_refusal(&mut list, id, message);
    }
    let has = |list: &[Obstacle], id| list.iter().any(|one| one.id == id);
    if sound && work.without.playback.is_some() && !has(&list, SOUND) {
        list.push(
            Obstacle::button(
                SOUND,
                NO_SOUND,
                CHECK_AGAIN,
                SetupRepairKind::RevalidatePolicy,
            )
            .extra(),
        );
    }
    if microphone && work.without.microphone.is_some() {
        list.push(
            Obstacle::button(
                "microphone",
                NO_MICROPHONE,
                CHECK_AGAIN,
                SetupRepairKind::RevalidatePolicy,
            )
            .extra(),
        );
    }
    if work.policy.background_games && has(&list, SOUND) {
        list.push(Obstacle::new(
            "background_games",
            false,
            Solver::Person,
            "Games in the background stay off for as long as Work has no sound.",
            tell("Settle the sound first."),
        ));
    }
    // With nothing left to open, the refusal says so already.
    if !work.programs.is_empty() && !has(&list, "programs") {
        let names = work.programs.join(", ");
        list.push(
            Obstacle::page(
                "programs",
                format!("Work can’t open {names}."),
                "Review the setup",
                "setup",
            )
            .extra(),
        );
    }
    if !work.folders.is_empty() {
        let names = work.folders.join(", ");
        list.push(
            Obstacle::page(
                "folders",
                format!("These shared folders are not on this PC: {names}."),
                "Review the setup",
                "setup",
            )
            .extra(),
        );
    }
    list.sort_by_key(Obstacle::place);
    list
}

const SOUND: &str = "sound";
pub(super) const NO_SOUND: &str =
    "Work opens without sound, because this PC could not keep it apart from its own.";
pub(super) const NO_MICROPHONE: &str =
    "Work opens without the microphone, because this PC could not give it one of its own.";
const CHECK_AGAIN: &str = "Check again";

fn add_refusal(list: &mut Vec<Obstacle>, id: &'static str, message: &str) {
    // The look at the PC has the same thing, in better words or already settled.
    let same = |one: &Obstacle| match id {
        "second_session" => {
            ["second_session", "child_sessions_off", "console_sign_in"].contains(&one.id)
        }
        _ if id.starts_with("remote_desktop") => one.id.starts_with("remote_desktop"),
        _ => one.id == id,
    };
    if list.iter().any(|one| same(one) || one.detail == message) {
        return;
    }
    let again = |id| Obstacle::button(id, message, CHECK_AGAIN, SetupRepairKind::RevalidatePolicy);
    list.push(match id {
        SIGN_IN_AGAIN => Obstacle::person(
            id,
            "Windows needs a new sign-in with your password before Work can open.",
            NEW_SIGN_IN,
        ),
        "credential_guard" => Obstacle::person(
            id,
            "Credential Guard runs on this PC and does not let Windows pass your sign-in on to Work.",
            "Work can’t start while it is on. If someone else manages this PC, ask them.",
        ),
        "windows_edition" => edition(),
        "remote_desktop_replaced" => replaced(),
        "host_service" => service(Service::Missing),
        "game_left" => Obstacle::person(
            id,
            "A background game from before Rubylight restarted is still open in a Windows session of its own.",
            "Save your work, sign out of Windows and sign in again. What the game has not saved is lost.",
        ),
        "cleanup" => Obstacle::button(
            id,
            "Work could not confirm that its last desktop is closed.",
            "Clean up the last desktop",
            SetupRepairKind::RetryCleanup,
        ),
        "port" => Obstacle::page(id, "Another program or setting uses the port of Work.", "Choose another port", "setup"),
        "programs" => Obstacle::page(id, "Work can’t open any of its programs.", "Review the setup", "setup"),
        "setup" => Obstacle::page(id, "Work can’t start with the saved setup.", "Review the setup", "setup"),
        "settings_folder" => Obstacle::button(
            id,
            "There is a link on the way to Rubylight’s settings folder, and Work needs a normal folder there.",
            CHECK_AGAIN,
            SetupRepairKind::RevalidatePolicy,
        ),
        "clipboard" => clipboard(message),
        _ => again(id),
    });
}

fn edition() -> Obstacle {
    Obstacle::person(
        "windows_edition",
        "Work needs Windows Pro, Education or Enterprise, and this PC has another edition.",
        "Use Games on this PC.",
    )
}

fn replaced() -> Obstacle {
    Obstacle::person(
        "remote_desktop_replaced",
        "Another program has taken over Remote Desktop on this PC, and Work needs the one from Windows.",
        "Uninstall that program, then restart the PC.",
    )
}

/// How this Rubylight was started. Only its Windows service can open a second session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Service {
    #[cfg(any(windows, test))]
    Runs,
    Missing,
    /// A copy that was never installed.
    #[cfg(any(windows, test))]
    Portable,
}

fn service(how: Service) -> Obstacle {
    let (detail, label) = match how {
        #[cfg(any(windows, test))]
        Service::Portable => (
            "This Rubylight runs without being installed, and Work needs the installed one.",
            "Install Rubylight with its setup program.",
        ),
        _ => (
            "Rubylight was not started by its installed service.",
            "Restart the PC.",
        ),
    };
    Obstacle::person("host_service", detail, label)
}

/// Not an extra yet: nobody has shown that what is copied in Work stays out of the history of the
/// person at the PC.
fn clipboard(detail: &str) -> Obstacle {
    Obstacle::button(
        "clipboard",
        detail,
        "Switch off clipboard history and sync",
        SetupRepairKind::DisableClipboardSync,
    )
}

/// What a look at this Windows PC finds. Every look counts, also the ones behind another obstacle,
/// but for the three that no button and no setting on this page gets past.
#[cfg(any(windows, test))]
pub(super) fn on_windows(d: &Discovery) -> Vec<Obstacle> {
    if d.build.is_some_and(|build| build < 10240) {
        return vec![Obstacle::person(
            "windows_version",
            "Work needs Windows 10 or 11.",
            "Use Games on this PC.",
        )];
    }
    if d.edition == Some(Edition::Home) {
        return vec![edition()];
    }
    if d.service != Service::Runs {
        return vec![service(d.service)];
    }
    let mut found = Vec::new();
    if d.console == Some(false) {
        found.push(Obstacle::person(
            "console_sign_in",
            "Nobody is signed in at the PC itself.",
            "Sign in at the PC.",
        ));
    }
    if d.children == Some(false) {
        found.push(Obstacle::new(
            "child_sessions_off",
            true,
            Solver::Rubylight,
            "Windows doesn’t allow a second session beside yours yet.",
            press(
                "Allow a second session",
                SetupRepairKind::EnableChildSessions,
            ),
        ));
    }
    if d.child_busy == Some(true) && !d.own_child {
        found.push(Obstacle::person(
            "second_session",
            "Another program already has a second session open on this PC.",
            "Close that session, or sign out of Windows and sign in again.",
        ));
    }
    if d.replaced {
        found.push(replaced());
    } else if d.listener == Some(false) {
        found.push(remote_desktop(d.listener_step));
    }
    if matches!(d.sign_in, "pin" | "face" | "fingerprint") {
        found.push(Obstacle::person(
            SIGN_IN_AGAIN,
            "You last used a PIN, your face or a fingerprint at this PC, and Windows can pass only a password on to Work.",
            NEW_SIGN_IN,
        ));
    }
    if d.encoder
        .is_some_and(|name| !matches!(name, "qsv" | "amf" | "nvenc"))
    {
        found.push(Obstacle::page(
            "encoder",
            "No graphics card on this PC can encode the picture of Work.",
            "Open the encoder settings",
            "encoder",
        ));
    }
    if matches!(
        d.clipboard,
        ClipboardPreflight::HistoryEnabled
            | ClipboardPreflight::RoamingEnabled
            | ClipboardPreflight::BothEnabled
    ) {
        found.push(clipboard(
            "Windows keeps a history of what you copy or sends it to your other devices, and what is copied in Work could go along.",
        ));
    }
    found.extend(d.routes.playback.err().and_then(|why| sound(why, &d.sound)));
    found.extend(controllers(d.controllers));
    found
}

#[cfg(any(windows, test))]
fn remote_desktop(step: Option<RefusalStep>) -> Obstacle {
    match step {
        Some(RefusalStep::RemoteDesktopOff) => Obstacle::person(
            "remote_desktop_off",
            "Remote Desktop is switched off in Windows, and Work runs on it.",
            "Switch it on in the Windows settings under System, Remote Desktop.",
        ),
        Some(RefusalStep::RemoteDesktopPort) => Obstacle::person(
            "remote_desktop_port",
            "Remote Desktop uses another port than 3389 on this PC.",
            "Set its port back to 3389, then restart the PC.",
        ),
        Some(RefusalStep::RemoteDesktopNla) => Obstacle::person(
            "remote_desktop_nla",
            "Remote Desktop doesn’t ask for a sign-in before it connects.",
            "Turn on Network Level Authentication in the Windows settings under System, Remote Desktop.",
        ),
        Some(RefusalStep::RemoteDesktopService) => Obstacle::person(
            "remote_desktop_service",
            "The Remote Desktop service of Windows is not running.",
            "Restart the PC.",
        ),
        _ => Obstacle::person(
            "remote_desktop_listener",
            "Remote Desktop does not answer on this PC.",
            "Restart the PC. If it stays like this, another program uses port 3389.",
        ),
    }
}

/// Nothing here keeps Work closed: it has no sound then.
#[cfg(any(windows, test))]
fn sound(why: PinRefusal, pc: &PcSound) -> Option<Obstacle> {
    let person = |detail, label| Obstacle::person(SOUND, detail, label).extra();
    Some(match why {
        // Between two looks, or Windows did not answer. The check itself has the last word.
        PinRefusal::Notification | PinRefusal::UnstableInventory => return None,
        PinRefusal::Com | PinRefusal::Watch | PinRefusal::Inventory | PinRefusal::Unknown => {
            return None;
        }
        _ if pc.streaming => person(
            "A game stream has the sound of this PC now, so Work has none.",
            "Work has its sound again once the stream ends.",
        ),
        PinRefusal::DefaultOutput | PinRefusal::DefaultMicrophone => match &pc.speakers {
            Some(speakers) => restore(speakers),
            None => person(
                "Windows plays through the virtual speakers that Work needs, so Work has no sound.",
                "Connect speakers or headphones to this PC and choose them in the Windows sound settings.",
            ),
        },
        PinRefusal::RenderCandidate | PinRefusal::CaptureCandidate => match pc.virtual_speakers {
            VirtualSpeakers::Off | VirtualSpeakers::Installable => Obstacle::button(
                SOUND,
                "The virtual speakers that Work needs are missing or switched off in Windows, so Work has no sound.",
                "Add the virtual speakers",
                SetupRepairKind::AddVirtualSpeakers,
            )
            .extra(),
            VirtualSpeakers::NoSteam => person(
                "Work has no sound on this PC, because its virtual speakers come with Steam.",
                "Install Steam, then check again.",
            ),
            VirtualSpeakers::Ready => shared(),
        },
        PinRefusal::SharedContainer | PinRefusal::SharedEndpoint | PinRefusal::DefaultContainer => {
            shared()
        }
    })
}

#[cfg(any(windows, test))]
fn shared() -> Obstacle {
    Obstacle::person(
        SOUND,
        "Windows can’t keep the virtual speakers apart from another sound device, so Work has no sound.",
        "Choose other speakers in the Windows sound settings, then check again.",
    )
    .extra()
}

/// A yes to this names the speakers, and the press sends the same name back.
#[cfg(any(windows, test))]
fn restore(speakers: &str) -> Obstacle {
    let mut action = press(
        "Use the PC’s speakers again",
        SetupRepairKind::RestorePcSpeakers,
    );
    if let Some(repair) = &mut action.repair {
        repair["summary"] = json!(format!(
            "Windows plays through {speakers} again, and Work has the virtual speakers to itself."
        ));
        repair["speakers"] = json!(speakers);
    }
    Obstacle::new(
        SOUND,
        false,
        Solver::Button,
        "Windows plays through the virtual speakers that Work needs, so Work has no sound.",
        action,
    )
}

#[cfg(any(windows, test))]
fn controllers(seen: Exposure) -> Option<Obstacle> {
    if !matches!(
        seen,
        Exposure::Unrestricted | Exposure::UnmappedXinput | Exposure::OtherSession
    ) {
        return None;
    }
    let detail =
        "A controller at this PC could also play the games in the background, so they stay off.";
    let label = "Unplug the controller while a game runs in the background.";
    Some(Obstacle::person("controllers", detail, label).extra())
}

/// The same list for a private Linux desktop, which has no Windows to change.
#[cfg(target_os = "linux")]
pub(super) fn on_linux(
    desktop: Result<(), &'static str>,
    sign_in: Result<(), &'static str>,
    sound: Result<(), &'static str>,
) -> Vec<Obstacle> {
    let mut found = Vec::new();
    if let Err(missing) = desktop {
        found.push(Obstacle::person(
            "desktop_programs",
            missing,
            "Install the missing programs, then check again.",
        ));
    }
    if let Err(nobody) = sign_in {
        found.push(Obstacle::person(
            "console_sign_in",
            nobody,
            "Sign in at the PC.",
        ));
    }
    if sound.is_err() {
        found.push(
            Obstacle::person(
                SOUND,
                "Work has no sound, because PipeWire, pipewire-pulse or WirePlumber is missing.",
                "Install the missing programs, then check again.",
            )
            .extra(),
        );
    }
    found
}

#[cfg(test)]
mod tests;
