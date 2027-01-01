//! The Windows service's duties whose code changes with the host. The
//! service (rust/service) stays the same from release to release, so it runs
//! these as short `butterpollo.exe` tasks, as SYSTEM in its own session; each
//! logs to standard error, which the service copies into service.log, and
//! answers with its exit code (the contract in rust/service/src/tasks.rs):
//!
//! - `--restore-nucleus-at-console --config-dir PROFILE`: 0 nothing failed,
//!   1 a part failed.
//! - `--virtual-display-installed`: 0 the driver is there or switched off,
//!   1 it is missing (standard output says why), 121 the handshake timed out.
//!
//! The uninstaller runs one more (rust/setup/src/uninstall.rs):
//!
//! - `--put-windows-back --config-dir PROFILE`: 0 nothing is left to put back, 1 something is, and a
//!   line `LEFT: ` on standard output names it.
use std::path::Path;

/// Log lines for the service: without a time (service.log adds its own) or
/// colour, at the level the service files them under.
fn log_to_stderr() {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .with_max_level(tracing::Level::INFO)
        .try_init();
}

/// As a host starts: what a Nucleus Co-op session left for the user at the
/// console when an earlier host stopped mid-session is put back (`restore`,
/// [`butterpollo_win_io::service::restore_nucleus_layers`], which logs what
/// failed) before a stream can start a new one, when the service runs this
/// host (`supervised`). The service asks for it again only as the user signs
/// in while a host runs, and leaves a sign-in before a host it launches to
/// that host (rust/service/src/supervisor.rs, `RestoreDue`).
pub fn restore_nucleus_at_start(
    supervised: bool,
    profile: &Path,
    restore: impl FnOnce(&Path) -> bool,
) {
    if supervised {
        restore(profile);
    }
}

/// What a Nucleus Co-op session left for the user at the console, put back
/// ([`butterpollo_win_io::service::restore_nucleus_layers`]).
pub fn restore_nucleus_exit_code(profile: &Path) -> i32 {
    log_to_stderr();
    if butterpollo_win_io::service::restore_nucleus_layers(profile) {
        0
    } else {
        1
    }
}

/// What Work changed in Windows, put back for good as Rubylight goes.
#[cfg(windows)]
pub fn put_windows_back_exit_code(profile: &Path) -> i32 {
    use butterpollo_session::workstation::windows_changes::Switch;
    log_to_stderr();
    let left = match butterpollo_stream::workstation::services::put_back_for_good(profile) {
        Ok(left) => left,
        Err(error) => {
            println!("LEFT: {error}");
            return 1;
        }
    };
    if left.is_empty() {
        return 0;
    }
    let names: Vec<_> = left
        .into_iter()
        .map(|switch| match switch {
            Switch::ChildSessions => "child sessions",
            Switch::RemoteDesktop => "Remote Desktop",
            Switch::ClipboardHistory => "clipboard history",
            Switch::ClipboardSync => "clipboard sync",
        })
        .collect();
    println!("LEFT: {}", names.join(", "));
    1
}

/// Whether the virtual display driver counts as there for the service's
/// repair watch; when it is missing, standard output says why.
pub fn virtual_display_installed_exit_code() -> i32 {
    log_to_stderr();
    // Only the Windows driver can say why it is missing; the service that asks
    // runs there alone.
    #[cfg(windows)]
    let check = butterpollo_win_display::display::installation_check();
    #[cfg(not(windows))]
    let check = if butterpollo_win_display::display::virtual_display_installed() {
        Ok(())
    } else {
        Err((false, "This system has no virtual display.".to_owned()))
    };
    match check {
        Ok(()) => 0,
        Err((silent, reason)) => {
            println!("{reason}");
            if silent { 121 } else { 1 }
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use std::path::Path;

    #[test]
    fn a_host_the_service_runs_restores_what_nucleus_left_as_it_starts() {
        let profile = Path::new(r"C:\ProgramData\Butterpollo\config");
        let mut restored = Vec::new();
        super::restore_nucleus_at_start(true, profile, |path| {
            restored.push(path.to_owned());
            false
        });
        assert_eq!(restored, [profile]);
        // A host started by hand leaves it to the service's host.
        super::restore_nucleus_at_start(false, profile, |_| unreachable!());
        // The service counts on it: a host it launches serves a sign-in that
        // came before it.
        let supervisor = include_str!("../../service/src/supervisor.rs");
        assert!(supervisor.contains("due.launched();"));
        let main = include_str!("server.rs");
        assert!(main.contains("service_tasks::restore_nucleus_at_start("));
    }

    #[test]
    fn the_service_tasks_parse_as_the_service_starts_them() {
        let parse = |args: &[&str]| crate::cli::Args::try_parse_from(args);
        let args = parse(&[
            "butterpollo",
            "--restore-nucleus-at-console",
            "--config-dir",
            r"C:\ProgramData\Butterpollo\config",
        ])
        .unwrap();
        assert!(args.restore_nucleus_at_console && !args.virtual_display_installed);
        assert!(
            parse(&["butterpollo", "--virtual-display-installed"])
                .unwrap()
                .virtual_display_installed
        );
        // The restore needs the profile.
        assert!(parse(&["butterpollo", "--restore-nucleus-at-console"]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn the_uninstallers_task_parses_and_does_nothing_without_a_note() {
        let uninstaller = include_str!("../../setup/src/uninstall.rs");
        assert!(uninstaller.contains("\"--put-windows-back\""));
        assert!(uninstaller.contains("\"LEFT: \""));
        let args = |args: &[&str]| crate::cli::Args::try_parse_from(args);
        assert!(args(&["butterpollo", "--put-windows-back"]).is_err());
        let name = format!("butterpollo-put-back-{}", uuid::Uuid::new_v4());
        let profile = std::env::temp_dir().join(name);
        let folder = profile.to_str().unwrap();
        let parsed = args(&["butterpollo", "--put-windows-back", "--config-dir", folder]).unwrap();
        assert!(parsed.put_windows_back);
        assert_eq!(super::put_windows_back_exit_code(&profile), 0);
        assert!(!profile.exists());
    }

    #[cfg(windows)]
    #[test]
    fn the_service_names_the_same_tasks_service_and_exit_codes() {
        // The service is a crate of its own, rust/service, built apart from
        // this workspace: what the two share is checked here.
        let tasks = include_str!("../../service/src/tasks.rs");
        for flag in [
            "\"--restore-nucleus-at-console\"",
            "\"--virtual-display-installed\"",
            "\"--config-dir\"",
        ] {
            assert!(tasks.contains(flag), "{flag}");
        }
        let process = include_str!("../../service/src/process.rs");
        assert!(process.contains("\"--service-stop-source\""));
        let supervisor = include_str!("../../service/src/supervisor.rs");
        assert!(supervisor.contains(&format!(
            "pub const NAME: &str = \"{}\";",
            butterpollo_win_io::service::NAME
        )));
        assert!(supervisor.contains(&format!(
            "pub const RESTART_EXIT_CODE: u32 = {};",
            butterpollo_win_io::service::RESTART_EXIT_CODE
        )));
        let main = include_str!("../../service/src/main.rs");
        assert!(main.contains("\"--display-self-test\""));
        assert!(main.contains("\"butterpollo.exe\""));
        // Update recovery stays in the service, compiled from core's file.
        assert!(main.contains("#[path = \"../../core/src/update_recovery.rs\"]"));
    }
}
