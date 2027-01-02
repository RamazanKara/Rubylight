//! PlayCaddy fullscreen launcher settings and app-list reconciliation.
//!
//! When enabled on Windows and PlayCaddy is installed, Rubylight keeps a
//! `PlayCaddy (Fullscreen)` entry in the library unless the player dismissed
//! it or customized an existing PlayCaddy entry.
use crate::{library, state::App};
use butterpollo_config::config::Config;
use serde_json::{Value, json};

pub const NAME: &str = "PlayCaddy (Fullscreen)";
pub const FULLSCREEN_KEY: &str = "playcaddy:fullscreen";
pub const FIELD_FULLSCREEN: &str = "playcaddy-fullscreen";

/// PlayCaddy integration settings from the host config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
}

impl Settings {
    pub fn from_config(config: &Config) -> Self {
        Self {
            enabled: config.boolean("playcaddy_enabled", true),
        }
    }
}

/// Whether the managed `PlayCaddy (Fullscreen)` entry should be present.
pub fn wants_fullscreen(settings: &Settings, found: bool, document: &Value) -> bool {
    settings.enabled
        && found
        && !document[library::DISMISSED]
            .as_array()
            .is_some_and(|list| list.iter().any(|key| key == FULLSCREEN_KEY))
}

fn field<'a>(app: &'a Value, key: &str) -> &'a str {
    app.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn marked(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
        _ => false,
    }
}

fn equivalent(name: &str, cmd: &str, detached: Option<&Value>) -> bool {
    if [NAME, "PlayCaddy Fullscreen"]
        .iter()
        .any(|title| name.trim().eq_ignore_ascii_case(title))
    {
        return true;
    }
    command(cmd)
        || detached
            .and_then(Value::as_array)
            .is_some_and(|commands| commands.iter().filter_map(Value::as_str).any(command))
}

fn command(cmd: &str) -> bool {
    let cmd = cmd.to_ascii_lowercase();
    (cmd.contains("playcaddy.exe") && cmd.contains("--fullscreen"))
        || cmd.contains("playcaddy://fullscreen")
}

/// Whether `app` represents a PlayCaddy fullscreen entry.
pub fn is_entry(app: &Value) -> bool {
    marked(app.get(FIELD_FULLSCREEN))
        || equivalent(field(app, "name"), field(app, "cmd"), app.get("detached"))
}

// Only the exact defaults we wrote may be removed automatically.
// Any user edit (name, cover, command, working dir, overrides) belongs to the player.
fn untouched(app: &Value) -> bool {
    marked(app.get(FIELD_FULLSCREEN))
        && app["name"] == NAME
        && app.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| match key.as_str() {
                "name" | "uuid" | "id" | FIELD_FULLSCREEN => true,
                "cmd" | "working-dir" => value == "",
                "prep-cmd" => value.as_array().is_some_and(Vec::is_empty),
                "auto-detach" | "wait-all" => value == true,
                _ => false,
            })
        })
}

/// Idle check: avoids serializing apps or taking the library write lock unless
/// [`fullscreen_entry`] would actually modify the list.
pub fn fullscreen_entry_due(apps: &[App], wanted: bool) -> bool {
    let mut present = false;
    for app in apps {
        if marked(app.extra.get(FIELD_FULLSCREEN)) {
            if !wanted && serde_json::to_value(app).is_ok_and(|value| untouched(&value)) {
                return true;
            }
            present = true;
        } else if wanted && !present {
            present = equivalent(&app.name, &app.cmd, app.extra.get("detached"));
        }
    }
    wanted && !present
}

