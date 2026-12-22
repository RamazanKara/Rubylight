//! Changing the account Steam is signed in with before a game starts, and changing it back.
//!
//! The PC's side is behind [`Pc`], so every case runs against a made-up Steam. The rules:
//! * nothing changes while a game runs, something downloads or someone at the PC uses Steam;
//! * Steam is asked to close and never killed;
//! * a launch never waits on a doubt: Steam goes back to what it was and the game starts as it
//!   always did ([`for_launch`]). It is refused only while Steam is in an account this host signed
//!   in for another device, or would sign in to it: those games and saves are not this one's;
//! * what was there before is written down first ([`Note`]), so a failed change, a crash of the
//!   host or a restart of the PC can still be put right.
use super::{Account, Damaged, accounts, choose, number};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// The note's file in the host's profile.
pub const NOTE_FILE: &str = "steam-account.json";
/// How often Steam is looked at while something is waited for.
pub const STEP: Duration = Duration::from_millis(500);
/// How long Steam may still be starting when a launch finds it so.
const SETTLE: Duration = Duration::from_secs(20);
/// How long a game that was just closed may still count as running.
const GAME_ENDS: Duration = Duration::from_secs(10);
/// How long Steam may take to close. It waits for the saves of the last game to upload.
const CLOSES: Duration = Duration::from_secs(30);
/// The same with nobody signed in: there is nothing to upload, and its sign-in window may not
/// close at all. A launch waits for that window no longer than this.
const WINDOW: Duration = Duration::from_secs(10);
/// How long Steam's window may be up with nobody signed in. Steam signs a remembered account in
/// within seconds; longer means it waits for a password, a code or a choice.
const SIGNS_IN: Duration = Duration::from_secs(40);
/// The whole change.
const WHOLE: Duration = Duration::from_secs(60);
/// A change and what puts it back. With a return that a launch may have to wait for first
/// ([`CLOSES`]) it is still shorter than the 120 s a device waits.
const LAUNCH: Duration = Duration::from_secs(85);
/// How long nobody may have played before the account from before comes back.
pub const RETURN_AFTER: Duration = Duration::from_secs(120);
/// Someone who touched the PC this recently, with a Steam window open, uses Steam.
pub const PRESENT: Duration = Duration::from_secs(5 * 60);
/// How many looks, a minute apart, a Steam that was asked to close may still take to do it. After
/// that it stays open for good, and one that closes was closed by somebody.
const CLOSING_LOOKS: u8 = 5;
/// How often the account from before is put back without a launch asking for it. A Steam that does
/// not close, or signs in to the other one again and again, is not asked for ever.
const RETURNS: u8 = 3;

/// Steam as it is right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    Closed,
    /// Running without its windows yet: starting, or updating itself.
    Starting,
    /// Up, with nobody signed in.
    SignedOut,
    /// Up, with the account of this number ([`number`]).
    SignedIn(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub client: Client,
    /// Whether a game runs; none when Steam does not say.
    pub game: Option<bool>,
    pub download: bool,
    /// Someone at the PC uses Steam ([`person_uses_steam`]).
    pub person: bool,
}

/// What Steam's automatic sign-in is set to.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Choice {
    /// The login name; empty when none is set.
    pub login: String,
}

/// The PC as this module needs it.
pub trait Pc {
    /// The Windows user whose Steam this is, none when nobody is signed in to Windows.
    fn user(&mut self) -> Option<String>;
    fn look(&mut self) -> Look;
    /// The text of Steam's account list, none when it can't be read.
    fn list(&mut self) -> Option<String>;
    fn choice(&mut self) -> Choice;
    /// Set the automatic sign-in and the account list's text. Only with Steam closed.
    fn set(&mut self, choice: &Choice, list: &str) -> bool;
    /// Ask Steam to close, as its own menu does. Returns at once.
    fn close(&mut self) -> bool;
    /// Start Steam without a window. Returns at once.
    fn start(&mut self) -> bool;
    /// Write the note down, or remove it.
    fn note(&mut self, note: Option<&Note>) -> bool;
    /// Wait for [`STEP`]. False when the launch was stopped meanwhile.
    fn wait(&mut self) -> bool;
    /// Time since any fixed moment.
    fn clock(&self) -> Duration;
}

