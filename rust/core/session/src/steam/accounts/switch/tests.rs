//! The change against a made-up Steam with a clock of its own: every case of the plan, and that
//! no failure leaves the PC on the wrong account.
use super::super::tests::{DAD, MIA, file, row, two};
use super::*;

const TOM: u64 = MIA + 50;
const USER: &str = "S-1-5-21-1-2-3-1001";
/// Dad, Mia and Tom, all remembered.
fn three() -> String {
    file(&[
        row(MIA, "mia_login", "Mia", true, ""),
        row(DAD, "dad_login", "Dad", true, ""),
        row(TOM, "tom_login", "Tom", true, ""),
    ])
}

/// What this Steam does when it is started.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    /// Signs in to the chosen account after this many seconds. Its window is up for the last
    /// [`WINDOW_BEFORE`] of them, with nobody signed in.
    SignsIn(u64),
    /// Shows its sign-in window or account chooser and stays there.
    Asks,
    /// Updates itself and does not come up in time.
    Updates,
    /// Signs in to this account, whatever was chosen.
    Ignores(u64),
    /// Signs in to the account used last, whatever was chosen, where the host starts it. By itself
    /// it does as it is told: what happens without the host nobody here could prevent.
    LastUsed,
}

/// How many seconds Steam shows its window before it signs in.
const WINDOW_BEFORE: u64 = 5;

#[derive(Clone)]
struct Fake {
    user: Option<&'static str>,
    client: Client,
    game_until: u64,
    /// Whether it says if a game runs.
    says: bool,
    download: bool,
    person: bool,
    list: Option<String>,
    readable: bool,
    choice: Choice,
    start: Start,
    /// Seconds until a Steam asked to close is closed; none when it stays open.
    closes: Option<u64>,
    note: Option<Note>,
    writes: bool,
    stop_at: Option<u64>,
    // The clock, and what is going on.
    ms: u64,
    closing: Option<u64>,
    starting: Option<u64>,
    /// Started by itself or by a game, not by the host.
    by_itself: bool,
    last: Client,
    did: Vec<&'static str>,
}

impl Default for Fake {
    /// Dad is signed in and nobody is there.
    fn default() -> Self {
        Self {
            user: Some(USER),
            client: Client::SignedIn(number(DAD)),
            game_until: 0,
            says: true,
            download: false,
            person: false,
            list: Some(two()),
            readable: true,
            choice: Choice {
                login: "dad_login".into(),
            },
            start: Start::SignsIn(8),
            closes: Some(3),
            note: None,
            writes: true,
            stop_at: None,
            ms: 0,
            closing: None,
            starting: None,
            by_itself: false,
            last: Client::SignedIn(number(DAD)),
            did: vec![],
        }
    }
}

impl Fake {
    /// As the chosen account signs in: one that is not remembered has to type its password.
    fn chosen(&self) -> Client {
        let list = accounts(self.list.as_deref().unwrap()).unwrap();
        list.iter()
            .find(|a| a.login == self.choice.login && a.remembered)
            .map_or(Client::SignedOut, |a| Client::SignedIn(number(a.id)))
    }
    fn follow(&mut self) {
        if self.closing.is_some_and(|at| self.ms >= at) {
            self.closing = None;
            self.starting = None;
            self.client = Client::Closed;
        }
        let Some(from) = self.starting else { return };
        let running = (self.ms - from) / 1000;
        let start = match self.start {
            Start::LastUsed if self.by_itself => Start::SignsIn(8),
            start => start,
        };
        self.client = match start {
            Start::LastUsed if running >= 5 => self.last,
            Start::SignsIn(after) if running >= after => self.chosen(),
            Start::Ignores(id) if running >= 5 => Client::SignedIn(number(id)),
            Start::SignsIn(after) if running + WINDOW_BEFORE >= after => Client::SignedOut,
            Start::Ignores(_) | Start::LastUsed if running >= 2 => Client::SignedOut,
            Start::Asks if running >= 3 => Client::SignedOut,
            _ => Client::Starting,
        };
        if matches!(self.client, Client::SignedIn(_)) {
            self.starting = None;
            self.last = self.client;
        }
    }
    /// Somebody at the PC signs in to this account, which Steam then signs in to by itself.
    /// One the list has lost is in it again after its password was typed.
    fn by_hand(&mut self, id: u64) {
        let mut list = self.list.clone().unwrap();
        if find(&accounts(&list).unwrap(), id).is_none() {
            assert_eq!(id, DAD);
            let end = list.rfind('}').unwrap();
            list.insert_str(end, &row(DAD, "dad_login", "Dad", true, ""));
        }
        let known = accounts(&list).unwrap();
        self.choice.login = find(&known, id).unwrap().login.clone();
        self.list = Some(choose(&list, Some(id)).unwrap());
        self.client = Client::SignedIn(number(id));
        self.last = self.client;
        (self.starting, self.closing) = (None, None);
    }
    fn starts_by_itself(&mut self) {
        self.client = Client::Starting;
        self.starting = Some(self.ms);
        self.by_itself = true;
    }
    /// The PC restarts, and Steam with it.
    fn restarts(&mut self) {
        self.starts_by_itself();
        self.closing = None;
        self.game_until = 0;
    }
    fn closes_asked(&self) -> usize {
        self.did.iter().filter(|did| **did == "close").count()
    }
    fn signed_in(&self, id: u64) -> bool {
        self.client == Client::SignedIn(number(id))
    }
    fn untouched(&self) -> bool {
        self.did.is_empty() && self.note.is_none() && self.choice.login == "dad_login"
    }
}

