//! Which running programs are a launched game, and which of them quitting the app closes.

use super::super::*;
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
};

/// A folder of its own for the programs of one test, which end with it.
struct Folder {
    path: PathBuf,
    programs: Vec<Child>,
}
impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("rubylight-game-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self {
            path,
            programs: vec![],
        }
    }
    /// A program that runs for half a minute, copied here as `name`.
    fn program(&self, name: &str) -> PathBuf {
        let program = self.path.join(name);
        #[cfg(windows)]
        {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            let ping = std::path::Path::new(&root).join(r"System32\PING.EXE");
            std::fs::copy(ping, &program).unwrap();
        }
        // By `cp`: a copy this process wrote could still be open in a program another test
        // starts right then, and Linux refuses to run a file open for writing.
        #[cfg(target_os = "linux")]
        assert!(
            Command::new("cp")
                .args(["-L", "/bin/sleep"])
                .arg(&program)
                .status()
                .unwrap()
                .success()
        );
        program
    }
    /// Start `program` as a store does: outside everything the app owns. Its id.
    fn start(&mut self, program: &std::path::Path) -> u32 {
        let mut command = Command::new(program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.args(ARGUMENTS).creation_flags(0x0800_0000);
        }
        #[cfg(target_os = "linux")]
        command.arg("30");
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        self.programs.push(child);
        pid
    }
    /// Whether the program started first ends within `wait`.
    fn ends_within(&mut self, wait: Duration) -> bool {
        let until = std::time::Instant::now() + wait;
        while self.programs[0].try_wait().unwrap().is_none() {
            if std::time::Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        for program in &mut self.programs {
            let _ = program.kill();
            let _ = program.wait();
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
#[cfg(windows)]
const ARGUMENTS: [&str; 3] = ["-n", "30", "127.0.0.1"];

/// A game its store started after the last look is closed with the app. An app whose game
/// ended by itself closes nothing that has just started.
#[test]
fn quitting_closes_a_store_game_that_appeared_since_the_last_look() {
    for ended in [false, true] {
        let mut folder = Folder::new();
        let program = folder.program("game.exe");
        let mut app = RunningApp::with_environment(&App::desktop(), BTreeMap::new()).unwrap();
        // Nothing is asked to close here but what runs from this test's own folder.
        let pid = folder.start(&program);
        let path = butterpollo_win_io::process::image_path(pid).unwrap();
        let (own, _) = path.rsplit_once(['/', '\\']).unwrap();
        assert!(own.contains("rubylight-game-"), "{path}");
        app.track_steam(own);
        app.exit_timeout = Duration::ZERO;
        if ended {
            app.leave_foreign_running();
        }
        app.stop();
        if ended {
            assert!(!folder.ends_within(Duration::from_millis(300)));
        } else {
            assert!(folder.ends_within(Duration::from_secs(5)));
        }
    }
}

/// A ROM is installed in its emulator's folder, where other programs may live too.
#[cfg(windows)]
#[test]
fn a_rom_is_its_emulator_and_never_the_programs_beside_it() {
    use butterpollo_session::library::{Game, Launch, Selection, Source, import};
    let mut folder = Folder::new();
    let (emulator, beside) = (folder.program("emulator.exe"), folder.program("beside.exe"));
    let game = Game::new(
        Source::Rom,
        "profile:rom".into(),
        "Rom".into(),
        &folder.path,
        Some(Launch::Program {
            program: emulator.to_string_lossy().into_owned(),
            arguments: ARGUMENTS.join(" "),
        }),
    );
    let selected = Selection {
        source: Source::Rom,
        id: game.id.clone(),
    };
    let mut apps = vec![];
    import(&mut apps, &[game], &[selected]);
    let mut app: App = serde_json::from_value(apps.remove(0)).unwrap();
    let elevated = butterpollo_win_io::process::user_environment().is_err();
    app.extra.insert("elevated".into(), elevated.into());
    let mut running = RunningApp::with_environment(&app, BTreeMap::new()).unwrap();
    running.exit_timeout = Duration::ZERO;
    let other = folder.start(&beside);

    running.steam_check = std::time::Instant::now() - Duration::from_secs(2);
    let processes = session_processes().unwrap();
    assert!(processes.iter().any(|process| process.pid == other));
    let scan = running
        .unlooked(&processes)
        .read(processes, butterpollo_win_io::process::image_path);
    assert!(!running.exited(Some(&scan)).unwrap());
    let tracked = running.steam_tracked();
    assert!(!tracked.is_empty() && !tracked.contains(&other));
    let program = butterpollo_win_io::process::image_path(tracked[0]).unwrap();
    assert!(program.ends_with("emulator.exe"), "{program}");

    let emulator = tracked[0];
    running.stop();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while butterpollo_win_io::process::creation_time(emulator) != 0 {
        assert!(std::time::Instant::now() < until, "the emulator still runs");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!folder.ends_within(Duration::from_millis(300)));
}