/// What a change has to put back. Account ids only, no names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// The Windows user whose Steam was changed: every Windows user has their own choice.
    pub user: String,
    /// The account before the first change; none when Steam signed nobody in by itself.
    pub before: Option<u64>,
    /// The accounts of devices that Steam may be in, or sign in to, since: the last change's comes
    /// last. More than one only after a change that did not finish.
    pub to: Vec<u64>,
    /// Whether Steam ran before the first change.
    pub ran: bool,
    /// The last change did not finish: this is put back even when the owner wants no return.
    #[serde(default)]
    pub failed: bool,
    /// Looks left for a Steam that was asked to close and has not yet; 0 for none.
    #[serde(default)]
    pub closing: u8,
    /// How often putting the account from before back was tried. The note goes once Steam was seen
    /// in it.
    #[serde(default)]
    pub returned: u8,
    /// Somebody else was signed in since the change: who closes Steam then wants it closed.
    #[serde(default)]
    pub seen: bool,
}

impl Note {
    /// Whether this is put back without a launch asking for it. `returns`: the owner wants the
    /// account from before back after the stream. Without that, the note still says whose account
    /// Steam is in.
    pub fn due(&self, returns: bool) -> bool {
        self.closing > 0 || ((self.failed || returns) && self.returned < RETURNS)
    }
}

/// Why the account was not changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotInstalled,
    ListUnreadable,
    Unknown,
    NeedsPassword,
    /// The account signed in now could not come back by itself.
    NotRemembered,
    /// The account from before is no longer in Steam's list.
    BeforeGone,
    GameRuns,
    GameUnknown,
    Downloading,
    InUse,
    Busy,
    StaysOpen,
    WaitsForSignIn,
    OtherAccount,
    NotWritten,
    Stopped,
}