impl Pc for Fake {
    fn user(&mut self) -> Option<String> {
        self.user.map(str::to_owned)
    }
    fn look(&mut self) -> Look {
        self.follow();
        Look {
            client: self.client,
            game: self.says.then_some(self.ms < self.game_until * 1000),
            download: self.download,
            person: self.person,
        }
    }
    fn list(&mut self) -> Option<String> {
        self.list.clone().filter(|_| self.readable)
    }
    fn choice(&mut self) -> Choice {
        self.choice.clone()
    }
    fn set(&mut self, choice: &Choice, list: &str) -> bool {
        self.follow();
        assert_eq!(self.client, Client::Closed, "only with Steam closed");
        if !self.writes {
            return false;
        }
        self.did.push("set");
        self.choice = choice.clone();
        self.list = Some(list.into());
        true
    }
    fn close(&mut self) -> bool {
        self.did.push("close");
        self.closing = self.closes.map(|after| self.ms + after * 1000);
        true
    }
    fn start(&mut self) -> bool {
        self.did.push("start");
        self.starting = Some(self.ms);
        self.by_itself = false;
        self.client = Client::Starting;
        true
    }
    fn note(&mut self, note: Option<&Note>) -> bool {
        self.note = note.cloned();
        true
    }
    fn wait(&mut self) -> bool {
        self.ms += STEP.as_millis() as u64;
        self.stop_at.is_none_or(|at| self.ms < at * 1000)
    }
    fn clock(&self) -> Duration {
        Duration::from_millis(self.ms)
    }
}

fn play(pc: &mut Fake, id: u64) -> Result<Ready, Refusal> {
    let mut stands = pc.note.clone();
    play_as(pc, id, USER, &mut stands)
}
/// A launch of a device with this account, or none, as the host makes it.
fn launch(pc: &mut Fake, wanted: Option<u64>) -> Result<Launch, Refusal> {
    let waits = pc.note.clone();
    let from = pc.ms;
    let result = for_launch(pc, wanted, waits);
    if result.is_err() {
        // Only for the account of another device, and never for good: signing in or closing Steam
        // at the PC helps.
        let note = pc.note.as_ref().unwrap();
        assert!(note.to.iter().any(|id| Some(*id) != wanted));
        let helps = |help: fn(&mut Fake)| {
            let mut pc = pc.clone();
            help(&mut pc);
            pc.stop_at = None;
            let waits = pc.note.clone();
            for_launch(&mut pc, None, waits).is_ok()
        };
        assert!(
            helps(|pc| pc.by_hand(DAD))
                || helps(|pc| {
                    pc.client = Client::Closed;
                    (pc.starting, pc.closing) = (None, None);
                })
        );
    }
    assert!(pc.ms - from <= 90_000, "a device gives up after 120 s");
    result
}
/// Mia's device played: Steam is hers until Dad comes back.
fn after_mia() -> Fake {
    let mut pc = Fake {
        list: Some(three()),
        ..Default::default()
    };
    assert_eq!(
        launch(&mut pc, Some(MIA)),
        Ok(Launch::Ready(Ready::Changed))
    );
    pc.did.clear();
    pc
}
fn back(pc: &mut Fake) -> Result<Returned, Refusal> {
    let note = pc.note.clone().unwrap();
    put_back(pc, &note)
}
/// A minute later Steam is up in Dad's account, and the note about it goes.
fn dad_is_back(pc: &mut Fake) {
    pc.ms += 60_000;
    pc.follow();
    assert!(pc.signed_in(DAD));
    if pc.note.is_some() {
        assert_eq!(back(pc), Ok(Returned::Dropped));
    }
    assert_eq!(pc.note, None);
}
/// The note while Mia plays in Dad's Steam.
fn mias_note() -> Note {
    Note {
        user: USER.into(),
        before: Some(DAD),
        to: vec![MIA],
        ran: true,
        failed: false,
        closing: 0,
        returned: 0,
        seen: false,
    }
}

#[test]
fn the_chosen_account_is_signed_in_before_the_game_may_start_and_dad_comes_back() {
    let mut pc = Fake::default();
    assert_eq!(play(&mut pc, MIA), Ok(Ready::Changed));
    assert!(pc.signed_in(MIA));
    assert_eq!(pc.did, ["close", "set", "start"]);
    assert_eq!(pc.note, Some(mias_note()));
    assert_eq!(back(&mut pc), Ok(Returned::Started));
    // Until Steam was seen in Dad's account nobody knows that it worked.
    assert!(pc.note.is_some());
    dad_is_back(&mut pc);
    assert_eq!(pc.list, Some(two()), "the file is what it was");
}

