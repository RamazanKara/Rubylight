//! A store can launch a game through Proton, outside both its install folder and our job.
//! Match the identifiers the store gives the game, only on new processes of this login.
use crate::process::{environment, variable};
use butterpollo_session::{library::Launch, state::App, steam};

#[derive(Clone)]
pub enum Marker {
    Steam { app: u32, game: u64 },
    Heroic(String),
    Lutris(String),
    Flatpak(String),
}

impl Marker {
    pub fn of(app: &App, action: Option<&Launch>) -> Option<Self> {
        if let Some(Launch::Uri { uri }) = action
            && let Some(game) = uri.strip_prefix("heroic://launch/")
            && let Some((_, id)) = game.split_once('/')
            && !id.is_empty()
        {
            return Some(Self::Heroic(id.to_owned()));
        }
        let text = |key| app.extra.get(key).and_then(serde_json::Value::as_str);
        if action.is_some() && text("launcher-id").is_some_and(|id| id.starts_with("lutris:")) {
            let title = text("launcher-name").unwrap_or(&app.name).trim();
            return (!title.is_empty()).then(|| Self::Lutris(title.to_owned()));
        }
        // The Mac host shares this file and has no Flatpak.
        #[cfg(target_os = "linux")]
        if let Some(Launch::Program { program, arguments }) = action
            && let Some(name) = program.rsplit('/').next()
            && name == "flatpak"
        {
            let words = crate::process::words(arguments);
            let mut full = Vec::with_capacity(words.len() + 1);
            full.push(program.clone());
            full.extend(words);
            if super::store(std::path::Path::new(program), &full[1..]).is_none()
                && let Some(app_id) = super::flatpak::entry_app_id(&Default::default(), &full)
            {
                return Some(Self::Flatpak(app_id));
            }
        }
        let command = match action {
            Some(Launch::Uri { uri }) => uri,
            Some(Launch::Program { .. }) => return None,
            None => &app.cmd,
        };
        let id = steam::game_of(&serde_json::json!({ "cmd": command })).filter(|id| *id != 0)?;
        let game = if steam::command_is_shortcut(command) {
            steam::shortcut_rungameid(id)
        } else {
            u64::from(id)
        };
        Some(Self::Steam { app: id, game })
    }

    pub fn matches(&self, pid: u32) -> bool {
        if environment(pid).is_some_and(|raw| self.identifies(&raw)) {
            return true;
        }
        #[cfg(target_os = "linux")]
        if let Self::Flatpak(app_id) = self
            && let Ok(bytes) = super::bytes(
                std::path::Path::new(&format!("/proc/{pid}/root/.flatpak-info")),
                64 * 1024,
            )
        {
            return super::flatpak::parse_flatpak_info(&bytes).as_deref() == Some(app_id.as_str());
        }
        false
    }

    fn identifies(&self, raw: &[u8]) -> bool {
        let value = |name| variable(raw, name);
        match self {
            Self::Steam { app, game } => {
                value("SteamGameId").and_then(|id| id.parse().ok()) == Some(*game)
                    || ["SteamAppId", "STEAM_COMPAT_APP_ID"]
                        .iter()
                        .any(|key| value(key).and_then(|id| id.parse().ok()) == Some(*app))
            }
            Self::Heroic(id) => value("HEROIC_APP_NAME") == Some(id),
            Self::Lutris(title) => {
                value("LUTRIS_GAME_UUID").is_some_and(|id| !id.is_empty())
                    && value("GAME_NAME").map(str::trim) == Some(title)
            }
            Self::Flatpak(app_id) => value("FLATPAK_ID") == Some(app_id.as_str()),
        }
    }
}

#[test]
fn only_the_requested_game_matches_the_store_environment() {
    let mut app = App::desktop();
    app.cmd = steam::launch_command(42);
    let steam = Marker::of(&app, None).unwrap();
    assert!(steam.identifies(b"STEAM_COMPAT_APP_ID=42\0"));
    assert!(!steam.identifies(b"SteamAppId=420\0OTHER=SteamGameId=42\0"));
    let game = Marker::Lutris("Test".to_owned());
    assert!(!game.identifies(b"GAME_NAME=Test\0"));
    assert!(game.identifies(b"LUTRIS_GAME_UUID=a\0GAME_NAME=Test\0"));
    #[cfg(target_os = "linux")]
    {
        let flatpak_action = Launch::Program {
            program: "/usr/bin/flatpak".into(),
            arguments: "run --branch=stable org.example.RetroGame".into(),
        };
        let flatpak = Marker::of(&app, Some(&flatpak_action)).unwrap();
        assert!(flatpak.identifies(b"FLATPAK_ID=org.example.RetroGame\0"));
        assert!(!flatpak.identifies(b"FLATPAK_ID=org.example.OtherGame\0"));
    }
}