impl Refusal {
    pub const ALL: [Self; 16] = [
        Self::NotInstalled,
        Self::ListUnreadable,
        Self::Unknown,
        Self::NeedsPassword,
        Self::NotRemembered,
        Self::BeforeGone,
        Self::GameRuns,
        Self::GameUnknown,
        Self::Downloading,
        Self::InUse,
        Self::Busy,
        Self::StaysOpen,
        Self::WaitsForSignIn,
        Self::OtherAccount,
        Self::NotWritten,
        Self::Stopped,
    ];
    fn why(self) -> &'static str {
        match self {
            Self::NotInstalled => "Steam was not found on the PC.",
            Self::ListUnreadable => {
                "The PC can't read Steam's list of accounts. Start Steam on the PC once."
            }
            Self::Unknown => {
                "Steam on the PC no longer knows the chosen account. Sign in to it once in Steam on the PC, with Remember me on."
            }
            Self::NeedsPassword => {
                "Steam asks for the password of the chosen account. Sign in to it once in Steam on the PC, with Remember me on."
            }
            Self::NotRemembered => {
                "Steam would ask for the password of the account that is signed in now, so it stays. Sign in to that account once more in Steam on the PC, with Remember me on."
            }
            Self::BeforeGone => "The account from before is no longer in Steam's list on the PC.",
            Self::GameRuns => "Another game is running in Steam on the PC.",
            Self::GameUnknown => {
                "Steam on the PC does not say whether a game is running. If none is, open Rubylight on the PC under Settings, Games, and choose Clear at Steam account."
            }
            Self::Downloading => "Steam on the PC is downloading.",
            Self::InUse => "Someone is using Steam on the PC right now.",
            Self::Busy => "Steam on the PC is starting or updating itself.",
            Self::StaysOpen => "Steam on the PC did not close.",
            Self::WaitsForSignIn => {
                "Steam on the PC did not sign in to the chosen account. Sign in to it once on the PC. If Steam asks which account to use each time it starts, turn that off in Steam under Settings, Interface."
            }
            Self::OtherAccount => {
                "Steam on the PC signed in to another account than the chosen one."
            }
            Self::NotWritten => {
                "The PC could not change Steam's account. The host log on the PC says why."
            }
            Self::Stopped => "The launch was stopped.",
        }
    }
    /// For the device whose game starts all the same. Names nobody, as every text here.
    pub fn kept(self) -> String {
        format!(
            "The game uses the Steam account that is signed in on the PC, not the one chosen for this device. {}",
            self.why()
        )
    }
    /// For the device whose game does not start, as Steam could not be brought back: whose turn it
    /// is and what to do. It may not see the other account, so neither that one nor its device is
    /// named.
    pub fn blocked(self) -> String {
        let then = match self {
            Self::GameRuns => "Its game is still running. Close that game, then try again.",
            Self::Downloading => {
                "Steam is downloading. Wait until it is done or pause it on the PC, then try again."
            }
            Self::InUse => {
                "Someone is using Steam on the PC right now. Try again when they are done."
            }
            Self::Busy => "Steam is starting or updating itself. Try again in a few minutes.",
            Self::StaysOpen => {
                "Steam did not close when asked. Close it on the PC, then try again."
            }
            Self::GameUnknown => {
                "Steam does not say whether a game is running. If none is, close Steam on the PC, then try again."
            }
            Self::BeforeGone => {
                "The account from before is no longer in Steam's list. Open Steam on the PC and sign in to the account to use there, or choose one for this device in Rubylight on the PC, then try again."
            }
            Self::Stopped => "Try again in a moment.",
            Self::NotInstalled
            | Self::ListUnreadable
            | Self::Unknown
            | Self::NeedsPassword
            | Self::NotRemembered
            | Self::WaitsForSignIn
            | Self::OtherAccount
            | Self::NotWritten => {
                "Open Steam on the PC and sign in to the account that is usually used there, then try again."
            }
        };
        format!(
            "The game was not started. Steam on the PC still uses the account of the device that played before, and that one goes first. {then}"
        )
    }
}

/// How a launch goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// With the account it should have.
    Ready(Ready),
    /// Without the change, in the account the PC had before any change of this host's.
    Kept(Refusal),
}

/// What a launch found or did. The game may start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ready {
    /// The wanted account was signed in already.
    Already,
    Changed,
}

/// What came of putting the account back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Returned {
    Done,
    /// And Steam starts again. Its note stays until it was seen in the account from before.
    Started,
    /// Somebody has chosen the account by now: nothing to put back.
    Dropped,
    /// Steam is not in the device's account, but the note stays: it may still close, sign in, or
    /// start in that account next time.
    Later,
}

/// Whether someone at the PC uses Steam: one of its windows is open and the PC was touched within
/// [`PRESENT`]. `stream_ended` is how long ago the last stream ended, whose input reaches Windows
/// as if it came from the desk: only input after it counts.
pub fn person_uses_steam(
    window_open: bool,
    last_input: Option<Duration>,
    stream_ended: Option<Duration>,
) -> bool {
    // Windows not saying when the PC was last touched counts as someone being there.
    let last_input = last_input.unwrap_or_default();
    window_open && last_input < PRESENT && stream_ended.is_none_or(|ended| last_input < ended)
}

/// Whether what Steam does right now forbids closing it.
fn busy(look: &Look) -> Option<Refusal> {
    if look.client == Client::Closed {
        None
    } else if look.game == Some(true) {
        Some(Refusal::GameRuns)
    } else if look.game.is_none() {
        // Not knowing is no reason to close anything.
        Some(Refusal::GameUnknown)
    } else if look.download {
        Some(Refusal::Downloading)
    } else if look.person {
        Some(Refusal::InUse)
    } else {
        None
    }
}