#[test]
fn the_right_account_restarts_nothing() {
    let mut pc = Fake::default();
    assert_eq!(play(&mut pc, DAD), Ok(Ready::Already));
    assert!(pc.untouched());
    // Also when it could not sign in again without a password.
    pc.list = Some(file(&[row(DAD, "dad_login", "Dad", false, "")]));
    assert_eq!(play(&mut pc, DAD), Ok(Ready::Already));
}

#[test]
fn steam_not_running_is_started_with_the_account_and_closed_again() {
    let mut pc = Fake {
        client: Client::Closed,
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Ok(Ready::Changed));
    assert_eq!(pc.did, ["set", "start"]);
    assert!(!pc.note.clone().unwrap().ran);
    assert_eq!(back(&mut pc), Ok(Returned::Done));
    assert_eq!(pc.client, Client::Closed, "it did not run before");
    assert_eq!(pc.choice.login, "dad_login");
}

#[test]
fn a_game_a_download_or_a_person_keeps_steam_as_it_is() {
    for (pc, why) in [
        (
            Fake {
                game_until: 9999,
                ..Default::default()
            },
            Refusal::GameRuns,
        ),
        (
            Fake {
                download: true,
                ..Default::default()
            },
            Refusal::Downloading,
        ),
        (
            Fake {
                person: true,
                ..Default::default()
            },
            Refusal::InUse,
        ),
        (
            Fake {
                says: false,
                ..Default::default()
            },
            Refusal::GameUnknown,
        ),
    ] {
        let mut pc = pc;
        assert_eq!(play(&mut pc, MIA), Err(why));
        assert!(pc.untouched() && pc.signed_in(DAD), "{why:?}");
    }
    // The game this launch replaced is just closing.
    let mut pc = Fake {
        game_until: 6,
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Ok(Ready::Changed));
}

#[test]
fn an_unknown_account_a_forgotten_password_and_a_damaged_list_change_nothing() {
    let cases = [
        (
            Some(file(&[row(DAD, "dad_login", "Dad", true, "")])),
            Refusal::Unknown,
        ),
        (
            Some(file(&[
                row(MIA, "mia_login", "Mia", false, ""),
                row(DAD, "dad_login", "Dad", true, ""),
            ])),
            Refusal::NeedsPassword,
        ),
        (Some(two()[..80].to_owned()), Refusal::ListUnreadable),
        (None, Refusal::ListUnreadable),
    ];
    for (list, why) in cases {
        let mut pc = Fake {
            list,
            ..Default::default()
        };
        assert_eq!(play(&mut pc, MIA), Err(why));
        assert!(pc.untouched() && pc.signed_in(DAD), "{why:?}");
    }
}

#[test]
fn a_slow_steam_is_waited_for() {
    let mut pc = Fake {
        start: Start::SignsIn(55),
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Ok(Ready::Changed));
    // Found starting: it may come up with the right account by itself.
    let mut pc = Fake {
        client: Client::Starting,
        starting: Some(0),
        ..Default::default()
    };
    assert_eq!(play(&mut pc, DAD), Ok(Ready::Already));
    assert!(pc.did.is_empty());
}

#[test]
fn a_steam_that_asks_ends_the_launch_and_dad_comes_back() {
    let mut pc = Fake {
        start: Start::Asks,
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Err(Refusal::WaitsForSignIn));
    assert!(pc.note.clone().unwrap().failed);
    // Someone types the password right now: not under their hands.
    pc.person = true;
    assert_eq!(back(&mut pc), Err(Refusal::InUse));
    pc.person = false;
    pc.start = Start::SignsIn(5);
    pc.starting = None;
    assert_eq!(back(&mut pc), Ok(Returned::Started));
    dad_is_back(&mut pc);
}

#[test]
fn an_updating_steam_is_left_alone_and_the_next_try_works() {
    // Already updating when the launch comes.
    let mut pc = Fake {
        client: Client::Starting,
        starting: Some(0),
        start: Start::Updates,
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Err(Refusal::Busy));
    assert!(pc.untouched());
    // Updating when it starts again.
    let mut pc = Fake {
        start: Start::Updates,
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Err(Refusal::Busy));
    assert_eq!(back(&mut pc), Err(Refusal::Busy), "the update goes on");
    pc.start = Start::SignsIn(0);
    assert_eq!(play(&mut pc, MIA), Ok(Ready::Already));
    let note = pc.note.unwrap();
    assert_eq!((note.before, note.failed), (Some(DAD), false));
}

