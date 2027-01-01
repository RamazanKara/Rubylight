//! The approved programs of Work, held only while a Work session needs them.
//!
//! The host opens them when a session starts and lets go when it ends, so that
//! an app can update itself while Work is closed. During a session nobody can
//! replace one: the host holds the file, and the worker opens and holds it
//! again under its own limited account. A background game's program is opened
//! once, by the order to start it, and stays open until the game ends.
//!
//! An approved Store app means the version that is installed when the session
//! starts, so its path is looked up each time.

use super::super::{
    identity::{ApprovedExecutable, FileStamp},
    refusal,
    store_apps::{self, Found},
};
use super::{LaunchTarget, Login};
use anyhow::{Result, ensure};
use butterpollo_config::config::Config;
use butterpollo_media_policy::{rtsp::Negotiated, workstation::app_video::AppVideo};
use butterpollo_session::workstation::store_app::{self, StoreProgram};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;

/// The programs a session goes on without, with the reason where it is known.
pub type LeftOut = BTreeMap<u64, Option<store_app::Refusal>>;

/// How long a session's start waits for an updater or a virus scanner to finish
/// with a program, for all of them together.
const PATIENCE: Duration = Duration::from_secs(2);

/// An executable approved by trusted local policy. No caller-supplied path,
/// command, environment or remote configuration enters the helper channel.
#[derive(Clone)]
pub struct ApprovedApplication {
    pub(super) console: Login,
    pub(super) id: u64,
    pub(super) program: Program,
    pub(super) video: AppVideo,
}