/// Looks until `done` says so, at most `limit` long.
fn until(pc: &mut impl Pc, limit: Duration, done: impl Fn(&Look) -> bool) -> Result<Look, Look> {
    let end = pc.clock().saturating_add(limit);
    until_at(pc, end, done)
}

fn until_at(pc: &mut impl Pc, end: Duration, done: impl Fn(&Look) -> bool) -> Result<Look, Look> {
    loop {
        let look = pc.look();
        if done(&look) {
            return Ok(look);
        }
        if pc.clock() >= end || !pc.wait() {
            return Err(look);
        }
    }
}

fn find(list: &[Account], id: u64) -> Option<&Account> {
    list.iter().find(|account| account.id == id)
}

fn read(pc: &mut impl Pc) -> Result<Vec<Account>, Refusal> {
    let text = pc.list().ok_or(Refusal::ListUnreadable)?;
    accounts(&text).map_err(|Damaged| Refusal::ListUnreadable)
}

/// What a launch does about its account: `wanted`, or none for a device without one. `stands` is
/// the note of a change that was not put back, whether the owner wants that after a stream or not.
/// An error refuses the launch: Steam is in the account of another device, or would sign in to it.
/// The note stays for a later try.
pub fn for_launch(
    pc: &mut impl Pc,
    wanted: Option<u64>,
    stands: Option<Note>,
) -> Result<Launch, Refusal> {
    let end = pc.clock().saturating_add(LAUNCH);
    let user = pc.user();
    // Another Windows user's Steam is another one.
    let mut stands = stands.filter(|note| Some(&note.user) == user.as_ref());
    let why = match (wanted, user) {
        (Some(_), None) => Some(Refusal::ListUnreadable),
        (Some(wanted), Some(user)) => match play_as(pc, wanted, &user, &mut stands) {
            Ok(ready) => return Ok(Launch::Ready(ready)),
            Err(why) => Some(why),
        },
        (None, _) => None,
    };
    let Some(note) = stands else {
        // Steam was not touched, and nobody's change stands.
        return Ok(why.map_or(Launch::Ready(Ready::Already), Launch::Kept));
    };
    // One that does not close was waited for just now.
    let patience = if why == Some(Refusal::StaysOpen) {
        Duration::ZERO
    } else {
        CLOSES
    };
    let mut returned = back_by(pc, &note, end, patience);
    if returned == Ok(Returned::Started)
        && let Err(why) = confirm(pc, &note, end)
    {
        returned = Err(why);
    }
    if opens(pc, &note, wanted) {
        return Err(returned.err().unwrap_or(Refusal::OtherAccount));
    }
    Ok(match (why, returned) {
        (Some(why), _) => Launch::Kept(why),
        (None, Ok(Returned::Done | Returned::Started)) => Launch::Ready(Ready::Changed),
        (None, _) => Launch::Ready(Ready::Already),
    })
}

/// The accounts in `note` of other devices than the one with `wanted`.
fn others(note: &Note, wanted: Option<u64>) -> Vec<u64> {
    let mut others = note.to.clone();
    others.retain(|id| Some(*id) != wanted);
    others
}

/// Whether a game that starts now opens the account of another device: Steam is in it, or would
/// sign in to it. Not knowing counts as yes.
fn opens(pc: &mut impl Pc, note: &Note, wanted: Option<u64>) -> bool {
    let others = others(note, wanted);
    if others.is_empty() {
        return false;
    }
    let look = pc.look();
    let next = chosen(pc, &others);
    match look.client {
        // One that was asked to close may do it under the game's start.
        Client::SignedIn(n) => is_in(n, &others) || (note.closing > 0 && next == Some(true)),
        Client::SignedOut | Client::Closed | Client::Starting => next != Some(false),
    }
}

fn is_in(signed_in: u32, accounts: &[u64]) -> bool {
    accounts.iter().any(|id| number(*id) == signed_in)
}