#[test]
fn the_game_never_starts_in_another_account() {
    let ignored = || {
        let mut pc = Fake {
            start: Start::Ignores(DAD),
            ..Default::default()
        };
        assert_eq!(play(&mut pc, MIA), Err(Refusal::OtherAccount));
        pc.did.clear();
        pc
    };
    // Dad is signed in, but Mia is still chosen for the next start. That is put right once he has
    // closed Steam, which then stays closed.
    let mut pc = ignored();
    for _ in 0..3 {
        assert_eq!(back(&mut pc), Ok(Returned::Later));
        assert!(pc.did.is_empty() && pc.signed_in(DAD));
    }
    pc.client = Client::Closed;
    assert_eq!(back(&mut pc), Ok(Returned::Done));
    assert_eq!(pc.did, ["set"]);
    assert!(pc.choice.login == "dad_login" && pc.list == Some(two()) && pc.note.is_none());
    // Steam wrote it itself.
    let mut pc = ignored();
    pc.choice.login = "dad_login".into();
    pc.list = Some(two());
    assert_eq!(back(&mut pc), Ok(Returned::Dropped));
    assert!(pc.did.is_empty() && pc.note.is_none());
}

#[test]
fn a_steam_that_does_not_close_is_not_killed() {
    let mut pc = Fake {
        closes: None,
        ..Default::default()
    };
    assert_eq!(
        launch(&mut pc, Some(MIA)),
        Ok(Launch::Kept(Refusal::StaysOpen))
    );
    assert_eq!(pc.did, ["close"]);
    assert!(pc.signed_in(DAD) && pc.choice.login == "dad_login");
    // It is watched for a few minutes, and then it stays open for good.
    assert_eq!(pc.note.clone().unwrap().closing, CLOSING_LOOKS);
    for _ in 1..CLOSING_LOOKS {
        assert_eq!(back(&mut pc), Ok(Returned::Later));
    }
    assert_eq!(back(&mut pc), Ok(Returned::Dropped));
    assert!(pc.did == ["close"] && pc.note.is_none());
    // Is it Mia's, the note about her stays, and Tom does not play as her.
    let mut pc = after_mia();
    let note = pc.note.clone();
    pc.closes = None;
    assert_eq!(launch(&mut pc, Some(TOM)), Err(Refusal::StaysOpen));
    let kept = pc.note.clone().unwrap();
    assert_eq!((kept.to, kept.before), (vec![MIA, TOM], Some(DAD)));
    assert!(note.is_some() && pc.signed_in(MIA));
    // Nor is it asked for ever, or waited for by the next launch without need.
    let from = pc.ms;
    assert_eq!(launch(&mut pc, None), Err(Refusal::StaysOpen));
    assert!(pc.ms - from <= 30_000 && pc.closes_asked() == 1);
    for _ in 0..60 {
        if pc.note.clone().unwrap().due(true) {
            assert_eq!(back(&mut pc), Err(Refusal::StaysOpen));
        }
        pc.ms += 60_000;
    }
    assert_eq!(pc.closes_asked(), 1 + usize::from(RETURNS));
    assert_eq!(launch(&mut pc, None), Err(Refusal::StaysOpen));
}

#[test]
fn a_sign_in_window_that_does_not_close_is_in_nobodys_way() {
    let mut pc = Fake {
        client: Client::SignedOut,
        closes: None,
        ..Default::default()
    };
    assert_eq!(
        launch(&mut pc, Some(MIA)),
        Ok(Launch::Kept(Refusal::StaysOpen))
    );
    assert!(pc.ms <= 10_000);
    // Nothing was changed, so everybody else plays, and nobody waits again.
    let from = pc.ms;
    assert_eq!(launch(&mut pc, None), Ok(Launch::Ready(Ready::Already)));
    assert_eq!(
        launch(&mut pc, Some(MIA)),
        Ok(Launch::Kept(Refusal::StaysOpen))
    );
    assert_eq!(pc.ms, from);
    for _ in 1..CLOSING_LOOKS {
        assert_eq!(back(&mut pc), Ok(Returned::Later));
    }
    assert_eq!(back(&mut pc), Ok(Returned::Dropped));
    assert!(pc.did == ["close"] && pc.note.is_none());
}

#[test]
fn a_game_started_right_after_the_pc_boots_does_not_open_mias_saves() {
    // Mia played, and the PC was turned off before Dad was back. Steam starts with Windows.
    for after in 0..12 {
        for returns in [true, false] {
            let mut pc = after_mia();
            pc.restarts();
            pc.ms += after * 1000;
            pc.follow();
            if returns {
                // The host itself looks at that moment.
                let _ = back(&mut pc);
            }
            assert!(launch(&mut pc, None).is_ok());
            pc.ms += 60_000;
            pc.follow();
            assert!(pc.signed_in(DAD), "{after} s after the start");
        }
    }
}

#[test]
fn a_game_that_was_just_closed_is_waited_for_on_the_way_back_too() {
    let mut pc = after_mia();
    pc.game_until = pc.ms / 1000 + 6;
    assert_eq!(launch(&mut pc, None), Ok(Launch::Ready(Ready::Changed)));
    assert!(pc.signed_in(DAD));
}

#[test]
fn a_device_whose_account_is_signed_in_needs_no_list() {
    let mut pc = after_mia();
    pc.list = None;
    assert_eq!(
        launch(&mut pc, Some(MIA)),
        Ok(Launch::Ready(Ready::Already))
    );
    assert!(pc.did.is_empty() && pc.note.is_some());
}

