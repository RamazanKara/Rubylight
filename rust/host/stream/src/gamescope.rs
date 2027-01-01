//! A headless game owns one fixed capture target, from display preparation to the end of
//! its last stream. The compositor starts with the app, after the display has been prepared.
use crate::state::Launch;
#[cfg(target_os = "linux")]
use crate::state::Shared;
#[cfg(target_os = "linux")]
use butterpollo_win_io::process::gamescope;

pub(crate) fn held(launch: &Launch) -> bool {
    #[cfg(target_os = "linux")]
    return reservation(launch).is_some();
    #[cfg(not(target_os = "linux"))]
    {
        let _ = launch;
        false
    }
}

#[cfg(target_os = "linux")]
use butterpollo_config::config::Config;
#[cfg(target_os = "linux")]
use butterpollo_session::{
    state::App,
    steam_big_picture::{OPEN_URI, command::closes},
};

#[cfg(target_os = "linux")]
fn big_picture(app: &App) -> bool {
    app.cmd.trim().is_empty()
        && app
            .extra
            .get("detached")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|commands| matches!(&commands[..], [one] if one == OPEN_URI))
}

#[cfg(target_os = "linux")]
pub fn private(app: &App, config: &Config) -> bool {
    config.gamescope() && (!app.cmd.trim().is_empty() || big_picture(app))
}