/// Whether Steam is as the changes of `note` left it: in a device's account, or about to sign in
/// to it; none when that can't be read. With `unfinished` a change that failed also left a Steam that is
/// closed or signed out, whatever is chosen, until something was put back.
fn left(pc: &mut impl Pc, look: &Look, note: &Note, unfinished: bool) -> Option<bool> {
    match look.client {
        Client::SignedIn(n) => Some(is_in(n, &note.to)),
        Client::SignedOut | Client::Closed if unfinished && note.failed && note.returned == 0 => {
            Some(true)
        }
        // With its window up it may sign in a moment later. Who signed out on purpose is no longer
        // chosen.
        Client::SignedOut | Client::Closed | Client::Starting => chosen(pc, &note.to),
    }
}

/// Steam once it is up. One that is found starting shows its window some seconds before it signs
/// in, which is waited for too. One that shows it already is waited for only when it `signs_in`.
fn settled(pc: &mut impl Pc, end: Duration, signs_in: bool) -> Result<Look, Refusal> {
    let look = pc.look();
    let limit = match look.client {
        Client::Starting => SETTLE,
        Client::SignedOut if signs_in => WINDOW,
        _ => return Ok(look),
    };
    let up = |look: &Look| matches!(look.client, Client::SignedIn(_) | Client::Closed);
    let end = end.min(pc.clock().saturating_add(limit));
    let look = until_at(pc, end, up).unwrap_or_else(|look| look);
    if look.client == Client::Starting {
        return Err(Refusal::Busy);
    }
    Ok(look)
}

/// How long a Steam that was asked to close is waited for.
fn closes_within(look: &Look) -> Duration {
    match look.client {
        Client::SignedOut => WINDOW,
        _ => CLOSES,
    }
}

/// Waits for a Steam that was asked to close earlier. One without anybody signed in just shows its
/// sign-in window, which is not waited for.
fn asked_before(pc: &mut impl Pc, look: Look, end: Duration, patience: Duration) -> Look {
    if !matches!(look.client, Client::SignedIn(_)) {
        return look;
    }
    let closed = end.min(pc.clock().saturating_add(patience.min(CLOSES)));
    until_at(pc, closed, |look| look.client == Client::Closed).unwrap_or_else(|look| look)
}

/// Did Steam take the account back? The game's own start then also reaches a Steam that is up.
/// One that is slow keeps the note, for a later look.
fn confirm(pc: &mut impl Pc, note: &Note, end: Duration) -> Result<(), Refusal> {
    let end = end.min(pc.clock().saturating_add(SETTLE));
    let up = |look: &Look| match look.client {
        Client::SignedIn(_) => true,
        Client::SignedOut => note.before.is_none(),
        Client::Starting | Client::Closed => false,
    };
    match until_at(pc, end, up) {
        Ok(look) if matches!(look.client, Client::SignedIn(n) if is_in(n, &note.to)) => {
            Err(Refusal::OtherAccount)
        }
        Ok(_) => {
            pc.note(None);
            Ok(())
        }
        Err(_) => Ok(()),
    }
}