#[test]
fn a_steam_still_closing_is_waited_for_and_then_changed() {
    // Back on the connecting screen, and the same game again.
    let mut pc = Fake {
        stop_at: Some(1),
        ..Default::default()
    };
    launch(&mut pc, Some(MIA)).unwrap();
    pc.stop_at = None;
    assert_eq!(
        launch(&mut pc, Some(MIA)),
        Ok(Launch::Ready(Ready::Changed))
    );
    assert!(pc.signed_in(MIA));
    assert_eq!(pc.did, ["close", "set", "start"]);
    // Mia's Steam uploads for longer than the way back waits, and she comes again.
    pc.did.clear();
    pc.closes = Some(40);
    assert_eq!(back(&mut pc), Err(Refusal::StaysOpen));
    assert_eq!(
        launch(&mut pc, Some(MIA)),
        Ok(Launch::Ready(Ready::Changed))
    );
    assert!(pc.signed_in(MIA));
    assert_eq!(pc.did, ["close", "start"]);
    assert_eq!(pc.note, Some(mias_note()));
}

/// Numbers that are the same in every run.
struct Dice(u64);
impl Dice {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % limit
    }
    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len() as u64) as usize]
    }
}

/// Launches of four devices, the host's own looks and everything that can happen at the PC, in any
/// order. Mia's and Tom's accounts come up only through the host: no other device's game may ever
/// run in them.
#[test]
fn in_no_order_of_events_does_a_game_open_another_devices_saves() {
    for seed in 0..3_000 {
        let mut dice = Dice(seed);
        let mut pc = Fake {
            list: Some(three()),
            ..Default::default()
        };
        let mut events = vec![];
        let returns = dice.below(3) > 0;
        for _ in 0..25 {
            let playing = pc.ms < pc.game_until * 1000;
            let event = dice.below(16);
            events.push(event);
            match event {
                0..=4 => {
                    let wanted = dice.one(&[None, Some(MIA), Some(TOM), Some(DAD)]);
                    // Now and then the player gives up.
                    let stop = pc.ms / 1000 + dice.below(60);
                    pc.stop_at = (dice.below(4) == 0).then_some(stop);
                    let result = launch(&mut pc, wanted);
                    let stopped = pc.stop_at.take().is_some_and(|at| pc.ms >= at * 1000);
                    if stopped || result.is_err() {
                        continue;
                    }
                    // The game starts, and starts Steam where that is closed.
                    pc.game_until = pc.ms / 1000 + 90 + dice.below(200);
                    for _ in 0..90 {
                        pc.follow();
                        if pc.client == Client::Closed {
                            pc.starts_by_itself();
                        }
                        pc.ms += 1000;
                    }
                    for account in [MIA, TOM] {
                        assert!(
                            wanted == Some(account) || !pc.signed_in(account),
                            "seed {seed}: {wanted:?} plays as {account} after {events:?}, {:?}",
                            pc.note
                        );
                    }
                }
                // The host looks, as long as nobody plays.
                5..=7 => {
                    if !playing && pc.note.as_ref().is_some_and(|note| note.due(returns)) {
                        let _ = back(&mut pc);
                    }
                    pc.ms += 60_000;
                }
                8 => pc.ms += dice.below(20) * 1000,
                9 => pc.game_until = 0,
                10 => pc.restarts(),
                11 if !playing => pc.by_hand(DAD),
                12 if !playing => {
                    pc.client = Client::Closed;
                    (pc.starting, pc.closing) = (None, None);
                }
                13 => pc.closes = dice.one(&[Some(3), Some(20), Some(45), Some(100), None]),
                14 if pc.starting.is_none() && pc.readable => {
                    pc.start = dice.one(&[
                        Start::SignsIn(8),
                        Start::SignsIn(8),
                        Start::SignsIn(30),
                        Start::Asks,
                        Start::Updates,
                        Start::LastUsed,
                        Start::LastUsed,
                    ]);
                }
                // A Steam that also disobeys while its list can't be read is beyond anyone.
                15 if pc.start != Start::LastUsed => {
                    pc.says = dice.below(4) > 0;
                    pc.readable = dice.below(4) > 0;
                    pc.writes = dice.below(4) > 0;
                    pc.person = dice.below(4) == 0;
                    pc.download = dice.below(4) == 0;
                }
                _ => {}
            }
            pc.follow();
        }
    }
}

#[test]
fn a_stopped_launch_and_a_refused_write_are_put_right() {
    let mut pc = Fake {
        stop_at: Some(6),
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Err(Refusal::Stopped));
    pc.stop_at = None;
    pc.starting = None;
    pc.client = Client::SignedIn(number(MIA));
    assert_eq!(back(&mut pc), Ok(Returned::Started));
    assert_eq!(pc.choice.login, "dad_login");

    let mut pc = Fake {
        writes: false,
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Err(Refusal::NotWritten));
    assert_eq!(pc.client, Client::Closed);
    // Nothing was written, so nothing has to be: Steam only runs again.
    assert_eq!(back(&mut pc), Ok(Returned::Started));
    assert_eq!(pc.did, ["close", "start"]);
}