/// Adds or removes the untouched managed `PlayCaddy (Fullscreen)` entry.
pub fn fullscreen_entry(apps: &mut Vec<Value>, wanted: bool) -> bool {
    if !wanted {
        let before = apps.len();
        apps.retain(|app| !untouched(app));
        return apps.len() != before;
    }
    if apps.iter().any(is_entry) {
        return false;
    }
    let after_launcher = apps
        .iter()
        .position(|app| {
            let name = field(app, "name");
            name.eq_ignore_ascii_case("Playnite (Fullscreen)")
                || name.eq_ignore_ascii_case("Steam Big Picture")
                || name.eq_ignore_ascii_case("Big Picture")
        })
        .map_or(apps.len(), |index| index + 1);
    apps.insert(
        after_launcher,
        json!({
            "name": NAME,
            "uuid": uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_URL,
                b"rubylight:library:playcaddy:fullscreen",
            )
            .to_string(),
            FIELD_FULLSCREEN: true,
            "auto-detach": true,
            "wait-all": true,
        }),
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wants_fullscreen_follows_enabled_found_and_dismissals() {
        let on = Settings::from_config(&Config::parse("playcaddy_enabled = true").unwrap());
        let off = Settings::from_config(&Config::parse("playcaddy_enabled = false").unwrap());
        let empty = json!({});
        let dismissed = json!({ library::DISMISSED: [FULLSCREEN_KEY] });

        assert!(wants_fullscreen(&on, true, &empty));
        assert!(!wants_fullscreen(&on, false, &empty));
        assert!(!wants_fullscreen(&on, true, &dismissed));
        assert!(!wants_fullscreen(&off, true, &empty));
    }

    #[test]
    fn adds_places_after_couch_launchers_and_removes_untouched_entry() {
        let mut apps = vec![
            json!({ "name": "Desktop", "cmd": "" }),
            json!({ "name": "Steam Big Picture", "cmd": "" }),
            json!({ "name": "Cyberpunk 2077", "cmd": "game.exe" }),
        ];

        assert!(fullscreen_entry(&mut apps, true));
        assert_eq!(apps[2]["name"], NAME);
        assert_eq!(apps[2][FIELD_FULLSCREEN], true);
        assert_eq!(library::dismissal_keys(&apps[2]), [FULLSCREEN_KEY]);
        assert!(!fullscreen_entry(&mut apps, true));

        assert!(fullscreen_entry(&mut apps, false));
        assert_eq!(apps.len(), 3);
        assert!(!fullscreen_entry(&mut apps, false));
    }

    #[test]
    fn bare_playcaddy_name_is_not_treated_as_fullscreen_entry() {
        let manual = json!({ "name": "PlayCaddy", "cmd": r"C:\Apps\PlayCaddy\PlayCaddy.exe" });
        assert!(!is_entry(&manual));
        assert!(library::dismissal_keys(&manual).is_empty());
    }

    #[test]
    fn user_customizations_and_manual_entries_are_preserved() {
        let mut manual = vec![json!({
            "name": "My Couch Launcher",
            "cmd": r#""C:\Users\Player\PlayCaddy\PlayCaddy.exe" --fullscreen"#,
        })];
        assert!(is_entry(&manual[0]));
        assert!(!fullscreen_entry(&mut manual, true));
        assert!(!fullscreen_entry(&mut manual, false));
        assert_eq!(manual.len(), 1);

        let mut apps: Vec<Value> = Vec::new();
        assert!(fullscreen_entry(&mut apps, true));
        for (field, value) in [
            ("name", json!("My PlayCaddy")),
            ("image-path", json!("custom.png")),
            (
                "cmd",
                json!("PlayCaddy.exe --fullscreen --data-dir C:\\alt"),
            ),
            ("working-dir", json!("C:\\Games")),
            ("auto-detach", json!(false)),
            ("extra-flag", json!(1)),
        ] {
            let mut edited = apps.clone();
            edited[0][field] = value;
            assert!(!fullscreen_entry(&mut edited, false), "{field}");
            assert!(!fullscreen_entry(&mut edited, true), "{field}");
            assert_eq!(edited.len(), 1, "{field}");
        }
    }

    #[test]
    fn fullscreen_entry_due_matches_fullscreen_entry() {
        let mut apps: Vec<Value> = Vec::new();
        for wanted in [false, true] {
            let typed: Vec<App> = apps
                .iter()
                .map(|v| serde_json::from_value(v.clone()).unwrap())
                .collect();
            let due = fullscreen_entry_due(&typed, wanted);
            let mut copy = apps.clone();
            assert_eq!(
                due,
                fullscreen_entry(&mut copy, wanted),
                "empty wanted={wanted}"
            );
        }
        assert!(fullscreen_entry(&mut apps, true));
        for wanted in [false, true] {
            let typed: Vec<App> = apps
                .iter()
                .map(|v| serde_json::from_value(v.clone()).unwrap())
                .collect();
            let due = fullscreen_entry_due(&typed, wanted);
            let mut copy = apps.clone();
            assert_eq!(
                due,
                fullscreen_entry(&mut copy, wanted),
                "present wanted={wanted}"
            );
        }
    }
}
