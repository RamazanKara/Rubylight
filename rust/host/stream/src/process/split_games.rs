//! A saved pair runs as one tracked, non-elevated game. Only the host chooses the display.
use super::app_bool;
use anyhow::{Result, ensure};
use butterpollo_session::{split_games::Pair, state::App};

/// Internal launch context retained across deferred sign-in. Never taken from a request.
pub(crate) const OUTPUT: &str = "rubylightPairDisplay";

pub fn check_app(app: &App) -> Result<Option<Pair>> {
    let Some(pair) = Pair::from_app(app).map_err(anyhow::Error::msg)? else {
        return Ok(None);
    };
    ensure!(
        cfg!(windows),
        "Two games on one TV requires a Windows host."
    );
    ensure!(
        !app_bool(app, "elevated", false)
            && !app_bool(app, "background-stream", false)
            && !app_bool(app, "playnite-fullscreen", false)
            && !app_bool(app, "playcaddy-fullscreen", false)
            && !["launcher-launch", "steam-id", "playnite-id"]
                .iter()
                .any(|key| app.extra.contains_key(*key))
            && app
                .extra
                .get("detached")
                .and_then(|v| v.as_array())
                .is_none_or(Vec::is_empty),
        "Choose two direct game executables without a launcher, administrator rights or background streaming."
    );
    let values = serde_json::to_value(&app.extra)?;
    ensure!(
        !butterpollo_media_policy::lossless::Choice::of(&values).enabled
            && !butterpollo_media_policy::lossless::game_generates(&values)
            && !app_bool(app, "lossless-scaling-enabled", false)
            && !app_bool(app, "lossless-scaling-framegen", false),
        "Turn off frame generation and Lossless Scaling for the game pair."
    );
    Ok(Some(pair))
}

#[cfg(windows)]
impl super::RunningApp {
    pub(super) fn start_pair(
        &mut self,
        pair: &Pair,
        display: &str,
        sdl_gamepad: bool,
        cancel: Option<&super::CommandCancellation>,
    ) -> Result<()> {
        let (child, notices) = butterpollo_win_io::split_games::start(
            &std::env::current_exe()?,
            pair,
            display,
            &super::launch::game_environment(&self.environment, sdl_gamepad),
            cancel,
        )?;
        self.child = Some(child);
        self.pair = true;
        self.pair_notices = Some(notices);
        // The helper waits for both games. Never adopt another program, or
        // detach to a desktop if either launch fails.
        self.keep_foreign = true;
        self.auto_detach = false;
        self.wait_all = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_session::split_games::{COMMAND, KEY};
    use serde_json::json;

    #[test]
    fn only_a_direct_windows_game_pair_is_allowed() {
        let mut app = App::desktop();
        assert_eq!(check_app(&app).unwrap(), None);
        app.cmd = COMMAND.into();
        assert!(check_app(&app).is_err());
        app.extra.insert(
            KEY.into(),
            json!({
                "first": r"C:\Games\One.exe", "second": r"C:\Games\Two.exe", "layout": "top-bottom"
            }),
        );
        #[cfg(not(windows))]
        assert!(check_app(&app).is_err());
        #[cfg(windows)]
        {
            assert!(check_app(&app).unwrap().is_some());
            for (key, value) in [
                ("background-stream", json!(true)),
                ("elevated", json!(true)),
                ("steam-id", json!("123")),
                ("detached", json!(["other"])),
                ("lossless-scaling-enabled", json!(true)),
                ("frame-generation-mode", json!("lossless-scaling")),
                ("frame-generation-mode", json!("game-provided")),
            ] {
                app.extra.insert(key.into(), value);
                assert!(check_app(&app).is_err(), "{key}");
                app.extra.remove(key);
            }
        }
    }
}