#[test]
fn a_steam_that_closes_after_the_launch_gave_up_runs_again() {
    // The player goes back while Steam closes.
    let mut stopped = Fake {
        stop_at: Some(1),
        ..Default::default()
    };
    // Steam uploads for longer than the launch waits.
    let mut slow = Fake {
        closes: Some(100),
        ..Default::default()
    };
    for pc in [&mut stopped, &mut slow] {
        assert_eq!(launch(pc, Some(MIA)), Ok(Launch::Kept(Refusal::StaysOpen)));
        assert_eq!(pc.did, ["close"]);
        assert!(
            pc.note.clone().unwrap().due(false),
            "whatever the owner set"
        );
        pc.stop_at = None;
        // Dad's own device comes meanwhile, and finds him signed in or Steam closed.
        let slow = pc.closes == Some(100);
        let ready = if slow { Ready::Already } else { Ready::Changed };
        assert_eq!(launch(pc, Some(DAD)), Ok(Launch::Ready(ready)));
        if !slow {
            assert!(pc.signed_in(DAD) && pc.note.is_none() && pc.did == ["close", "start"]);
            continue;
        }
        pc.ms += 100_000;
        assert_eq!(back(pc), Ok(Returned::Started));
        assert_eq!(pc.did, ["close", "start"]);
        dad_is_back(pc);
    }
}

#[test]
fn the_account_from_before_the_first_change_is_the_one_that_comes_back() {
    let tom = TOM;
    let mut pc = Fake {
        list: Some(three()),
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Ok(Ready::Changed));
    assert_eq!(play(&mut pc, tom), Ok(Ready::Changed));
    let note = pc.note.clone().unwrap();
    assert_eq!((note.before, note.to), (Some(DAD), vec![tom]));
    // Dad's own device brings Dad back: nothing is left to do.
    assert_eq!(play(&mut pc, DAD), Ok(Ready::Changed));
    assert_eq!(pc.note, None);
}

#[test]
fn what_somebody_chose_meanwhile_stays() {
    let mut pc = Fake::default();
    play(&mut pc, MIA).unwrap();
    pc.client = Client::SignedIn(number(DAD));
    // Mia is still the choice for the next start: the host does not forget that.
    assert_eq!(back(&mut pc), Ok(Returned::Later));
    assert!(pc.note.clone().unwrap().seen);
    pc.by_hand(DAD);
    assert_eq!(back(&mut pc), Ok(Returned::Dropped));
    assert_eq!(pc.did.len(), 3, "no further restart");

    let mut pc = Fake::default();
    play(&mut pc, MIA).unwrap();
    pc.client = Client::Closed;
    pc.choice.login = "dad_login".into();
    pc.list = Some(two());
    assert_eq!(back(&mut pc), Ok(Returned::Dropped));

    // Mia closed Steam: Dad is chosen for its next start, and it stays closed.
    let mut pc = Fake::default();
    play(&mut pc, MIA).unwrap();
    pc.client = Client::Closed;
    assert_eq!(back(&mut pc), Ok(Returned::Done));
    assert_eq!(pc.client, Client::Closed);
    assert_eq!(pc.choice.login, "dad_login");
}

#[test]
fn coming_back_waits_for_mias_download_and_game() {
    let mut pc = Fake::default();
    play(&mut pc, MIA).unwrap();
    pc.download = true;
    assert_eq!(back(&mut pc), Err(Refusal::Downloading));
    pc.download = false;
    pc.game_until = 9999;
    assert_eq!(back(&mut pc), Err(Refusal::GameRuns));
    assert!(pc.note.is_some() && pc.signed_in(MIA));
}

#[test]
fn a_pc_that_signed_nobody_in_does_so_again() {
    let mut pc = Fake {
        client: Client::SignedOut,
        choice: Choice::default(),
        ..Default::default()
    };
    assert_eq!(play(&mut pc, MIA), Ok(Ready::Changed));
    assert_eq!(pc.note.clone().unwrap().before, None);
    assert_eq!(back(&mut pc), Ok(Returned::Started));
    assert_eq!(pc.choice.login, "");
    let list = pc.list.clone().unwrap();
    assert!(!list.contains("\"AutoLogin\"\t\t\"1\""));
    // It asks, as before, and is not restarted for that.
    pc.ms += 60_000;
    assert_eq!(back(&mut pc), Ok(Returned::Dropped));
    assert_eq!(pc.client, Client::SignedOut);
}

#[test]
fn only_input_since_the_last_stream_with_a_steam_window_open_is_a_person() {
    let s = Duration::from_secs;
    assert!(person_uses_steam(true, Some(s(10)), None));
    assert!(!person_uses_steam(false, Some(s(10)), None), "no window");
    assert!(!person_uses_steam(true, Some(s(600)), None), "nobody there");
    assert!(
        !person_uses_steam(true, Some(s(10)), Some(s(5))),
        "the stream's own input"
    );
    assert!(person_uses_steam(true, Some(s(10)), Some(s(60))));
    assert!(
        person_uses_steam(true, None, None),
        "unknown counts as there"
    );
}