/// Materialize the choice only on the launch copy. A sync never has to rewrite games.
#[cfg(target_os = "linux")]
pub(crate) fn prepare(app: &mut App, config: &Config) {
    let enabled = private(app, config);
    if enabled && big_picture(app) {
        app.cmd = OPEN_URI.into();
        app.extra.remove("detached");
        // The private compositor owns Steam. The stock undo would open Steam on the desk.
        app.prep.retain(|p| !p.r#do.is_empty() || !closes(&p.undo));
    }
    app.extra.insert("gamescope".into(), enabled.into());
    // Never trust a similarly named field in an imported game or a launch query.
    app.extra.remove("gamescope-steam-profile");
    app.extra.remove("gamescope-provider");
    if enabled {
        let provider = config.get("gamescope_provider", "auto");
        app.extra
            .insert("gamescope-provider".into(), provider.into());
    }
    let profile = config.get("gamescope_steam_profile", "");
    if enabled && !profile.is_empty() {
        app.extra
            .insert("gamescope-steam-profile".into(), profile.into());
    }
}

/// Choose only after variable expansion and before touching Steam or any game files.
/// Imported actions take precedence over their displayed command, just as at spawn.
#[cfg(target_os = "linux")]
pub(crate) fn resolve_profile(app: &mut App) -> anyhow::Result<()> {
    use anyhow::ensure;
    if let Some(profile) = app
        .extra
        .get("gamescope-steam-profile")
        .and_then(serde_json::Value::as_str)
    {
        if !crate::process::steam_launch(app)? {
            ensure!(
                !butterpollo_session::steam::launched_through_steam(&serde_json::to_value(&*app)?),
                "Gamescope needs a direct game command"
            );
            app.extra.remove("gamescope-steam-profile");
            return Ok(());
        }
        ensure!(
            butterpollo_config::config::valid_folder_id(profile),
            "Invalid Steam profile name"
        );
        ensure!(
            !["game-files", "game-settings-files"].iter().any(|key| app
                .extra
                .get(*key)
                .and_then(serde_json::Value::as_array)
                .is_some_and(|files| !files.is_empty())),
            "Turn off desktop game file changes for a separate Steam profile"
        );
    }
    Ok(())
}

/// Validate before saving an edited entry and before preparing the stream.
/// The compositor owns the game's lifetime, including on a launcher handoff.
#[cfg(target_os = "linux")]
pub fn validate_app(app: &butterpollo_session::state::App) -> anyhow::Result<()> {
    use crate::process::app_bool;
    use anyhow::ensure;
    let controller = big_picture(app);
    ensure!(
        controller || !app.cmd.trim().is_empty(),
        "Gamescope needs a game command"
    );
    ensure!(
        !app_bool(app, "elevated", false),
        "Gamescope runs as the signed-in user"
    );
    ensure!(
        !app_bool(app, "background-stream", false),
        "Turn off background streaming to use Gamescope"
    );
    ensure!(
        controller
            || !app
                .extra
                .get("detached")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|commands| commands
                    .iter()
                    .any(|cmd| cmd.as_str().is_some_and(|line| !line.trim().is_empty()))),
        "Remove detached commands before starting a game in Gamescope"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn reservation(launch: &Launch) -> Option<&gamescope::Reservation> {
    launch.held.as_ref()?.downcast_ref()
}

#[cfg(target_os = "linux")]
pub(crate) enum Request {
    Start,
    Join(gamescope::Reservation),
}

#[cfg(target_os = "linux")]
impl Request {
    pub(crate) fn attach(self, launch: &mut Launch) -> anyhow::Result<()> {
        let reservation = match self {
            Self::Start => gamescope::reserve(launch.app_id)?,
            Self::Join(game) => {
                game.check()?;
                game
            }
        };
        launch.held = Some(std::sync::Arc::new(reservation));
        Ok(())
    }

    fn compatible(&self, launch: &Launch, old: &Launch) -> bool {
        // This device's previous stream will be superseded before display setup.
        if old.client.uuid == launch.client.uuid {
            return old.role == butterpollo_session::session::Role::Stream;
        }
        // Only peers of this very compositor can stay. Don't let a second screen
        // or a transport switch silently replace or reach a different display.
        matches!(self, Self::Join(game) if old.plain_stream()
            && !old.is_guest_room()
            && old.app_id == launch.app_id
            && old.transport == launch.transport
            && !crate::device_access::same_device(&old.client.uuid, &launch.client.uuid)
            && reservation(old).is_some_and(|other| game.same(other)))
    }
}

/// Called under the host's launch lock, before superseding a stream or closing any game.
/// Bind joins to the live process, never just the app id or a saved display name.
#[cfg(target_os = "linux")]
pub(crate) fn requested(
    h: &Shared,
    launch: &Launch,
    app: Option<&butterpollo_session::state::App>,
    coop: bool,
    resume: bool,
) -> anyhow::Result<Option<Request>> {
    use anyhow::ensure;
    use butterpollo_session::session::Transport;
    let running = gamescope::reserved();
    if !running && !app.is_some_and(|app| crate::process::app_bool(app, "gamescope", false)) {
        butterpollo_win_io::process::boot::require_desktop()?;
        return Ok(None);
    }
    ensure!(
        launch.plain_stream() && !launch.is_guest_room() && !coop,
        "Gamescope needs a separate game stream"
    );
    let request = if running {
        let current = h.current_app.lock().unwrap();
        let Some(app) = current.as_ref().filter(|app| app.id == launch.app_id) else {
            anyhow::bail!("Close the running game before starting a different session");
        };
        // The shared guest gate sets this id only after admission to this
        // generation of the owner's game. The client cannot supply it.
        let admitted = if launch.guest().is_some() {
            resume && launch.transport == Transport::GameStream
        } else {
            crate::device_access::same_device(&app.owner, &launch.client.uuid)
        };
        ensure!(admitted, "This Gamescope display belongs to another device");
        let game = app
            .child
            .as_ref()
            .and_then(|child| child.gamescope_reservation())
            .ok_or_else(|| anyhow::anyhow!("The game's display has closed"))?;
        game.check()?;
        Request::Join(game.clone())
    } else {
        ensure!(
            !resume && launch.guest().is_none(),
            "The game's display has closed"
        );
        let app = app.ok_or_else(|| anyhow::anyhow!("Gamescope needs a game command"))?;
        validate_app(app)?;
        ensure!(
            butterpollo_win_io::process::gamescope_available(app),
            "Install Gamescope to start this game"
        );
        ensure!(
            h.current_app
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(|app| app.id != launch.app_id),
            "Close this game before changing how it starts"
        );
        Request::Start
    };
    // A move already stopped the old owner. Common launch teardown waits for
    // these workers before attaching the new stream.
    let sessions = h.sessions.lock().unwrap();
    ensure!(
        sessions
            .pending
            .values()
            .all(|l| !l.live() || request.compatible(launch, l))
            && sessions
                .active
                .values()
                .all(|s| s.stopping() || request.compatible(launch, &s.launch)),
        "End other streams before opening this game's display"
    );
    Ok(Some(request))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gamescope_defaults_follow_the_game_device_and_host_without_editing_the_library() {
        let f = crate::state::test_support::Fixture::new();
        let host = Config::parse("gamescope = true\n").unwrap();
        let mut client = f.client(u32::MAX);
        let mut app = App::desktop();
        let resolve = |app: &App, client| {
            let config = crate::stream::gamescope_config(&host, client, app).unwrap();
            private(app, &config)
        };
        assert!(!resolve(&app, None));
        app.cmd = "steam://rungameid/123".into();
        assert!(resolve(&app, None));
        client
            .extra
            .insert("config_overrides".into(), json!({"gamescope": false}));
        assert!(!resolve(&app, Some(&client)));
        app.extra.insert("gamescope".into(), true.into());
        assert!(resolve(&app, Some(&client)));
        app.extra
            .insert("config-overrides".into(), json!({"gamescope": false}));
        assert!(!resolve(&app, Some(&client)));
        app.extra.remove("config-overrides");
        app.extra.insert("gamescope".into(), false.into());
        assert!(!resolve(&app, None));
    }

    #[test]
    fn gamescope_steam_profile_is_scoped_to_private_steam_and_rejects_desktop_writes() {
        let config =
            Config::parse("gamescope = true\ngamescope_steam_profile = Handheld\n").unwrap();
        let mut game = App::desktop();
        let key = "gamescope-steam-profile";
        game.extra.insert(key.into(), "FromImport".into());
        game.cmd = "game".into();
        prepare(&mut game, &config);
        resolve_profile(&mut game).unwrap();
        assert!(!game.extra.contains_key(key));
        game.cmd = "steam://rungameid/570".into();
        prepare(&mut game, &config);
        assert_eq!(game.extra[key], "Handheld");
        assert!(resolve_profile(&mut game).is_ok());
        game.extra
            .insert("game-files".into(), json!([{"path":"game.ini"}]));
        assert!(resolve_profile(&mut game).is_err());
        prepare(&mut game, &Config::default());
        assert!(!game.extra.contains_key(key));
    }

    #[test]
    fn the_chosen_gamescope_goes_with_each_private_start() {
        let mut game = App::desktop();
        let key = "gamescope-provider";
        game.cmd = "game".into();
        for (saved, sent) in [("", "auto"), ("gamescope_provider = system\n", "system")] {
            let config = Config::parse(&format!("gamescope = true\n{saved}")).unwrap();
            prepare(&mut game, &config);
            assert_eq!(game.extra[key], sent);
        }
        // Neither an import nor an earlier start decides for a game on the desktop.
        prepare(&mut game, &Config::default());
        assert!(!game.extra.contains_key(key));
    }

    #[test]
    fn gamescope_takes_over_only_the_builtin_big_picture_command_and_undo() {
        let mut app: App = serde_json::from_value(json!({
            "name":"Steam", "detached":[OPEN_URI],
            "prep-cmd":[{"undo":"setsid steam steam://close/bigpicture"},{"do":"before","undo":"after"}]
        }))
        .unwrap();
        let config = Config::parse("gamescope = true\n").unwrap();
        assert!(validate_app(&app).is_ok());
        let mut other = app.clone();
        other
            .extra
            .insert("detached".into(), json!([OPEN_URI, "another"]));
        assert!(!private(&other, &config));
        prepare(&mut app, &config);
        assert_eq!(app.cmd, OPEN_URI);
        assert!(!app.extra.contains_key("detached"));
        assert_eq!(app.prep.len(), 1);
        assert_eq!(app.prep[0].undo, "after");
    }
}