impl ApprovedApplication {
    /// `image`, the program `approved` means now, is only looked at. The next
    /// session looks `approved` up and opens its program again.
    pub fn new(
        id: u64,
        approved: &Path,
        image: &ApprovedExecutable,
        negotiated: &Negotiated,
        config: &Config,
    ) -> Result<Self> {
        ensure!(id != 0, "invalid workstation application");
        Ok(Self {
            console: LaunchTarget::owner()?.console,
            id,
            program: Program::seen(approved, image)?,
            video: AppVideo::project(negotiated, config)?,
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether it is approved as a program of a package from the Store.
    pub fn is_store_app(&self) -> bool {
        self.program
            .approved
            .to_str()
            .is_some_and(|path| StoreProgram::parse(path).is_some())
    }
}

/// One approved file: what it was at the last look, and the hold on it.
#[derive(Clone)]
pub(super) struct Program {
    pub(super) approved: PathBuf,
    seen: FileStamp,
    /// The package it is held from, for an app from the Store.
    pub(super) package: Option<StoreProgram>,
    pub(super) held: Option<ApprovedExecutable>,
}

/// What opening a program for a session found.
#[derive(Debug, PartialEq, Eq)]
enum Opened {
    AsBefore,
    /// Another file, or the same one written since the last look.
    Changed,
}

/// Why a session goes on without a program.
#[derive(Debug, Default, PartialEq, Eq)]
struct Refused {
    /// Known for a Store app.
    reason: Option<store_app::Refusal>,
    /// Windows' number.
    status: Option<i32>,
}

impl From<store_app::Refusal> for Refused {
    fn from(reason: store_app::Refusal) -> Self {
        Self {
            reason: Some(reason),
            status: None,
        }
    }
}

impl From<anyhow::Error> for Refused {
    fn from(error: anyhow::Error) -> Self {
        Self {
            reason: None,
            status: refusal::status(&error),
        }
    }
}

impl Program {
    fn seen(approved: &Path, image: &ApprovedExecutable) -> Result<Self> {
        Ok(Self {
            approved: approved.into(),
            seen: image.stamp()?,
            package: None,
            held: None,
        })
    }

    pub(super) fn same_file(&self, other: &Self) -> bool {
        self.seen.same_file(&other.seen)
    }

    /// Every check of [`ApprovedExecutable::pin`] runs again. A file that is
    /// only in use at the moment is worth waiting for until `until`.
    fn open(&mut self, until: Instant) -> std::result::Result<Opened, Refused> {
        self.held = None;
        let program = store_apps::installed_program(&self.approved).map_err(|reason| Refused {
            reason,
            status: None,
        })?;
        let image = patiently(&program, until)?;
        self.package = program.into_package();
        let seen = image.stamp()?;
        let before = std::mem::replace(&mut self.seen, seen);
        self.held = Some(image);
        Ok(if before == seen {
            Opened::AsBefore
        } else {
            Opened::Changed
        })
    }
}

/// Until when a start that begins now waits for programs that are in use.
pub fn patience_ends() -> Instant {
    Instant::now() + PATIENCE
}

/// Open a program that was just looked up, waiting until `until` for one that is only in use: an
/// updater or a virus scanner has it for a moment.
pub fn patiently(program: &Found, until: Instant) -> Result<ApprovedExecutable> {
    loop {
        match ApprovedExecutable::pin_found(program) {
            Err(error) if in_use(&error) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

fn in_use(error: &anyhow::Error) -> bool {
    refusal::status(error) == Some(ERROR_SHARING_VIOLATION.to_hresult().0)
}

/// Open every program for a new session. Returns those it goes on without.
pub(super) fn open(apps: &mut [ApprovedApplication]) -> LeftOut {
    open_programs(apps.iter_mut().map(|app| (app.id, &mut app.program)))
}

fn open_programs<'a>(programs: impl Iterator<Item = (u64, &'a mut Program)>) -> LeftOut {
    let until = patience_ends();
    let mut open: Vec<&Program> = vec![];
    let mut missing = LeftOut::new();
    for (id, program) in programs {
        let refused = match program.open(until) {
            Ok(opened) if !open.iter().any(|other| other.same_file(program)) => {
                if opened == Opened::Changed {
                    tracing::info!(
                        application = id,
                        "an approved program has changed since Work last opened it"
                    );
                }
                open.push(program);
                continue;
            }
            // Two entries that became the same file. One running copy is one entry's.
            Ok(_) => {
                program.held = None;
                Refused::default()
            }
            Err(refused) => refused,
        };
        tracing::warn!(
            application = id,
            status = refused.status,
            reason = refused.reason.map(store_app::Refusal::code),
            "Work starts without a program it can't open now"
        );
        missing.insert(id, refused.reason);
    }
    missing
}

/// Let go, so that the apps can be updated until the next session starts.
pub(super) fn release(apps: &mut [ApprovedApplication]) {
    for app in apps {
        app.program.held = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Installed, WorkerLink};
    use super::*;
    use butterpollo_session::workstation::{
        SessionIdentity,
        provider::ProviderSession,
        supervisor::{Launcher, RefusalReason, extras::Extras},
    };
    use std::fs;

    struct Folder {
        _temp: tempfile::TempDir,
        path: PathBuf,
    }

    impl Folder {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let path = fs::canonicalize(temp.path()).unwrap();
            let path = path.to_str().unwrap().trim_start_matches(r"\\?\").into();
            Self { _temp: temp, path }
        }

        /// A small file of the test's own. Nothing here is ever started.
        fn program(&self, name: &str) -> (PathBuf, Program) {
            let path = self.path.join(name);
            fs::write(&path, b"MZ old").unwrap();
            let program = Program::seen(&path, &ApprovedExecutable::pin(&path).unwrap()).unwrap();
            (path, program)
        }
    }

    fn update(path: &Path) -> std::io::Result<()> {
        let fresh = path.with_extension("new");
        fs::write(&fresh, b"MZ a newer version")?;
        fs::rename(fresh, path)
    }

    #[test]
    fn a_program_can_be_updated_except_while_a_session_holds_it() {
        let folder = Folder::new();
        let (path, mut program) = folder.program("app.exe");
        update(&path).unwrap();
        for _ in 0..2 {
            assert_eq!(
                open_programs([(7, &mut program)].into_iter()),
                LeftOut::new()
            );
            assert!(update(&path).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"MZ a newer version");
            program.held = None;
            update(&path).unwrap();
        }
    }

    /// The installed launcher with one program per file, as the host makes it.
    fn installed(programs: Vec<Program>, link: WorkerLink, needs_one: bool) -> Installed {
        let console = Login {
            session: 1,
            time: 23,
            sid: "account".into(),
            luid: 19,
        };
        let negotiated = Negotiated {
            whole_frames: true,
            ..Default::default()
        };
        let config = Config::parse("encoder = qsv").unwrap();
        let video = AppVideo::project(&negotiated, &config).unwrap();
        let apps = (7..)
            .zip(programs)
            .map(|(id, program)| ApprovedApplication {
                console: console.clone(),
                id,
                program,
                video: video.clone(),
            });
        Installed {
            apps: apps.collect(),
            link,
            extras: Extras::new(false, false, Default::default()),
            needs_one,
        }
    }

    #[test]
    fn work_holds_its_programs_from_the_start_to_the_end_of_each_session() {
        let folder = Folder::new();
        let (mail, first) = folder.program("mail.exe");
        let (notes, second) = folder.program("notes.exe");
        let link = WorkerLink::default();
        let mut work = installed(vec![first, second], link.clone(), true);
        for _ in 0..2 {
            work.open_programs().unwrap();
            assert_eq!(link.left_out(), LeftOut::new());
            assert!(update(&mail).is_err() && update(&notes).is_err());
            work.finish_applications();
            update(&mail).unwrap();
            update(&notes).unwrap();
        }

        fs::remove_file(&mail).unwrap();
        work.open_programs().unwrap();
        assert_eq!(link.left_out(), LeftOut::from([(7, None)]));
        assert!(update(&notes).is_err());
        work.finish_applications();

        // Nothing to show: refused by name, unless the whole desktop is asked for.
        fs::remove_file(&notes).unwrap();
        let refused = Err(RefusalReason::Application.into_error());
        assert_eq!(work.open_programs(), refused);
        work.needs_one = false;
        assert_eq!(work.open_programs(), Ok(()));
        assert_eq!(link.left_out(), LeftOut::from([(7, None), (8, None)]));
    }

    #[test]
    fn an_app_that_changed_during_the_check_is_not_refused_by_windows() {
        let folder = Folder::new();
        let (_, mut program) = folder.program("gone.exe");
        let gone = r"C:\Program Files\WindowsApps\Contoso.Gone_1.0.0.0_x64__8wekyb3d8bbwe\gone.exe";
        program.approved = gone.into();
        program.package = StoreProgram::parse(gone);
        let work = installed(vec![program], WorkerLink::default(), true);
        let session = ProviderSession {
            generation: 1,
            identity: SessionIdentity {
                provider: String::new(),
                session_id: 1,
                account: String::new(),
                logon_id: 1,
                desktop: String::new(),
                worker_pid: 1,
                worker_created: 1,
            },
        };
        let tried = work.link.rehearse(&session, &work.apps[0], &|| true);
        assert!(
            tried.is_err(),
            "an interrupted check cannot verify this app"
        );
    }

    #[test]
    fn a_game_keeps_the_file_its_order_opened_until_it_ends() {
        let folder = Folder::new();
        let (path, mut program) = folder.program("game.exe");
        program.held = Some(ApprovedExecutable::pin(&path).unwrap());
        let mut game = installed(vec![program], WorkerLink::default().for_game(7), true);
        game.open_programs().unwrap();
        assert!(update(&path).is_err());
        game.finish_applications();
        update(&path).unwrap();
    }

    #[test]
    fn a_program_that_is_gone_or_doubled_is_left_out_and_the_others_open() {
        let folder = Folder::new();
        let (_, mut mail) = folder.program("mail.exe");
        let (gone, mut notes) = folder.program("notes.exe");
        let (twin, mut paint) = folder.program("paint.exe");
        fs::remove_file(&gone).unwrap();
        fs::remove_file(&twin).unwrap();
        fs::hard_link(&mail.approved, &twin).unwrap();
        let mut session = || {
            let programs = [(1, &mut mail), (2, &mut notes), (3, &mut paint)];
            let missing = open_programs(programs.into_iter());
            let held = [&mail, &notes, &paint].map(|program| program.held.is_some());
            for program in [&mut mail, &mut notes, &mut paint] {
                program.held = None;
            }
            (missing, held)
        };
        assert_eq!(
            session(),
            ([(2, None), (3, None)].into(), [true, false, false])
        );
        // The update is through: the next session has it again.
        fs::write(&gone, b"MZ new").unwrap();
        fs::remove_file(&twin).unwrap();
        fs::write(&twin, b"MZ new").unwrap();
        assert_eq!(session(), (LeftOut::new(), [true; 3]));
    }

    #[test]
    fn a_changed_program_is_noticed_once_also_when_written_in_place() {
        let folder = Folder::new();
        let (path, mut program) = folder.program("app.exe");
        let mut look = || {
            let found = program.open(Instant::now()).unwrap();
            program.held = None;
            found
        };
        assert_eq!(look(), Opened::AsBefore);
        fs::write(&path, b"MZ written into the same file").unwrap();
        assert_eq!([look(), look()], [Opened::Changed, Opened::AsBefore]);
        update(&path).unwrap();
        assert_eq!([look(), look()], [Opened::Changed, Opened::AsBefore]);
    }

    #[test]
    fn a_file_in_use_is_tried_again_and_a_missing_one_is_not() {
        let folder = Folder::new();
        let (path, mut program) = folder.program("app.exe");
        let writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
        let busy = Some(ERROR_SHARING_VIOLATION.to_hresult().0);
        assert_eq!(program.open(Instant::now()).unwrap_err().status, busy);
        let updater = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(writer);
        });
        program
            .open(Instant::now() + Duration::from_secs(30))
            .unwrap();
        updater.join().unwrap();
        program.held = None;

        fs::remove_file(&path).unwrap();
        let started = Instant::now();
        let error = program.open(started + Duration::from_secs(30)).unwrap_err();
        assert!(error.status.is_some_and(|status| Some(status) != busy));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// Nobody has this package installed, whatever file was looked at before.
    #[test]
    fn a_store_app_is_looked_up_again_and_says_why_it_is_missing() {
        let folder = Folder::new();
        let (_, mut app) = folder.program("app.exe");
        app.approved =
            r"C:\Program Files\WindowsApps\Contoso.Notes_1.4.0.0_x64__8wekyb3d8bbwe\Notes.exe"
                .into();
        assert_eq!(
            open_programs([(7, &mut app)].into_iter()),
            LeftOut::from([(7, Some(store_app::Refusal::Missing))])
        );
        assert!(app.held.is_none());
    }
}
