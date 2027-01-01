//! The Steam account a device plays with (`steam_account`): changed before its Steam game starts
//! and, when the owner wants it, changed back once nobody has played for a while. The rules are in
//! `butterpollo_session::steam::accounts::switch`; this is the PC they run on.
//!
//! No name, login or id of an account is logged or sent to a device. Names go to the console only
//! ([`list`]).
use crate::state::Shared;
use anyhow::{Result, bail};
use butterpollo_config::config::Config;
use butterpollo_session::{
    launcher_prompt::launcher_of,
    state::App,
    steam::{
        self,
        accounts::{
            self, number,
            switch::{
                self, Choice, Client, Launch, Look, NOTE_FILE, Note, Pc, RETURN_AFTER, Ready,
                Refusal, STEP,
            },
        },
    },
};
#[cfg(windows)]
use butterpollo_win_io::process::{Process, Target};
use butterpollo_win_io::{process::CommandCancellation, steam::account};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// The launch argument the host sets to the account of this launch's effective settings, empty for
/// none. Never taken from a client.
pub const ARG: &str = "rubylightSteamAccount";
/// How long after a failed change the account goes back, and how long after a refused try the next.
const RETRY: Duration = Duration::from_secs(60);
const AFTER_FAILURE: Duration = Duration::from_secs(5);
/// A stream lets go of its keys and buttons as it ends, which Windows counts as input.
const STREAM_ENDS: Duration = Duration::from_secs(5);
/// How long an answer about downloads holds: it reads every manifest.
const DOWNLOADS: Duration = Duration::from_secs(5);
/// How long a launch may take to come to Steam. Later, who is at the PC is asked anew: a game that
/// waited for someone to sign in to Windows starts long after its launch.
const LAUNCHING: Duration = Duration::from_secs(120);
/// How long an account that Steam wanted signed in anew is not tried again, at most: an outage that
/// ended between the two sign-ins looks the same.
const EXPIRED: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
struct Inner {
    /// The changes to put back, one for each Windows user: every one has a Steam sign-in of their
    /// own.
    notes: Vec<Note>,
    /// When a client last streamed or was about to.
    streamed: Option<Instant>,
    /// The PC as the latest launch found it, and when.
    launch: Option<(Instant, Quiet)>,
    /// Why the latest launch's game starts without its account, for its device.
    kept: Option<String>,
    tried: Option<Instant>,
    /// The accounts whose sign-in has expired. Trying one closes Steam twice and takes a minute.
    expired: Vec<Expired>,
}

/// An account Steam showed its sign-in window for, though it signed in to the PC's own right after.
struct Expired {
    /// The Windows user whose Steam it is.
    user: String,
    account: u64,
    /// [`accounts::Account::last`] after that. Signing in to it anew changes it.
    last: String,
    at: Instant,
}

/// How long the PC had not been touched and nobody had streamed, at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Quiet {
    input: Option<Duration>,
    stream: Option<Duration>,
}

impl Inner {
    /// When `note` is due to be put back.
    fn at(&self, note: &Note) -> Instant {
        let wait = if note.failed {
            AFTER_FAILURE
        } else {
            RETURN_AFTER
        };
        let quiet = self.streamed.map(|at| at + wait);
        let retry = self.tried.map(|at| at + RETRY);
        [quiet, retry]
            .into_iter()
            .flatten()
            .max()
            .unwrap_or_else(Instant::now)
    }
}

/// What the host remembers about its changes, with the notes as they are on disk.
#[derive(Default)]
pub struct Keeper {
    inner: Mutex<Inner>,
}

fn untouched_for() -> Option<Duration> {
    butterpollo_win_io::wake::idle_seconds()
        .ok()
        .map(|seconds| Duration::from_secs(seconds.into()))
}

