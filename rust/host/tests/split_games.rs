//! Exercise the real two-game helper in a signed-in Windows session.
#![cfg(windows)]

use anyhow::{Context, Result, ensure};
use butterpollo_session::split_games::{Layout, Pair};
use std::{
    collections::BTreeMap,
    env, fs,
    path::Path,
    time::{Duration, Instant},
};

/// The program under test. nextest says where it is when the tests run on another PC than the one that built them.
fn program() -> std::ffi::OsString {
    std::env::var_os("NEXTEST_BIN_EXE_butterpollo")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_butterpollo").into())
}

/// The only non-ignored test in this binary. The two copies the helper
/// starts have no command-line options, just like direct game executables.
#[test]
fn game_fixture() -> Result<()> {
    if env::var_os("RUBYLIGHT_TEST_GAME_PAIR").is_none() {
        return Ok(());
    }
    let exe = env::current_exe()?;
    assert_eq!(
        exe.parent().unwrap().canonicalize()?,
        env::current_dir()?.canonicalize()?
    );
    assert_eq!(env::var("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS")?, "1");
    let ready = exe.with_extension("ready");
    fs::write(&ready, b"")?;
    let started = Instant::now();
    while ready.exists() && started.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

#[test]
#[ignore = "requires an interactive Windows session with a display"]
fn launch_pair() -> Result<()> {
    let dir = env::temp_dir()
        .canonicalize()?
        .join(format!("pair-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir)?;
    let result = check_launch(&dir);
    let cleanup = fs::remove_dir_all(&dir);
    result?;
    Ok(cleanup?)
}

fn check_launch(dir: &Path) -> Result<()> {
    let first = dir.join("Left & right.exe");
    let second = dir.join("Deuxième.exe");
    let path = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_owned();
    let pair = Pair {
        first: path(&first),
        second: path(&second),
        layout: Layout::SideBySide,
    };
    let start = || {
        butterpollo_win_io::split_games::start(
            Path::new(&program()),
            &pair,
            "",
            &BTreeMap::from([
                ("RUBYLIGHT_TEST_GAME_PAIR".into(), "1".into()),
                ("PATH".into(), env::var("PATH")?),
            ]),
            None,
        )
    };
    fs::copy(env::current_exe()?, &first)?;
    let error = start().err().context("missing second game was accepted")?;
    ensure!(error.to_string().contains("second game"), "{error:#}");
    assert!(!first.with_extension("ready").exists());

    // Both files now pass the local-file checks. The first game starts,
    // then CreateProcess rejects the second. Its sibling must be released.
    fs::write(&second, b"not a Windows executable")?;
    let error = start().err().context("invalid second game was accepted")?;
    ensure!(
        error.to_string().contains("Cannot start the second game"),
        "{error:#}"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Err(error) = fs::remove_file(&first) {
        ensure!(
            Instant::now() < deadline,
            "first game is still in use: {error}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    if first.with_extension("ready").exists() {
        fs::remove_file(first.with_extension("ready"))?;
    }
    fs::copy(env::current_exe()?, &first)?;
    fs::copy(env::current_exe()?, &second)?;
    let (job, notices) = start()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    for game in [&first, &second] {
        let marker = game.with_extension("ready");
        while !marker.exists() {
            ensure!(Instant::now() < deadline, "fixture did not start: {game:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    // Windows can put a console host in this job too. Check the actual games.
    let running = |path: &Path| job.running_image(path.file_name().unwrap().to_str().unwrap());
    assert!(running(&first)? && running(&second)?);
    assert!(job.exit_code()?.is_none());
    fs::remove_file(first.with_extension("ready"))?;
    loop {
        if let Some(text) = notices.next_message() {
            ensure!(text.contains("closed without opening"), "{text}");
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "missing window warning did not arrive"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!running(&first)? && running(&second)?);
    assert!(job.exit_code()?.is_none());
    fs::remove_file(second.with_extension("ready"))?;
    assert_eq!(job.wait(Duration::from_secs(5))?, 0);
    Ok(())
}