/// Makes `wanted` the account Steam is signed in with. `stands` is the note of a change that was
/// not put back yet, whose account from before stays the one to return to and whose other accounts
/// Steam may still sign in to. It becomes the note of this change once that begins, for the caller
/// to put back after an error.
fn play_as(
    pc: &mut impl Pc,
    wanted: u64,
    user: &str,
    stands: &mut Option<Note>,
) -> Result<Ready, Refusal> {
    let began = pc.clock();
    let there = Client::SignedIn(number(wanted));
    let mut look = settled(pc, Duration::MAX, false)?;
    let closing = stands.as_ref().is_some_and(|note| note.closing > 0);
    if closing {
        look = asked_before(pc, look, Duration::MAX, CLOSES);
    }
    if look.client == there {
        match stands {
            // An earlier change that seemed to fail came through after all.
            Some(note) if !closing && note.to.contains(&wanted) => {
                came_through(pc, note.clone(), wanted);
                return Ok(Ready::Already);
            }
            // It may still close, and then sign in to the account of another device.
            Some(note) if closing && chosen(pc, &others(note, Some(wanted))) == Some(true) => {}
            _ => return Ok(Ready::Already),
        }
    }
    if closing && look.client != Client::Closed {
        return Err(Refusal::StaysOpen);
    }
    let list = read(pc)?;
    let account = find(&list, wanted).ok_or(Refusal::Unknown)?.clone();
    if !account.remembered {
        return Err(Refusal::NeedsPassword);
    }
    let before = stays_possible(pc, &list, &look)?;
    look = game_ends(pc, look, Duration::MAX);
    if let Some(why) = busy(&look) {
        return Err(why);
    }
    let mut note = Note {
        user: user.to_owned(),
        before,
        to: vec![],
        ran: look.client != Client::Closed,
        failed: true,
        closing: 0,
        returned: 0,
        seen: false,
    };
    if let Some(earlier) = &*stands {
        if left(pc, &look, earlier, true) != Some(false) {
            note.before = earlier.before;
            note.ran = earlier.ran;
        }
        // Did somebody sign in to another account at the PC, the earlier change is over.
        let signed_in = matches!(look.client, Client::SignedIn(n) if !is_in(n, &earlier.to));
        if !signed_in || chosen(pc, &earlier.to) != Some(false) {
            note.to = others(earlier, Some(wanted));
        }
    }
    note.to.push(wanted);
    note.to.retain(|id| Some(*id) != note.before);
    // Written before anything changes. It says "failed" until the wanted account is signed in.
    if !pc.note(Some(&note)) {
        // Nothing changed: the earlier note, if any, still tells the truth.
        pc.note(stands.as_ref());
        return Err(Refusal::NotWritten);
    }
    let earlier = stands.replace(note.clone());
    if look.client != Client::Closed {
        let asked = pc.close();
        let within = closes_within(&look);
        if !asked || until(pc, within, |look| look.client == Client::Closed).is_err() {
            // The choice is untouched. A Steam that was asked may close later: then it is started
            // again, from this note.
            let open = Note {
                closing: CLOSING_LOOKS,
                ..note
            };
            *stands = if asked { Some(open) } else { earlier };
            pc.note(stands.as_ref());
            return Err(if asked {
                Refusal::StaysOpen
            } else {
                Refusal::NotWritten
            });
        }
    }
    set(pc, Some(&account))?;
    if !pc.start() {
        return Err(Refusal::NotWritten);
    }
    let mut signed_out_since = None;
    loop {
        let look = pc.look();
        let now = pc.clock();
        match look.client {
            client if client == there => {
                came_through(pc, note, wanted);
                return Ok(Ready::Changed);
            }
            Client::SignedIn(n) => {
                // Not the account from before either, and nobody chose it: the caller puts that
                // right as well.
                let list = read(pc).unwrap_or_default();
                let other = list
                    .iter()
                    .map(|account| account.id)
                    .find(|id| number(*id) == n && Some(*id) != note.before);
                if let Some(other) = other
                    && !note.to.contains(&other)
                    && chosen(pc, &[wanted]) == Some(true)
                {
                    note.to.push(other);
                    pc.note(Some(&note));
                    *stands = Some(note);
                }
                return Err(Refusal::OtherAccount);
            }
            Client::SignedOut => {
                let since = *signed_out_since.get_or_insert(now);
                if now.saturating_sub(since) >= SIGNS_IN {
                    return Err(Refusal::WaitsForSignIn);
                }
            }
            Client::Starting | Client::Closed => signed_out_since = None,
        }
        if now.saturating_sub(began) >= WHOLE {
            return Err(Refusal::Busy);
        }
        if !pc.wait() {
            return Err(Refusal::Stopped);
        }
    }
}