impl Keeper {
    pub fn load(directory: &Path) -> Self {
        let notes: Vec<Note> = std::fs::read(directory.join(NOTE_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            inner: Mutex::new(Inner {
                // Somebody may have played until this moment, as before an update of the host.
                streamed: (!notes.is_empty()).then(Instant::now),
                notes,
                ..Default::default()
            }),
        }
    }
    fn locked(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// A client streams or is about to.
    pub fn streaming(&self) {
        self.locked().streamed = Some(Instant::now());
    }
    fn quiet(&self) -> Quiet {
        Quiet {
            input: untouched_for(),
            stream: self
                .locked()
                .streamed
                .map(|at| at.elapsed().saturating_sub(STREAM_ENDS)),
        }
    }
    /// A launch begins. Who is at the PC is asked now: the launch itself soon counts as a stream,
    /// and it wakes the display with a mouse move.
    pub fn launching(&self) {
        let quiet = self.quiet();
        let mut inner = self.locked();
        inner.launch = Some((Instant::now(), quiet));
        inner.kept = None;
    }
    /// Who was at the PC as the launch that is here `now` began. Good for that one alone.
    fn found(&self, now: Instant) -> Option<Quiet> {
        let (at, quiet) = self.locked().launch.take()?;
        (now.saturating_duration_since(at) < LAUNCHING).then_some(quiet)
    }
    /// What the device of this launch is told, once.
    pub fn kept(&self) -> Option<String> {
        self.locked().kept.take()
    }
    /// The change under this Windows user that was not put back.
    fn note(&self, user: &str) -> Option<Note> {
        let inner = self.locked();
        inner.notes.iter().find(|note| note.user == user).cloned()
    }
    /// The owner looks at the accounts: the next launch tries every one again.
    fn try_anew(&self) {
        self.locked().expired.clear();
    }
    /// When an account from before is due to come back; none while nothing is to be put back.
    pub fn due(&self, returns: bool) -> Option<Instant> {
        let inner = self.locked();
        let due = inner.notes.iter().filter(|note| note.due(returns));
        due.map(|note| inner.at(note)).min()
    }
}

/// The real PC. Made for one change.
struct Host<'a> {
    h: &'a Shared,
    root: PathBuf,
    /// The Windows user the change is for, also when another one signs in to Windows meanwhile.
    user: Option<String>,
    quiet: Quiet,
    /// The launching device, for the line on its connecting screen.
    device: Option<&'a str>,
    cancel: Option<&'a CommandCancellation>,
    began: Instant,
    downloads: Option<(Instant, bool)>,
    #[cfg(target_os = "linux")]
    gamescope: bool,
}

impl<'a> Host<'a> {
    fn new(
        h: &'a Shared,
        quiet: Quiet,
        device: Option<&'a str>,
        cancel: Option<&'a CommandCancellation>,
    ) -> Option<Self> {
        Some(Self {
            h,
            root: account::installation()?,
            user: account::user(),
            quiet,
            device,
            cancel,
            began: Instant::now(),
            downloads: None,
            #[cfg(target_os = "linux")]
            gamescope: false,
        })
    }
    fn steam(&self, argument: &str) -> bool {
        #[cfg(target_os = "macos")]
        let started: anyhow::Result<()> = Err(anyhow::anyhow!(
            "Steam account switching isn't available on macOS yet."
        ));
        #[cfg(target_os = "linux")]
        let started = account::ask(&self.root, argument);
        #[cfg(windows)]
        let started = Process::spawn_detached(
            &self.root.join("steam.exe"),
            &[argument.into()],
            Target::User { elevated: false },
        );
        if let Err(error) = &started {
            tracing::warn!(%error, argument, "Steam could not be asked");
        }
        started.is_ok()
    }
    fn say(&self) {
        if let Some(device) = self.device {
            self.h.notes.steam_account(device);
        }
    }
    fn downloading(&mut self) -> bool {
        if let Some((at, downloading)) = self.downloads
            && at.elapsed() < DOWNLOADS
        {
            return downloading;
        }
        let root = std::slice::from_ref(&self.root);
        #[cfg(target_os = "linux")]
        let downloading = if self.gamescope {
            !steam::downloads_idle(&self.root)
        } else {
            steam::downloading(root)
        };
        #[cfg(not(target_os = "linux"))]
        let downloading = steam::downloading(root);
        self.downloads = Some((Instant::now(), downloading));
        downloading
    }
    fn person(&self, processes: &[steam::Process]) -> bool {
        #[cfg(target_os = "linux")]
        if self.gamescope {
            // Wayland may hide every window. Never infer absence from an empty list.
            return others_stream(self.h, self.device)
                || untouched_for().is_none_or(|idle| idle < switch::PRESENT);
        }
        let window = butterpollo_win_io::window_list::visible()
            .iter()
            .any(|window| {
                !window.minimized
                    && !window.cloaked
                    && processes.iter().any(|process| {
                        process.pid == window.pid
                            && (launcher_of(&process.name) == Some("steam")
                                || cfg!(target_os = "linux")
                                    && matches!(process.name.as_str(), "steam" | "steamwebhelper"))
                    })
            });
        others_stream(self.h, self.device)
            || switch::person_uses_steam(window, self.quiet.input, self.quiet.stream)
    }
}

/// Whether another device than this one streams or is about to: whoever plays there may play
/// through Steam without its saying so, in a co-op or background game.
fn others_stream(h: &Shared, device: Option<&str>) -> bool {
    let other = |launch: &crate::state::Launch| {
        launch.role == butterpollo_session::session::Role::Stream
            && !device
                .is_some_and(|own| crate::device_access::same_device(own, &launch.client.uuid))
    };
    let sessions = h.sessions.lock().unwrap();
    sessions.pending.values().any(|p| p.live() && other(p))
        || sessions
            .active
            .values()
            .any(|s| !s.stopping() && other(&s.launch))
}

/// Writes this Windows user's note to disk, or removes it there. The host goes by it even when
/// that failed.
fn keep_note(h: &Shared, user: &str, note: Option<&Note>) -> bool {
    let mut inner = h.steam_account.locked();
    inner.notes.retain(|kept| kept.user != user);
    inner.notes.extend(note.cloned());
    let written = write_notes(&h.directory, &inner.notes);
    if let Err(error) = &written {
        tracing::warn!(%error, "the note about the Steam account could not be saved");
    }
    written.is_ok()
}
fn write_notes(directory: &Path, notes: &[Note]) -> Result<()> {
    let path = directory.join(NOTE_FILE);
    if !notes.is_empty() {
        return butterpollo_session::state::atomic_write(&path, &serde_json::to_vec(notes)?);
    }
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

impl Pc for Host<'_> {
    fn user(&mut self) -> Option<String> {
        self.user.clone()
    }
    fn look(&mut self) -> Look {
        let processes = crate::process::session_processes()
            .ok()
            .filter(|_| account::user() == self.user);
        let Some(processes) = processes else {
            // Not knowing is no reason to close anything, nor is another Windows user's Steam.
            return Look {
                client: Client::Starting,
                game: None,
                download: false,
                person: false,
            };
        };
        let client = account::client(&processes);
        let up = matches!(client, Client::SignedIn(_) | Client::SignedOut);
        Look {
            client,
            game: if up { account::game_runs() } else { None },
            download: up && self.downloading(),
            person: up && self.person(&processes),
        }
    }
    fn list(&mut self) -> Option<String> {
        account::list(&self.root)
    }
    fn choice(&mut self) -> Choice {
        Choice {
            login: account::automatic(),
        }
    }
    fn set(&mut self, choice: &Choice, list: &str) -> bool {
        match account::choose(&self.root, &choice.login, list) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "the Steam account could not be chosen");
                false
            }
        }
    }
    fn close(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        if self.gamescope {
            return !self.cancel.is_some_and(CommandCancellation::requested)
                && !self.h.stop.load(std::sync::atomic::Ordering::Acquire)
                && self.user.is_some()
                && self.user == account::user()
                && self.steam("-shutdown");
        }
        self.say();
        self.steam("-shutdown")
    }
    fn start(&mut self) -> bool {
        self.say();
        self.steam("-silent")
    }
    fn note(&mut self, note: Option<&Note>) -> bool {
        self.user
            .as_deref()
            .is_some_and(|user| keep_note(self.h, user, note))
    }
    fn wait(&mut self) -> bool {
        std::thread::sleep(STEP);
        !self.cancel.is_some_and(CommandCancellation::requested)
            && !self.h.stop.load(std::sync::atomic::Ordering::Acquire)
    }
    fn clock(&self) -> Duration {
        self.began.elapsed()
    }
}