#[test]
fn the_note_and_the_refusals_name_nobody() {
    let note = mias_note();
    let text = serde_json::to_string(&note).unwrap();
    assert_eq!(serde_json::from_str::<Note>(&text).unwrap(), note);
    assert!(!text.contains("login"));
    let texts: std::collections::BTreeSet<String> = Refusal::ALL
        .iter()
        .map(|why| why.kept())
        .chain(Refusal::ALL.iter().map(|why| {
            let text = why.blocked();
            assert!(text.contains("goes first"));
            assert!(text.contains("ry again"), "what to do: {text}");
            text
        }))
        .collect();
    for text in &texts {
        // As the launch reply takes it: a longer one would be dropped.
        assert_eq!(crate::launch_warning::message(text).as_ref(), Some(text));
    }
}

#[test]
fn every_doubt_keeps_steam_and_the_game_starts_as_before() {
    let forgotten = file(&[
        row(MIA, "mia_login", "Mia", false, ""),
        row(DAD, "dad_login", "Dad", true, ""),
    ]);
    /// Puts the PC in doubt; the text is a list in which nobody is remembered.
    type Doubt = fn(&mut Fake, String);
    let untouched: [(Doubt, Refusal); 10] = [
        (|pc, _| pc.user = None, Refusal::ListUnreadable),
        (|pc, _| pc.says = false, Refusal::GameUnknown),
        // Dad would have to type his password and a code to come back.
        (
            |pc, _| {
                pc.list = Some(file(&[
                    row(MIA, "mia_login", "Mia", true, ""),
                    row(DAD, "dad_login", "Dad", false, ""),
                ]));
            },
            Refusal::NotRemembered,
        ),
        (
            |pc, _| pc.list = Some(file(&[row(MIA, "mia_login", "Mia", true, "")])),
            Refusal::NotRemembered,
        ),
        (|pc, _| pc.game_until = 9999, Refusal::GameRuns),
        (|pc, _| pc.download = true, Refusal::Downloading),
        (|pc, _| pc.person = true, Refusal::InUse),
        (|pc, _| pc.list = None, Refusal::ListUnreadable),
        (|pc, list| pc.list = Some(list), Refusal::NeedsPassword),
        (
            |pc, _| pc.list = Some(file(&[row(DAD, "dad_login", "Dad", true, "")])),
            Refusal::Unknown,
        ),
    ];
    for (doubt, why) in untouched {
        let mut pc = Fake::default();
        doubt(&mut pc, forgotten.clone());
        assert_eq!(launch(&mut pc, Some(MIA)), Ok(Launch::Kept(why)));
        assert!(pc.untouched() && pc.signed_in(DAD), "{why:?}");
    }
    // Steam was closed already: Dad is back before the game starts.
    type Trouble = fn(&mut Fake);
    let changed: [(Trouble, Refusal); 3] = [
        (|pc| pc.start = Start::Asks, Refusal::WaitsForSignIn),
        (|pc| pc.start = Start::Ignores(DAD), Refusal::OtherAccount),
        (|pc| pc.writes = false, Refusal::NotWritten),
    ];
    for (doubt, why) in changed {
        let mut pc = Fake::default();
        doubt(&mut pc);
        assert_eq!(launch(&mut pc, Some(MIA)), Ok(Launch::Kept(why)));
        // Nothing is left to do but to see Dad signed in, and to choose him where he is not.
        let note = pc.note.clone();
        match why {
            Refusal::NotWritten => assert_eq!(note, None),
            Refusal::WaitsForSignIn => assert_eq!(note.unwrap().returned, 1),
            _ => assert!(note.unwrap().seen),
        }
        assert!(pc.client != Client::Closed && !pc.signed_in(MIA), "{why:?}");
        // Dad signed in by himself where the choice was ignored; his own Steam keeps it.
        if why != Refusal::OtherAccount {
            assert!(pc.choice.login == "dad_login" && pc.list == Some(two()));
        }
    }
}