/// The account Steam is in now, or would sign in to by itself, when it can come back to it without
/// anybody typing a password; none when it signs nobody in.
fn stays_possible(pc: &mut impl Pc, list: &[Account], look: &Look) -> Result<Option<u64>, Refusal> {
    if let Client::SignedIn(n) = look.client {
        return list
            .iter()
            .find(|account| number(account.id) == n && account.remembered)
            .map(|account| Some(account.id))
            .ok_or(Refusal::NotRemembered);
    }
    // Nobody is signed out here: where Steam would ask, it asks again afterwards.
    let login = pc.choice().login;
    Ok(list
        .iter()
        .find(|account| account.login.eq_ignore_ascii_case(&login))
        .map(|account| account.id))
}

/// The account `wanted` is signed in. Is it the one from before, nothing is left to return to, but
/// for an account of another device that is still chosen.
fn came_through(pc: &mut impl Pc, note: Note, wanted: u64) {
    let mut to = others(&note, Some(wanted));
    to.retain(|id| chosen(pc, &[*id]) != Some(false));
    if note.before != Some(wanted) {
        to.push(wanted);
    }
    let note = Note {
        to,
        failed: false,
        closing: 0,
        returned: 0,
        seen: false,
        ..note
    };
    pc.note(Some(&note).filter(|note| !note.to.is_empty()));
}

/// Chooses `account`, or none, for Steam's next start, from the list as Steam left it when it
/// closed.
fn set(pc: &mut impl Pc, account: Option<&Account>) -> Result<(), Refusal> {
    let text = pc.list().ok_or(Refusal::ListUnreadable)?;
    let list = choose(&text, account.map(|account| account.id))
        .map_err(|Damaged| Refusal::ListUnreadable)?;
    let choice = Choice {
        login: account.map_or_else(String::new, |account| account.login.clone()),
    };
    // Chosen already, as after a change that could not be written: nothing to write.
    if (list == text && pc.choice() == choice) || pc.set(&choice, &list) {
        Ok(())
    } else {
        Err(Refusal::NotWritten)
    }
}

/// Waits for a game that was just closed and may still count as running.
fn game_ends(pc: &mut impl Pc, look: Look, end: Duration) -> Look {
    if look.client == Client::Closed || look.game == Some(false) {
        return look;
    }
    let ended = end.min(pc.clock().saturating_add(GAME_ENDS));
    until_at(pc, ended, |look| look.game == Some(false)).unwrap_or_else(|look| look)
}

/// Puts the account from before `note` back, without a launch waiting for it. An error leaves the
/// note, for a later try.
pub fn put_back(pc: &mut impl Pc, note: &Note) -> Result<Returned, Refusal> {
    if pc.user().as_ref() != Some(&note.user) {
        return Ok(Returned::Later);
    }
    let looks_on = note.closing > 0;
    let returned = back_by(pc, note, Duration::MAX, Duration::ZERO);
    let waits = matches!(returned, Ok(Returned::Later) | Err(Refusal::StaysOpen));
    if looks_on && waits {
        // One look less at a Steam that was asked to close. After the last one it stays open for
        // good, and is asked again only while it is in the device's account.
        let last = note.closing == 1;
        if last && !opens(pc, note, None) && chosen(pc, &note.to) == Some(false) {
            pc.note(None);
            return Ok(Returned::Dropped);
        }
        pc.note(Some(&Note {
            closing: note.closing - 1,
            ..note.clone()
        }));
    }
    returned
}

/// Whether Steam's next start would sign in to one of these accounts; none when the list can't be
/// read.
fn chosen(pc: &mut impl Pc, accounts: &[u64]) -> Option<bool> {
    let login = pc.choice().login;
    let list = read(pc).ok()?;
    Some(list.iter().any(|account| {
        accounts.contains(&account.id)
            && (account.chosen || account.login.eq_ignore_ascii_case(&login))
    }))
}