/// The Windows user and [`accounts::Account::last`] of `account`, while Steam is signed in to
/// another one and nothing of this host's waits to be put back. None when anything is unclear.
fn beside(h: &Shared, pc: &mut impl Pc, account: u64) -> Option<(String, String)> {
    let user = pc.user()?;
    if h.steam_account.note(&user).is_some()
        || !matches!(pc.look().client, Client::SignedIn(n) if n != number(account))
    {
        return None;
    }
    let list = accounts::accounts(&pc.list()?).ok()?;
    let known = list.into_iter().find(|known| known.id == account)?;
    (known.remembered && !known.last.is_empty()).then_some((user, known.last))
}

/// Whether Steam wanted `account` signed in anew a while ago and nobody has done it since. The
/// launch then goes on as after that try, with Steam untouched in the PC's own account.
fn still_expired(h: &Shared, pc: &mut impl Pc, account: u64) -> bool {
    {
        let mut inner = h.steam_account.locked();
        inner.expired.retain(|old| old.at.elapsed() < EXPIRED);
        if !inner.expired.iter().any(|old| old.account == account) {
            return false;
        }
    }
    let now = beside(h, pc, account);
    let inner = h.steam_account.locked();
    let same = |old: &Expired| {
        now.as_ref()
            .is_some_and(|(user, last)| old.user == *user && old.last == *last)
    };
    inner
        .expired
        .iter()
        .any(|old| old.account == account && same(old))
}

fn remember_expired(h: &Shared, pc: &mut impl Pc, account: u64) {
    if let Some((user, last)) = beside(h, pc, account) {
        let mut inner = h.steam_account.locked();
        inner
            .expired
            .retain(|old| old.account != account || old.user != user);
        inner.expired.push(Expired {
            user,
            account,
            last,
            at: Instant::now(),
        });
    }
}