#[test]
fn a_game_never_starts_in_the_account_of_another_device() {
    // Mia's game still runs, so Dad can't come back.
    for wanted in [Some(TOM), None] {
        let mut pc = after_mia();
        pc.game_until = 9999;
        assert_eq!(launch(&mut pc, wanted), Err(Refusal::GameRuns));
        assert!(pc.did.is_empty() && pc.signed_in(MIA) && pc.note.is_some());
    }
    // Tom can't sign in: Dad's Steam runs his game, not Mia's.
    let mut pc = after_mia();
    pc.list = Some(file(&[
        row(MIA, "mia_login", "Mia", true, ""),
        row(DAD, "dad_login", "Dad", true, ""),
        row(TOM, "tom_login", "Tom", false, ""),
    ]));
    assert_eq!(
        launch(&mut pc, Some(TOM)),
        Ok(Launch::Kept(Refusal::NeedsPassword))
    );
    assert!(pc.signed_in(DAD) && pc.note.is_none());
    // A device without an account gets Dad's too.
    let mut pc = after_mia();
    assert_eq!(launch(&mut pc, None), Ok(Launch::Ready(Ready::Changed)));
    assert!(pc.signed_in(DAD) && pc.note.is_none());
    // Steam signs Mia in whatever is chosen: refused, and tried again later.
    for wanted in [Some(TOM), None] {
        let mut pc = after_mia();
        pc.start = Start::Ignores(MIA);
        assert_eq!(launch(&mut pc, wanted), Err(Refusal::OtherAccount));
        let note = pc.note.clone().unwrap();
        assert!(note.before == Some(DAD) && note.to[0] == MIA && note.failed);
    }
    // It updates itself with Mia's account chosen: it will be hers, and nobody else's.
    let mut pc = Fake {
        start: Start::Updates,
        ..Default::default()
    };
    assert_eq!(launch(&mut pc, Some(MIA)), Ok(Launch::Kept(Refusal::Busy)));
    assert!(pc.note.clone().unwrap().failed);
    assert_eq!(launch(&mut pc, None), Err(Refusal::Busy));
}

#[test]
fn a_launch_without_an_account_and_without_a_note_never_looks_at_steam() {
    let mut pc = Fake::default();
    assert_eq!(launch(&mut pc, None), Ok(Launch::Ready(Ready::Already)));
    assert!(pc.untouched() && pc.ms == 0);
}

#[test]
fn an_account_the_owner_removed_lets_nobody_play_as_mia() {
    let mut pc = after_mia();
    pc.list = Some(file(&[
        row(MIA, "mia_login", "Mia", true, ""),
        row(TOM, "tom_login", "Tom", true, ""),
    ]));
    assert_eq!(launch(&mut pc, None), Err(Refusal::BeforeGone));
    assert!(pc.did.is_empty() && pc.signed_in(MIA) && pc.note.is_some());
    // Her own device and one with an account in the list go on.
    assert_eq!(
        launch(&mut pc, Some(MIA)),
        Ok(Launch::Ready(Ready::Already))
    );
    assert_eq!(
        launch(&mut pc, Some(TOM)),
        Ok(Launch::Ready(Ready::Changed))
    );
    // As does everyone once somebody has signed in to another account at the PC.
    pc.client = Client::SignedIn(number(TOM + 1));
    assert_eq!(launch(&mut pc, None), Ok(Launch::Ready(Ready::Already)));
    // Dad signed in at the PC while the list can't be read: he plays, and the note waits.
    let mut pc = after_mia();
    pc.client = Client::SignedIn(number(DAD));
    pc.list = None;
    assert_eq!(launch(&mut pc, None), Ok(Launch::Ready(Ready::Already)));
    assert!(pc.did.is_empty() && pc.note.is_some());
}

#[test]
fn another_windows_users_steam_is_not_touched_for_a_change_of_this_one() {
    let mut pc = after_mia();
    let note = pc.note.clone();
    // Someone else signs in to Windows, with a Steam account of their own.
    pc.user = Some("S-1-5-21-1-2-3-1002");
    pc.client = Client::SignedIn(number(TOM));
    pc.choice.login = "tom_login".into();
    assert_eq!(back(&mut pc), Ok(Returned::Later));
    assert_eq!(launch(&mut pc, None), Ok(Launch::Ready(Ready::Already)));
    assert_eq!(
        launch(&mut pc, Some(TOM)),
        Ok(Launch::Ready(Ready::Already))
    );
    assert!(pc.did.is_empty() && pc.choice.login == "tom_login" && pc.note == note);
    // Back with the first one, Mia's change is put right.
    pc.user = Some(USER);
    pc.client = Client::SignedIn(number(MIA));
    assert_eq!(launch(&mut pc, None), Ok(Launch::Ready(Ready::Changed)));
    dad_is_back(&mut pc);
}

#[test]
fn a_steam_that_takes_no_other_account_is_not_restarted_for_ever() {
    let mut pc = after_mia();
    pc.start = Start::Ignores(MIA);
    for returned in 1..=RETURNS {
        assert!(pc.note.clone().unwrap().due(true));
        assert_eq!(back(&mut pc), Ok(Returned::Started));
        pc.ms += 60_000;
        pc.follow();
        assert_eq!(pc.note.clone().unwrap().returned, returned);
    }
    assert!(!pc.note.clone().unwrap().due(true));
    // The host still knows whose account it is.
    assert_eq!(launch(&mut pc, None), Err(Refusal::OtherAccount));
}

#[test]
fn a_finished_change_goes_back_by_itself_only_when_the_owner_wants_it() {
    let note = mias_note();
    assert!(note.due(true) && !note.due(false));
    let failed = Note {
        failed: true,
        ..note
    };
    assert!(failed.due(true) && failed.due(false));
    // One that was asked to close is looked at in any case.
    let closing = Note {
        closing: 1,
        returned: RETURNS,
        ..failed.clone()
    };
    assert!(closing.due(false));
    let given_up = Note {
        returned: RETURNS,
        ..failed
    };
    assert!(!given_up.due(true));
}