/// [`put_back`] until `end` at most. `patience` is how long a Steam that starts, whose game ends,
/// or that was asked to close before, is waited for.
fn back_by(
    pc: &mut impl Pc,
    note: &Note,
    end: Duration,
    patience: Duration,
) -> Result<Returned, Refusal> {
    let mut look = if patience > Duration::ZERO {
        // Started again a moment ago, it may still sign in to the wrong account.
        settled(pc, end, note.returned > 0 && note.before.is_some())?
    } else {
        pc.look()
    };
    if look.client == Client::Starting {
        return Err(Refusal::Busy);
    }
    if note.closing > 0 {
        look = asked_before(pc, look, end, patience);
        if look.client != Client::Closed {
            // Asked once is enough.
            return if left(pc, &look, note, false) == Some(false) {
                Ok(Returned::Later)
            } else {
                Err(Refusal::StaysOpen)
            };
        }
    }
    let ours = left(pc, &look, note, true).ok_or(Refusal::ListUnreadable)?;
    if !ours {
        return Ok(not_ours(pc, &look, note));
    }
    if patience > Duration::ZERO {
        look = game_ends(pc, look, end);
    }
    let list = read(pc)?;
    let before = match note.before {
        Some(id) => Some(find(&list, id).ok_or(Refusal::BeforeGone)?.clone()),
        None => None,
    };
    if let Some(why) = busy(&look) {
        return Err(why);
    }
    let was_open = look.client != Client::Closed;
    // Unfinished from here on, so a host that stops now starts Steam again when it is back.
    let unfinished = Note {
        failed: note.failed || was_open,
        closing: 0,
        returned: note.returned.saturating_add(u8::from(was_open)),
        ..note.clone()
    };
    if !pc.note(Some(&unfinished)) {
        return Err(Refusal::NotWritten);
    }
    if was_open {
        let asked = pc.close();
        let closed = end.min(pc.clock().saturating_add(closes_within(&look)));
        if !asked || until_at(pc, closed, |look| look.client == Client::Closed).is_err() {
            pc.note(Some(&Note {
                closing: if asked { CLOSING_LOOKS } else { 0 },
                ..unfinished
            }));
            return Err(Refusal::StaysOpen);
        }
    }
    // Where Steam signed nobody in by itself, it asks again.
    set(pc, before.as_ref())?;
    // Steam runs again where it ran before, unless the player closed it in the meantime.
    if !note.ran || !(was_open || (note.failed && !note.seen)) {
        pc.note(None);
        return Ok(Returned::Done);
    }
    // The note stays until Steam was seen in the account from before.
    pc.note(Some(&Note {
        failed: true,
        returned: unfinished.returned.max(1),
        ..unfinished
    }));
    if !pc.start() {
        return Err(Refusal::NotWritten);
    }
    Ok(Returned::Started)
}

/// Steam is not as the change of `note` left it: is there anything left to do later?
fn not_ours(pc: &mut impl Pc, look: &Look, note: &Note) -> Returned {
    let signed_in = matches!(look.client, Client::SignedIn(_));
    // As before already, or somebody else. The choice for the next start may still be the
    // device's: it is corrected once Steam is closed, which is not for this host to do.
    if signed_in && chosen(pc, &note.to) != Some(false) {
        // Looked at every minute: written once.
        if !note.seen {
            pc.note(Some(&Note {
                seen: true,
                ..note.clone()
            }));
        }
        return Returned::Later;
    }
    // Started again, it may not have signed in yet. Some looks later it asks for good.
    if look.client == Client::SignedOut
        && note.before.is_some()
        && (1..RETURNS).contains(&note.returned)
    {
        pc.note(Some(&Note {
            returned: note.returned + 1,
            ..note.clone()
        }));
        return Returned::Later;
    }
    pc.note(None);
    Returned::Dropped
}

#[cfg(test)]
mod tests;