/// The account of a launch: the host's own argument, or for a start in the console the game's
/// setting and then the host's.
fn wanted(app: &App, args: &HashMap<String, String>, config: &Config) -> Option<u64> {
    let of_app = || {
        app.extra
            .get("config-overrides")
            .and_then(|overrides| overrides.get("steam_account"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    };
    accounts::parse_setting(
        args.get(ARG)
            .map(String::as_str)
            .or_else(of_app)
            .unwrap_or_else(|| config.get("steam_account", "")),
    )
}

/// Before `app` starts: the account chosen for this launch is signed in to Steam, or Steam is as it
/// was and the device is told why ([`Keeper::kept`]). The launch fails only while Steam is in an
/// account this host changed to for another device, or would sign in to it. Nothing happens for an app that does not go
/// through Steam, and nothing at all while no account is chosen and none waits to come back.
pub fn before_launch(
    h: &Shared,
    app: &App,
    args: &HashMap<String, String>,
    config: &Config,
    background: bool,
) -> Result<()> {
    let device = args.get("clientUuid").map(String::as_str);
    let cancel = h.launch_cancellation();
    before_launch_on(h, app, args, config, background, |quiet| {
        let pc = Host::new(h, quiet, device, cancel.as_deref())?;
        #[cfg(target_os = "linux")]
        let pc = Host {
            gamescope: crate::process::app_bool(app, "gamescope", false),
            ..pc
        };
        Some(pc)
    })
}

/// [`before_launch`] on the PC that `pc` makes, none without Steam. It is asked for only when
/// Steam matters to this launch.
fn before_launch_on<P: Pc>(
    h: &Shared,
    app: &App,
    args: &HashMap<String, String>,
    config: &Config,
    background: bool,
    pc: impl FnOnce(Quiet) -> Option<P>,
) -> Result<()> {
    // Used up by this launch even when Steam does not matter to it: never by a later one.
    let quiet = h.steam_account.found(Instant::now());
    let wanted = wanted(app, args, config);
    // Also with the return turned off: they say whose account Steam is in.
    let changed = !h.steam_account.locked().notes.is_empty();
    if background {
        return Ok(());
    }
    // Changing or restoring an account starts a client on the login desktop before
    // the private compositor exists. Never start the game in another device's account.
    #[cfg(target_os = "linux")]
    if crate::process::app_bool(app, "gamescope", false) {
        if app.extra.contains_key("gamescope-steam-profile") {
            anyhow::ensure!(
                wanted.is_none(),
                "Choose either a separate Steam profile or a Steam account for this device"
            );
            return Ok(());
        }
        let direct = crate::process::steam_launch(app)?;
        if (wanted.is_some() || changed)
            && (direct || steam::launched_through_steam(&serde_json::to_value(app)?))
        {
            bail!(
                "Gamescope needs the PC's current Steam account. Finish any pending account change and turn off account switching for this game."
            );
        }
        if direct
            && config.gamescope_close_steam()
            && let Some(mut pc) = pc(quiet.unwrap_or_default())
        {
            switch::close_for_gamescope(&mut pc).map_err(anyhow::Error::msg)?;
        }
        // The launcher checks again after prep, including when Steam was not found here.
        return Ok(());
    }
    if (wanted.is_none() && !changed) || !steam::launched_through_steam(&serde_json::to_value(app)?)
    {
        return Ok(());
    }
    let quiet = quiet.unwrap_or_else(|| h.steam_account.quiet());
    let keep = |why: Refusal| h.steam_account.locked().kept = Some(why.kept());
    let Some(mut pc) = pc(quiet) else {
        if wanted.is_some() {
            keep(Refusal::NotInstalled);
        }
        return Ok(());
    };
    let stands = pc.user().and_then(|user| h.steam_account.note(&user));
    if wanted.is_none() && stands.is_none() {
        return Ok(());
    }
    if let Some(account) = wanted
        && still_expired(h, &mut pc, account)
    {
        tracing::warn!("the sign-in of this device's Steam account is still expired");
        keep(Refusal::WaitsForSignIn);
        return Ok(());
    }
    /// The line on the connecting screen goes with the change, however it ends.
    struct Said<'a>(&'a Shared);
    impl Drop for Said<'_> {
        fn drop(&mut self) {
            self.0.notes.steam_account_done();
        }
    }
    let _said = Said(h);
    let began = Instant::now();
    let outcome = switch::for_launch(&mut pc, wanted, stands);
    let ms = began.elapsed().as_millis() as u64;
    let unfinished = h
        .steam_account
        .locked()
        .notes
        .iter()
        .any(|note| note.failed);
    if unfinished {
        h.steam_account.locked().tried = None;
        // The maintenance loop may rest: it puts an unfinished change right.
        h.maintain_wake().notify_one();
    }
    if h.launch_stopped() {
        bail!(crate::process::LAUNCH_STOPPED);
    }
    match outcome {
        Ok(Launch::Ready(ready)) => {
            let changed = ready == Ready::Changed;
            tracing::info!(changed, ms, "Steam account checked before the launch");
        }
        Ok(Launch::Kept(why)) => {
            tracing::warn!(
                ?why,
                ms,
                "the game starts without the Steam account of its device"
            );
            keep(why);
            if let Some(account) = wanted.filter(|_| why == Refusal::WaitsForSignIn) {
                remember_expired(h, &mut pc, account);
            }
        }
        Err(why) => {
            tracing::warn!(?why, ms, "Steam is not back in the account it had");
            bail!(why.blocked());
        }
    }
    Ok(())
}

/// When [`tick`] has something to do; none while nothing waits to come back.
pub fn due(h: &Shared) -> Option<Instant> {
    if h.steam_account.locked().notes.is_empty() {
        return None;
    }
    let returns = h.config.read().unwrap().steam_account_return();
    h.steam_account.due(returns)
}

/// Puts the account from before back when that is due. From the maintenance loop, off its thread.
pub fn tick(h: &Shared) {
    tick_on(h, |quiet| Host::new(h, quiet, None, None));
}

fn tick_on<P: Pc>(h: &Shared, pc: impl FnOnce(Quiet) -> Option<P>) {
    if !due(h).is_some_and(|at| at <= Instant::now()) {
        return;
    }
    // A launch goes first; it looks at the note itself.
    let Ok(_transition) = h.launch_transition.try_lock() else {
        return;
    };
    if crate::updater::streaming(h) || h.current_app.lock().unwrap().is_some() {
        h.steam_account.streaming();
        return;
    }
    let quiet = h.steam_account.quiet();
    let mut pc = pc(quiet);
    let user = pc.as_mut().and_then(Pc::user);
    let returns = h.config.read().unwrap().steam_account_return();
    let note = {
        let mut inner = h.steam_account.locked();
        let note = inner
            .notes
            .iter()
            .find(|note| Some(&note.user) == user.as_ref())
            .filter(|note| note.due(returns) && inner.at(note) <= Instant::now())
            .cloned();
        inner.tried = Some(Instant::now());
        note
    };
    // The change of another Windows user waits for them.
    let (Some(mut pc), Some(note)) = (pc, note) else {
        return;
    };
    match switch::put_back(&mut pc, &note) {
        Ok(returned) => tracing::info!(?returned, "the Steam account from before the stream"),
        Err(why) => tracing::debug!(?why, "the Steam account from before waits"),
    }
}

/// What the owner can clear when it does not go away by itself: changes that were not put back,
/// of whoever is signed in to Windows and of others, and games Steam only marks as running.
fn left(h: &Shared, user: Option<&str>, games: usize) -> Value {
    let inner = h.steam_account.locked();
    let (own, others): (Vec<_>, Vec<_>) = inner
        .notes
        .iter()
        .partition(|note| Some(note.user.as_str()) == user);
    json!({"change": !own.is_empty(), "other_users": !others.is_empty(), "games": games})
}

/// `/api/steam/accounts/clear`, for the console alone: forgets every open change, so the account
/// Steam is in now counts as the PC's own, and the marks of games that no longer run.
pub fn clear(h: &Shared) -> Result<Value> {
    clear_with(h, account::clear_marks)?;
    Ok(list(h))
}
fn clear_with(h: &Shared, marks: impl FnOnce() -> Result<()>) -> Result<()> {
    let Ok(_transition) = h.launch_transition.try_lock() else {
        bail!("A game is starting or Steam is changing its account. Try again in a minute.");
    };
    {
        let mut inner = h.steam_account.locked();
        write_notes(&h.directory, &[])?;
        inner.notes.clear();
    }
    tracing::info!("the open changes of the Steam account were cleared in the console");
    marks()
}

/// `/api/steam/accounts`, for the console alone: the accounts Steam remembers on this PC, and what
/// is [`left`].
pub fn list(h: &Shared) -> Value {
    h.steam_account.try_anew();
    let left = left(h, account::user().as_deref(), account::marks());
    let answer = |accounts: Vec<Value>, problem: Option<&str>| json!({"status": true, "accounts": accounts, "problem": problem, "left": left});
    let Some(root) = account::installation() else {
        #[cfg(target_os = "macos")]
        return answer(
            vec![],
            Some("Steam account switching isn't available on macOS yet."),
        );
        #[cfg(not(target_os = "macos"))]
        return answer(vec![], Some("Steam was not found on this PC."));
    };
    let read = account::list(&root).and_then(|text| accounts::accounts(&text).ok());
    let Some(read) = read else {
        return answer(
            vec![],
            Some("Steam's list of accounts could not be read. Start Steam on this PC once."),
        );
    };
    let signed_in = match crate::process::session_processes().map(|list| account::client(&list)) {
        Ok(Client::SignedIn(number)) => Some(number),
        _ => None,
    };
    answer(
        read.iter()
            .map(|account| {
                json!({
                    // As `steam_account` stores it.
                    "id": accounts::setting(account.id),
                    "name": account.name,
                    "login": account.login,
                    "remembered": account.remembered,
                    "signed_in": signed_in == Some(number(account.id)),
                })
            })
            .collect(),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;
    use butterpollo_session::session::Role;

    const MIA: &str = "steam:76561197960266729";
    const DAD: &str = "steam:76561197960266730";
    /// Not in Steam's list.
    const TOM: &str = "steam:76561197960266731";
    const USER: &str = "S-1-5-21-1-2-3-1001";
    const LIST: &str = "\"users\"\n{\n\t\"76561197960266729\"\n\t{\n\t\t\"AccountName\"\t\t\"mia\"\n\t\t\"PersonaName\"\t\t\"Mia\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\t}\n\t\"76561197960266730\"\n\t{\n\t\t\"AccountName\"\t\t\"dad\"\n\t\t\"PersonaName\"\t\t\"Dad\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\t}\n}\n";

    fn note(failed: bool) -> Note {
        Note {
            user: USER.into(),
            before: None,
            to: accounts::parse_setting(MIA).into_iter().collect(),
            ran: true,
            failed,
            closing: 0,
            returned: 0,
            seen: false,
        }
    }

    #[test]
    fn a_launch_takes_its_own_account_before_the_hosts() {
        let host = Config::parse(&format!("steam_account = {MIA}\n")).unwrap();
        let none = Config::default();
        let id = accounts::parse_setting(MIA);
        assert!(id.is_some());
        let game = steam_game();
        assert_eq!(wanted(&game, &HashMap::new(), &none), None);
        assert_eq!(wanted(&game, &HashMap::new(), &host), id);
        // Started in the console: the game's own account.
        let mut dads = steam_game();
        let own = json!({"steam_account": DAD});
        dads.extra.insert("config-overrides".into(), own);
        let dad = accounts::parse_setting(DAD);
        assert_eq!(wanted(&dads, &HashMap::new(), &host), dad);
        let args = |value: &str| HashMap::from([(ARG.to_owned(), value.to_owned())]);
        assert_eq!(wanted(&dads, &args(MIA), &none), id);
        assert_eq!(
            wanted(&game, &args(accounts::NONE), &host),
            None,
            "none for this device"
        );
    }

    #[test]
    fn nothing_is_due_without_a_note_and_a_return_waits_for_the_last_stream() {
        let keeper = Keeper::default();
        assert_eq!(keeper.due(true), None);
        keeper.locked().notes = vec![note(false)];
        assert_eq!(keeper.due(false), None, "the owner wants no return");
        keeper.streaming();
        let ended = keeper.locked().streamed.unwrap();
        assert_eq!(keeper.due(true), Some(ended + RETURN_AFTER));
        // A change that failed goes back soon, whatever the owner chose.
        keeper.locked().notes = vec![note(true)];
        assert_eq!(keeper.due(false), Some(ended + AFTER_FAILURE));
        // A refused try is not repeated at once.
        keeper.locked().tried = Some(ended);
        assert_eq!(keeper.due(false), Some(ended + RETRY));
    }

    #[test]
    fn who_is_at_the_pc_is_asked_before_the_launch_counts_as_a_stream() {
        let keeper = Keeper::default();
        keeper.launching();
        keeper.streaming();
        assert_eq!(keeper.found(Instant::now()).unwrap().stream, None);
        assert_eq!(keeper.quiet().stream, Some(Duration::ZERO));
        assert_eq!(keeper.found(Instant::now()), None, "for one launch only");
        // A game that waited hours for someone to sign in to Windows asks anew.
        keeper.launching();
        assert_eq!(keeper.found(Instant::now() + LAUNCHING), None);
    }

    #[test]
    fn a_device_is_told_once_and_only_about_its_own_launch() {
        let keeper = Keeper::default();
        keeper.locked().kept = Some("kept".into());
        assert_eq!(keeper.kept().as_deref(), Some("kept"));
        assert_eq!(keeper.kept(), None);
        // One whose launch failed later is not told to the next device.
        keeper.locked().kept = Some("kept".into());
        keeper.launching();
        assert_eq!(keeper.kept(), None);
    }

    #[test]
    fn the_note_survives_a_restart_of_the_host_and_a_damaged_one_is_none() {
        let folder = std::env::temp_dir().join(format!("steam-account-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        assert!(Keeper::load(&folder).locked().notes.is_empty());
        write_notes(&folder, &[note(false)]).unwrap();
        let keeper = Keeper::load(&folder);
        assert_eq!(keeper.locked().notes, [note(false)]);
        // Who streamed until the host restarted gets the two minutes too.
        assert!(keeper.due(true).unwrap() > Instant::now() + RETURN_AFTER / 2);
        std::fs::write(folder.join(NOTE_FILE), b"{").unwrap();
        assert!(Keeper::load(&folder).locked().notes.is_empty());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// A Steam that does at once what it is asked to, across several launches.
    struct Fake {
        user: &'static str,
        client: Client,
        login: String,
        list: String,
        game: bool,
        now: Duration,
        did: Vec<&'static str>,
        /// The login names Steam shows its sign-in window for.
        expired: &'static [&'static str],
    }
    impl Fake {
        fn is(&self, account: &str) -> bool {
            self.client == signed_in(account)
        }
    }
    fn signed_in(account: &str) -> Client {
        Client::SignedIn(number(accounts::parse_setting(account).unwrap()))
    }
    /// Dad's Steam, with nobody there.
    fn dads() -> Fake {
        Fake {
            user: USER,
            client: signed_in(DAD),
            login: "dad".into(),
            list: LIST.into(),
            game: false,
            now: Duration::ZERO,
            did: vec![],
            expired: &[],
        }
    }
    /// It, with the note where the host keeps it.
    struct On<'a>(&'a Shared, &'a mut Fake);
    impl Pc for On<'_> {
        fn user(&mut self) -> Option<String> {
            Some(self.1.user.into())
        }
        fn look(&mut self) -> Look {
            Look {
                client: self.1.client,
                game: Some(self.1.game),
                download: false,
                person: false,
            }
        }
        fn list(&mut self) -> Option<String> {
            Some(self.1.list.clone())
        }
        fn choice(&mut self) -> Choice {
            Choice {
                login: self.1.login.clone(),
            }
        }
        fn set(&mut self, choice: &Choice, list: &str) -> bool {
            self.1.login = choice.login.clone();
            self.1.list = list.into();
            true
        }
        fn close(&mut self) -> bool {
            self.1.did.push("close");
            self.1.client = Client::Closed;
            true
        }
        fn start(&mut self) -> bool {
            self.1.did.push("start");
            let known = accounts::accounts(&self.1.list).unwrap();
            self.1.client = known
                .iter()
                .find(|account| account.login == self.1.login)
                .filter(|account| !self.1.expired.contains(&account.login.as_str()))
                .map_or(Client::SignedOut, |account| {
                    Client::SignedIn(number(account.id))
                });
            true
        }
        fn note(&mut self, note: Option<&Note>) -> bool {
            keep_note(self.0, self.1.user, note)
        }
        fn wait(&mut self) -> bool {
            self.1.now += STEP;
            true
        }
        fn clock(&self) -> Duration {
            self.1.now
        }
    }

    fn steam_game() -> App {
        serde_json::from_value(json!({"name": "Game", "cmd": "steam://rungameid/570"})).unwrap()
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn gamescope_profile_never_asks_the_desktop_client_to_exit() {
        let f = Fixture::new();
        let mut game = steam_game();
        let config = Config::parse(
            "gamescope = true\ngamescope_steam_profile = Family\ngamescope_close_steam = true\n",
        )
        .unwrap();
        for command in [
            "steam://rungameid/570",
            "steam://open/games",
            "$(LAUNCH)",
            "imported",
        ] {
            game.cmd = command.into();
            crate::gamescope::prepare(&mut game, &config);
            if command == "imported" {
                game.extra.insert("launcher-command".into(), json!(command));
                game.extra.insert(
                    "launcher-launch".into(),
                    json!(butterpollo_session::library::Launch::Uri {
                        uri: "steam://open/games".into()
                    }),
                );
            } else {
                game.cmd = crate::process::expand(
                    &game.cmd,
                    &std::collections::BTreeMap::from([(
                        "LAUNCH".into(),
                        "steam -gamepadui".into(),
                    )]),
                )
                .unwrap();
            }
            crate::gamescope::resolve_profile(&mut game).unwrap();
            assert_eq!(game.extra["gamescope-steam-profile"], "Family");
            before_launch_on(
                &f.host,
                &game,
                &HashMap::new(),
                &config,
                false,
                |_| -> Option<On<'_>> {
                    panic!("must not inspect or close Steam on the desktop");
                },
            )
            .unwrap();
            game.extra
                .insert("game-files".into(), json!([{"path":"game.ini"}]));
            assert!(crate::gamescope::resolve_profile(&mut game).is_err());
            game.extra.remove("game-files");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gamescope_closes_steam_only_when_asked_and_without_an_account_switch() {
        let f = Fixture::new();
        let h = &f.host;
        let mut game = steam_game();
        game.extra.insert("gamescope".into(), true.into());
        let mut steam = dads();
        let launch = |config: &Config, steam: &mut Fake| {
            before_launch_on(h, &game, &HashMap::new(), config, false, |_| {
                Some(On(h, steam))
            })
        };
        launch(&Config::default(), &mut steam).unwrap();
        assert!(steam.did.is_empty());
        let enabled = Config::parse("gamescope_close_steam = true\n").unwrap();
        steam.game = true;
        assert!(launch(&enabled, &mut steam).is_err());
        steam.game = false;
        let switching = Config::parse(&format!(
            "gamescope_close_steam = true\nsteam_account = {MIA}\n"
        ))
        .unwrap();
        assert!(launch(&switching, &mut steam).is_err());
        assert!(steam.did.is_empty());
        launch(&enabled, &mut steam).unwrap();
        assert_eq!(steam.did, ["close"]);
    }

    fn config(returns: bool) -> Config {
        Config::parse(&format!("steam_account_return = {returns}\n")).unwrap()
    }
    /// A device with this account, empty for none, starts a Steam game.
    fn launch(h: &Shared, steam: &mut Fake, account: &str, returns: bool) -> Result<()> {
        let args = HashMap::from([
            (ARG.to_owned(), account.to_owned()),
            ("clientUuid".to_owned(), "device".to_owned()),
        ]);
        h.steam_account.launching();
        before_launch_on(h, &steam_game(), &args, &config(returns), false, |_| {
            Some(On(h, steam))
        })
    }
    fn no_steam(_: Quiet) -> Option<On<'static>> {
        panic!("Steam is not looked for")
    }

    #[test]
    fn off_or_not_through_steam_nothing_is_looked_at_and_the_picture_is_used_up() {
        let f = Fixture::new();
        let h = &f.host;
        let other: App =
            serde_json::from_value(json!({"name": "Game", "cmd": "game.exe"})).unwrap();
        for (app, account, background) in [
            (steam_game(), "", false),
            (other, MIA, false),
            (steam_game(), MIA, true),
        ] {
            let args = HashMap::from([(ARG.to_owned(), account.to_owned())]);
            h.steam_account.launching();
            before_launch_on(h, &app, &args, &config(true), background, no_steam).unwrap();
            assert_eq!(h.steam_account.found(Instant::now()), None);
            assert_eq!(h.steam_account.kept(), None);
        }
        assert_eq!(due(h), None);
        tick_on(h, no_steam);
    }

    #[test]
    fn with_the_return_off_the_host_still_knows_whose_account_steam_is_in() {
        let f = Fixture::new();
        let h = &f.host;
        h.config
            .write()
            .unwrap()
            .values
            .insert("steam_account_return".into(), "false".into());
        // A device without an account, and one whose account Steam does not know.
        for account in ["", TOM] {
            let mut steam = dads();
            launch(h, &mut steam, MIA, false).unwrap();
            assert!(steam.is(MIA));
            assert_eq!(due(h), None, "it does not go back by itself");
            tick_on(h, no_steam);
            assert_eq!(Keeper::load(&h.directory).locked().notes.len(), 1);

            // While her game runs, nobody else starts one with her saves.
            steam.game = true;
            let refused = launch(h, &mut steam, account, false).unwrap_err();
            assert!(refused.to_string().contains("goes first"), "{refused}");
            assert!(steam.is(MIA));

            steam.game = false;
            launch(h, &mut steam, account, false).unwrap();
            assert!(steam.is(DAD));
            assert_eq!(h.steam_account.kept().is_some(), account == TOM);
            assert!(h.steam_account.locked().notes.is_empty());
            assert!(!h.directory.join(NOTE_FILE).exists());
        }
    }

    /// Mia's sign-in has expired, which her device has just found out.
    fn expired(h: &Shared) -> Fake {
        let mut steam = Fake {
            expired: &["mia"],
            list: LIST.replace(
                "\t\t\"RememberPassword\"",
                "\t\t\"Timestamp\"\t\t\"1766000000\"\n\t\t\"RememberPassword\"",
            ),
            ..dads()
        };
        tries(h, &mut steam, true);
        steam
    }
    /// Her device starts a game: with a try of her account or without, it is told the same and Dad's
    /// is signed in.
    fn tries(h: &Shared, steam: &mut Fake, tried: bool) {
        steam.did.clear();
        steam.now = Duration::ZERO;
        launch(h, steam, MIA, true).unwrap();
        let told = h.steam_account.kept();
        assert_eq!(told, Some(Refusal::WaitsForSignIn.kept()));
        assert!(steam.is(DAD));
        assert_eq!(due(h), None);
        assert_eq!(!steam.did.is_empty(), tried, "{:?}", steam.did);
        assert_eq!(steam.now >= Duration::from_secs(40), tried);
    }

    #[test]
    fn an_expired_sign_in_is_waited_for_once() {
        let f = Fixture::new();
        let h = &f.host;
        let mut steam = expired(h);
        tries(h, &mut steam, false);
        // Another Windows user's Steam is another one.
        let mut other = Fake {
            user: "S-1-5-21-1-2-3-1002",
            ..dads()
        };
        launch(h, &mut other, MIA, true).unwrap();
        assert!(other.is(MIA));
        clear_with(h, || Ok(())).unwrap();
        // Dad signs in again: his own line of the list says nothing about hers.
        let at = steam.list.rfind("1766000000").unwrap();
        steam.list.replace_range(at..at + 10, "1766000099");
        tries(h, &mut steam, false);
    }

    #[test]
    fn an_expired_sign_in_is_tried_again_once_anything_may_have_changed() {
        let f = Fixture::new();
        let h = &f.host;
        // The owner looks at the accounts, or ten minutes pass.
        let mut steam = expired(h);
        h.steam_account.try_anew();
        tries(h, &mut steam, true);
        // A PC that has just started can't count back that far.
        if let Some(long_ago) = Instant::now().checked_sub(EXPIRED) {
            h.steam_account.locked().expired[0].at = long_ago;
            tries(h, &mut steam, true);
        }
        // Mia signed in at the PC, then Dad again.
        steam.expired = &[];
        steam.list = steam.list.replacen("1766000000", "1766000050", 1);
        launch(h, &mut steam, MIA, true).unwrap();
        assert!(steam.is(MIA));
        assert_eq!(h.steam_account.kept(), None);
    }

    #[test]
    fn an_expired_sign_in_never_hides_who_steam_is_signed_in_to() {
        let f = Fixture::new();
        let h = &f.host;
        // She is signed in by now, whatever the list says.
        let mut steam = expired(h);
        steam.client = signed_in(MIA);
        launch(h, &mut steam, MIA, true).unwrap();
        assert_eq!(h.steam_account.kept(), None);
        // Steam is in the account of Tom's device, whose game still runs: hers must not start.
        let mut stands = note(false);
        stands.before = accounts::parse_setting(DAD);
        stands.to = accounts::parse_setting(TOM).into_iter().collect();
        steam.client = signed_in(TOM);
        steam.game = true;
        keep_note(h, USER, Some(&stands));
        assert!(launch(h, &mut steam, MIA, true).is_err());
    }

    #[test]
    fn a_sign_in_that_fails_for_everybody_is_not_an_expired_one() {
        let f = Fixture::new();
        let h = &f.host;
        // No network: Steam does not come back to Dad's account either.
        let mut steam = expired(h);
        h.steam_account.try_anew();
        steam.expired = &["mia", "dad"];
        launch(h, &mut steam, MIA, true).unwrap();
        assert!(h.steam_account.kept().is_some());
        // It is back, and so is she.
        steam.expired = &[];
        launch(h, &mut steam, MIA, true).unwrap();
        assert!(steam.is(MIA));
        assert_eq!(h.steam_account.kept(), None);
    }

    #[test]
    fn dad_comes_back_by_himself_once_nobody_streams() {
        let f = Fixture::new();
        let h = &f.host;
        let mut steam = dads();
        launch(h, &mut steam, MIA, true).unwrap();
        assert!(due(h).is_some());

        let session = f.session(f.client(0), Role::Stream);
        tick_on(h, no_steam);
        h.sessions.lock().unwrap().active.remove(&session.launch.id);
        // Two minutes after that stream.
        assert!(due(h).unwrap() > Instant::now() + RETURN_AFTER / 2);
        tick_on(h, no_steam);

        h.steam_account.locked().streamed = None;
        tick_on(h, |_| Some(On(h, &mut steam)));
        assert!(steam.is(DAD));
        assert_eq!(steam.did, ["close", "start", "close", "start"]);
        // A minute later he is seen, and that was it.
        assert!(due(h).unwrap() > Instant::now() + RETRY / 2);
        h.steam_account.locked().tried = None;
        tick_on(h, |_| Some(On(h, &mut steam)));
        assert_eq!(due(h), None);
        assert_eq!(steam.did.len(), 4);
    }

    #[test]
    fn only_another_devices_stream_counts_as_someone_playing() {
        let f = Fixture::new();
        let h = &f.host;
        assert!(!others_stream(h, None));
        let session = f.session(f.client(0), Role::Stream);
        let own = session.launch.client.uuid.as_str();
        assert!(!others_stream(h, Some(own)));
        assert!(others_stream(h, Some("another device")));
        assert!(others_stream(h, None));
    }

    #[test]
    fn every_windows_user_has_their_own_change_and_the_owner_can_clear_what_is_left() {
        let f = Fixture::new();
        let h = &f.host;
        let mut steam = dads();
        launch(h, &mut steam, MIA, true).unwrap();
        // Somebody else signs in to Windows, with a Steam of their own.
        let mut other = Fake {
            user: "S-1-5-21-1-2-3-1002",
            ..dads()
        };
        launch(h, &mut other, "", true).unwrap();
        assert!(other.did.is_empty());
        launch(h, &mut other, MIA, true).unwrap();
        assert!(other.is(MIA), "the first one's change is not in the way");
        assert_eq!(Keeper::load(&h.directory).locked().notes.len(), 2);
        launch(h, &mut other, "", true).unwrap();
        assert!(other.is(DAD));

        // The first one's waits for them, whoever looks.
        h.steam_account.locked().streamed = None;
        other.did.clear();
        tick_on(h, |_| Some(On(h, &mut other)));
        assert!(other.did.is_empty() && steam.is(MIA));
        let is_left = |user| left(h, Some(user), 1);
        assert_eq!(
            is_left(USER),
            json!({"change": true, "other_users": false, "games": 1})
        );
        assert_eq!(
            is_left(other.user),
            json!({"change": false, "other_users": true, "games": 1})
        );

        // Not while a game starts.
        let starts = h.launch_transition.lock().unwrap();
        assert!(clear_with(h, || panic!("nothing is cleared")).is_err());
        drop(starts);
        clear_with(h, || Ok(())).unwrap();
        assert!(!h.directory.join(NOTE_FILE).exists());
        assert_eq!(due(h), None);
        assert_eq!(left(h, Some(USER), 0)["change"], false);
    }
}
