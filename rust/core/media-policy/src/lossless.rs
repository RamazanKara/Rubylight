//! Lossless Scaling for an app, as Vibepollo configures it: the app's
//! `lossless-scaling-*` fields become a Lossless Scaling game profile, and
//! frame generation lowers the stream's frame limit.
use butterpollo_config::config::Config;
use serde_json::Value;

/// The profile values written into Lossless Scaling's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub capture_api: Option<&'static str>,
    pub queue_target: Option<i64>,
    pub hdr: Option<bool>,
    /// `LSFG3` with frame generation, otherwise `Off`.
    pub frame_generation: &'static str,
    pub lsfg3_mode: Option<&'static str>,
    pub performance_mode: bool,
    pub flow_scale: i64,
    pub target_fps: Option<f64>,
    pub scale_factor: f64,
    pub scaling_type: &'static str,
    pub sharpness: Option<i64>,
    pub ls1_sharpness: Option<i64>,
    pub anime4k_type: Option<String>,
    pub anime4k_vrs: Option<bool>,
    /// Let Lossless Scaling start scaling by itself instead of the hotkey.
    pub auto_scale: bool,
}
/// The longest launch delay, in seconds: the console's limit. An app file written by
/// hand can hold any number, and the wait is added to an instant.
const MAX_LAUNCH_DELAY: f64 = 600.;
/// Lossless Scaling for one app launch.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub profile: Profile,
    pub frame_generation: bool,
    /// The frame limit while Lossless Scaling generates frames.
    pub frame_limit: Option<u32>,
    /// Seconds to wait after the game starts.
    pub launch_delay: u64,
    pub legacy_auto_detect: bool,
}
fn flag(app: &Value, key: &str) -> Option<bool> {
    match app.get(key)? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_f64() != Some(0.)),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" | "" => Some(false),
            _ => None,
        },
        _ => None,
    }
}
fn number(app: &Value, key: &str) -> Option<f64> {
    match app.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}
fn finite_number(app: &Value, key: &str) -> Option<f64> {
    number(app, key).filter(|v| v.is_finite())
}
/// The scaling modes Lossless Scaling knows, by the names apps use.
fn scaling_type(mode: &str) -> Option<&'static str> {
    Some(match mode {
        "off" => "Off",
        "ls1" => "LS1",
        "fsr" => "FSR",
        "nis" => "NIS",
        "sgsr" => "SGSR",
        "bcas" => "BicubicCAS",
        "anime4k" => "Anime4k",
        "xbr" => "XBR",
        "sharp-bilinear" => "SharpBilinear",
        "integer" => "Integer",
        "nearest" => "Nearest",
        _ => return None,
    })
}
/// Whether the app's fields ask Lossless Scaling for generated frames.
fn generates(app: &Value) -> bool {
    let provider = |value: &str| {
        let value: String = value
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        matches!(value.as_str(), "losslessscaling" | "lossless" | "lsfg")
    };
    let text = |key: &str| app.get(key).and_then(Value::as_str);
    match text(MODE).map(|m| m.trim().to_ascii_lowercase()).as_deref() {
        Some("off" | "none" | "disabled") => false,
        Some(mode) => provider(mode),
        None => {
            flag(app, "lossless-scaling-framegen").unwrap_or(false)
                && text("frame-generation-provider").is_none_or(provider)
        }
    }
}
/// The app's Lossless Scaling settings, or `None` when it does not use
/// Lossless Scaling. `client_fps` is the stream's frame rate. Assumes SDR when
/// stream HDR state is not provided; use [`options_with_hdr`] when known.
pub fn options(app: &Value, config: &Config, client_fps: f64) -> Option<Options> {
    options_with_hdr(app, config, client_fps, false)
}
/// Like [`options`], deriving the recommended profile's `hdr` setting from the
/// actual negotiated stream HDR state instead of hardcoding `true`.
pub fn options_with_hdr(
    app: &Value,
    _config: &Config,
    client_fps: f64,
    stream_hdr: bool,
) -> Option<Options> {
    let client_fps = if client_fps.is_finite() && client_fps > 0. {
        client_fps
    } else {
        60.
    };
    let enabled = flag(app, "lossless-scaling-enabled")
        .or_else(|| flag(app, "lossless-scaling-framegen"))
        .unwrap_or(false);
    let frame_generation = generates(app);
    if !enabled && !frame_generation {
        return None;
    }
    let recommended = app
        .get("lossless-scaling-profile")
        .and_then(Value::as_str)
        .is_some_and(|p| p.eq_ignore_ascii_case("recommended"));
    let overrides = app
        .get(if recommended {
            "lossless-scaling-recommended"
        } else {
            "lossless-scaling-custom"
        })
        .cloned()
        .unwrap_or_default();
    let performance_mode = flag(&overrides, "performance-mode").unwrap_or(recommended);
    let flow_scale = finite_number(&overrides, "flow-scale")
        .map_or(50, |v| v as i64)
        .clamp(0, 100);
    let mode = overrides
        .get("scaling-type")
        .and_then(Value::as_str)
        .map(|m| m.trim().to_ascii_lowercase())
        .filter(|m| scaling_type(m).is_some())
        .unwrap_or_else(|| "off".into());
    let scale_factor = if mode == "off" {
        1.0
    } else {
        let percent = finite_number(&overrides, "resolution-scale")
            .map_or(100, |v| v as i64)
            .clamp(10, 100);
        ((100.0 / percent as f64).clamp(1.0, 10.0) * 100.0).round() / 100.0
    };
    let sharpness = matches!(mode.as_str(), "ls1" | "fsr" | "nis" | "sgsr").then(|| {
        finite_number(&overrides, "sharpening")
            .map_or(5, |v| v as i64)
            .clamp(1, 10)
    });
    let anime = mode == "anime4k";
    let target_fps = frame_generation.then(|| {
        finite_number(app, "lossless-scaling-target-fps")
            .filter(|v| *v > 0.)
            .unwrap_or(client_fps)
            .clamp(1., 480.)
    });
    let frame_limit = target_fps.map(|target| {
        finite_number(app, "lossless-scaling-rtss-limit")
            .filter(|v| *v > 0. && *v <= f64::from(u32::MAX))
            .map_or((target * 0.5).round() as u32, |v| v as u32)
            .max(1)
    });
    let legacy_auto_detect = flag(app, "lossless-scaling-legacy-auto-detect").unwrap_or(false);
    Some(Options {
        profile: Profile {
            capture_api: recommended.then_some("WGC"),
            queue_target: recommended.then_some(0),
            hdr: recommended.then_some(stream_hdr),
            frame_generation: if frame_generation { "LSFG3" } else { "Off" },
            lsfg3_mode: (recommended && frame_generation).then_some("ADAPTIVE"),
            performance_mode,
            flow_scale,
            target_fps,
            scale_factor,
            scaling_type: scaling_type(&mode).unwrap_or("Off"),
            sharpness,
            ls1_sharpness: sharpness.filter(|_| mode == "ls1"),
            anime4k_type: anime.then(|| {
                overrides
                    .get("anime4k-size")
                    .and_then(Value::as_str)
                    .unwrap_or("S")
                    .to_ascii_uppercase()
            }),
            anime4k_vrs: anime.then(|| flag(&overrides, "anime4k-vrs").unwrap_or(false)),
            auto_scale: legacy_auto_detect,
        },
        frame_generation,
        frame_limit,
        launch_delay: number(app, "lossless-scaling-launch-delay")
            .map_or(8, |v| v.clamp(0., MAX_LAUNCH_DELAY) as u64),
        legacy_auto_detect,
    })
}
/// The app field that says who generates frames.
const MODE: &str = "frame-generation-mode";
/// What the menu's switch replaced in [`MODE`], for it to bring back; empty for no value.
const REPLACED: &str = "frame-generation-mode-replaced";
/// The app field with the frame rate the game itself is held at.
const BASE: &str = "lossless-scaling-rtss-limit";
/// The app field naming the profile: `recommended`, or the user's own defaults.
const PROFILE: &str = "lossless-scaling-profile";

/// Generated frames for one game, as the stream's menu shows and chooses them. The choice is kept
/// in the fields the console edits, so both always show the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub enabled: bool,
    /// The frame rate the game itself is held at, or `None` for half the target.
    pub base_fps: Option<u32>,
}
impl Choice {
    /// What the app's fields say.
    pub fn of(app: &Value) -> Self {
        Self {
            enabled: generates(app),
            base_fps: finite_number(app, BASE)
                .filter(|v| *v >= 1. && *v <= f64::from(u32::MAX))
                .map(|v| v as u32),
        }
    }
    /// Writes the choice into the app's fields. A game that never used Lossless Scaling gets the
    /// recommended profile, the one that generates up to a target from any base rate; one set up
    /// in the console keeps its own. Off brings back what stood there before the menu's On, such
    /// as the game's own frames ([`game_generates`]).
    pub fn write(self, fields: &mut std::collections::BTreeMap<String, Value>) {
        let app = Value::Object(fields.clone().into_iter().collect());
        let used = generates(&app)
            || flag(&app, "lossless-scaling-enabled").unwrap_or(false)
            || ["lossless-scaling-custom", "lossless-scaling-recommended"]
                .iter()
                .any(|key| app[*key].as_object().is_some_and(|o| !o.is_empty()));
        let profile = app[PROFILE].as_str().is_some_and(|p| !p.trim().is_empty());
        if !profile {
            // Named also when it is the user's own: switched off and on again, the game must not
            // look as if it had never been set up.
            let profile = if used { "custom" } else { "recommended" };
            fields.insert(PROFILE.into(), profile.into());
        }
        let generated = generates(&app);
        if self.enabled {
            if !generated {
                let before = app[MODE].as_str().unwrap_or("");
                fields.insert(REPLACED.into(), before.into());
            }
            fields.insert(MODE.into(), "lossless-scaling".into());
        } else {
            // Counts only while Lossless Scaling still stands in its place: what somebody chose
            // in the console since then is newer.
            let before = fields.remove(REPLACED).filter(|_| generated);
            match before.as_ref().map(|mode| mode.as_str().unwrap_or("")) {
                Some("") => _ = fields.remove(MODE),
                Some(before) => _ = fields.insert(MODE.into(), before.into()),
                // Chosen in the console, or by an older flag that no value would leave on.
                None if generated => _ = fields.insert(MODE.into(), "none".into()),
                None => {}
            }
        }
        match self.base_fps {
            Some(fps) => fields.insert(BASE.into(), fps.into()),
            None => fields.remove(BASE),
        };
    }
}
fn by_the_game(mode: &str) -> bool {
    crate::framegen::generation_provider(mode) == "game-provided"
}
/// Whether the app's fields say that the game generates its own frames, which switching Lossless
/// Scaling on replaces.
pub fn game_generates(app: &Value) -> bool {
    let set = |key: &str| {
        app[key]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .map(by_the_game)
    };
    set(MODE)
        .or_else(|| set("frame-generation-provider"))
        .unwrap_or(false)
}
/// Lossless Scaling's hotkey (`Settings.Hotkey` and
/// `Settings.HotkeyModifierKeys`) as virtual-key codes: modifiers in press
/// order, then the key.
pub fn hotkey(key: &str, modifiers: &str) -> Option<(Vec<u16>, u16)> {
    let text = key.trim().to_ascii_uppercase();
    let code = match text.as_str() {
        single if single.len() == 1 && single.as_bytes()[0].is_ascii_alphanumeric() => {
            u16::from(single.as_bytes()[0])
        }
        "SPACE" => 0x20,
        "TAB" => 0x09,
        "ESC" | "ESCAPE" => 0x1b,
        "ENTER" | "RETURN" => 0x0d,
        "BACK" | "BACKSPACE" => 0x08,
        "INSERT" => 0x2d,
        "DELETE" => 0x2e,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" | "PGUP" => 0x21,
        "PAGEDOWN" | "PGDN" => 0x22,
        "UP" => 0x26,
        "DOWN" => 0x28,
        "LEFT" => 0x25,
        "RIGHT" => 0x27,
        other => {
            if let Some(n) = other
                .strip_prefix('F')
                .and_then(|n| n.parse::<u16>().ok())
                .filter(|n| (1..=24).contains(n))
            {
                0x70 + n - 1
            } else {
                let digit = other
                    .strip_prefix("NUMPAD")
                    .and_then(|d| d.parse::<u16>().ok())
                    .filter(|d| *d <= 9 && other.len() == 7)?;
                0x60 + digit
            }
        }
    };
    let words: Vec<String> = modifiers
        .split(|c: char| c.is_whitespace() || matches!(c, '+' | ',' | ';' | '|'))
        .map(str::to_ascii_lowercase)
        .collect();
    let held = |names: &[&str]| words.iter().any(|w| names.contains(&w.as_str()));
    let order = [
        (&["control", "ctrl"][..], 0x11),
        (&["alt", "menu"][..], 0x12),
        (&["shift"][..], 0x10),
        (&["win", "windows", "logo"][..], 0x5b),
    ];
    Some((
        order
            .iter()
            .filter(|(names, _)| held(names))
            .map(|(_, vk)| *vk)
            .collect(),
        code,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn app_fields_become_a_profile_like_vibepollo() {
        let config = Config::default();
        assert_eq!(options(&json!({"name": "Game"}), &config, 60.), None);
        let fg = options(&json!({"frame-generation-mode": "lossless-scaling", "lossless-scaling-profile": "recommended"}), &config, 120.).unwrap();
        assert!(fg.frame_generation);
        assert_eq!(fg.profile.frame_generation, "LSFG3");
        assert_eq!(fg.profile.lsfg3_mode, Some("ADAPTIVE"));
        assert_eq!(fg.profile.capture_api, Some("WGC"));
        assert!(fg.profile.performance_mode);
        assert_eq!(fg.profile.target_fps, Some(120.));
        assert_eq!(fg.frame_limit, Some(60));
        assert_eq!(fg.launch_delay, 8);
        let scaled = options(
            &json!({"lossless-scaling-enabled": "true", "lossless-scaling-custom": {"scaling-type": "FSR", "resolution-scale": 75, "sharpening": 12}, "lossless-scaling-launch-delay": 3}),
            &config,
            60.,
        )
        .unwrap();
        assert!(!scaled.frame_generation);
        assert_eq!(scaled.frame_limit, None);
        assert_eq!(scaled.profile.frame_generation, "Off");
        assert_eq!(scaled.profile.scaling_type, "FSR");
        assert_eq!(scaled.profile.scale_factor, 1.33);
        assert_eq!(scaled.profile.sharpness, Some(10));
        assert_eq!(scaled.profile.capture_api, None);
        assert_eq!(scaled.launch_delay, 3);
        // A delay only a hand-written file holds stays one the host can wait for.
        for (written, kept) in [("1e30", 600), ("inf", 600), ("-4", 0), ("NaN", 0)] {
            let app = json!({"lossless-scaling-enabled": "true", "lossless-scaling-launch-delay": written});
            assert_eq!(
                options(&app, &config, 60.).unwrap().launch_delay,
                kept,
                "{written}"
            );
        }
        let off = options(
            &json!({"lossless-scaling-framegen": true, "frame-generation-mode": "off"}),
            &config,
            60.,
        )
        .unwrap();
        assert!(!off.frame_generation);
        let limited = options(
            &json!({"lossless-scaling-framegen": true, "lossless-scaling-rtss-limit": 45, "lossless-scaling-legacy-auto-detect": true}),
            &config,
            60.,
        )
        .unwrap();
        assert_eq!(limited.frame_limit, Some(45));
        assert!(limited.profile.auto_scale);
    }
    #[test]
    fn non_finite_numbers_and_hdr_state_are_handled_safely() {
        let config = Config::default();
        let sdr = options_with_hdr(
            &json!({"frame-generation-mode": "lossless-scaling", "lossless-scaling-profile": "recommended"}),
            &config,
            120.,
            false,
        )
        .unwrap();
        assert_eq!(sdr.profile.hdr, Some(false));

        let hdr = options_with_hdr(
            &json!({"frame-generation-mode": "lossless-scaling", "lossless-scaling-profile": "recommended"}),
            &config,
            120.,
            true,
        )
        .unwrap();
        assert_eq!(hdr.profile.hdr, Some(true));

        for bad in ["NaN", "inf", "-inf", "1e30"] {
            let app = json!({
                "lossless-scaling-framegen": true,
                "lossless-scaling-target-fps": bad,
                "lossless-scaling-rtss-limit": bad,
                "lossless-scaling-custom": {
                    "flow-scale": bad,
                    "scaling-type": "FSR",
                    "resolution-scale": bad,
                    "sharpening": bad
                }
            });
            let opts = options_with_hdr(&app, &config, 120., false).unwrap();
            if bad != "1e30" {
                assert_eq!(opts.profile.target_fps, Some(120.), "{bad}");
                assert_eq!(opts.frame_limit, Some(60), "{bad}");
                assert_eq!(opts.profile.flow_scale, 50, "{bad}");
                assert_eq!(opts.profile.scale_factor, 1.0, "{bad}");
                assert_eq!(opts.profile.sharpness, Some(5), "{bad}");
            } else {
                // Overflowing RTSS limit must not coerce to u32::MAX.
                assert_ne!(opts.frame_limit, Some(u32::MAX), "{bad}");
            }
        }
        // Non-finite client_fps falls back cleanly to 60 fps.
        let opts = options_with_hdr(
            &json!({"lossless-scaling-framegen": true}),
            &config,
            f64::NAN,
            false,
        )
        .unwrap();
        assert_eq!(opts.profile.target_fps, Some(60.));
        assert_eq!(opts.frame_limit, Some(30));
    }
    #[test]
    fn a_game_that_generates_its_own_frames_does_so_again_after_the_switch() {
        let switch = |game: &mut std::collections::BTreeMap<String, Value>, enabled| {
            let base_fps = None;
            Choice { enabled, base_fps }.write(game);
            json!(game)
        };
        let config = Config::default();
        for (own, itself) in [
            (json!({"frame-generation-mode": "game-provided"}), true),
            (
                json!({"frame-generation-provider": "game-provided", "gen1-framegen-fix": true}),
                true,
            ),
            // None is a value: it keeps the older switch beside it quiet.
            (
                json!({"frame-generation-mode": "none", "gen1-framegen-fix": true}),
                false,
            ),
            (json!({}), false),
        ] {
            let mut game: std::collections::BTreeMap<String, Value> =
                serde_json::from_value(own.clone()).unwrap();
            assert_eq!(game_generates(&json!(game)), itself, "{own}");
            assert!(!Choice::of(&json!(game)).enabled);
            // On twice: the second time must not take the first one's mode for the game's.
            for _ in 0..2 {
                let on = switch(&mut game, true);
                assert!(Choice::of(&on).enabled && !game_generates(&on), "{on}");
                assert!(options(&on, &config, 120.).unwrap().frame_generation);
            }
            let off = switch(&mut game, false);
            assert_eq!(game_generates(&off), itself, "{own}");
            assert!(!Choice::of(&off).enabled, "{off}");
            let mut left = off.as_object().unwrap().clone();
            left.remove(PROFILE);
            assert_eq!(json!(left), own, "all but the profile's name is as before");
            // Off once more, as after a start that failed.
            assert_eq!(switch(&mut game, false), off);
        }

        // Chosen in the console since: that stands, not what the switch once replaced.
        let mut game: std::collections::BTreeMap<String, Value> =
            serde_json::from_value(json!({(REPLACED): "game-provided"})).unwrap();
        for _ in 0..2 {
            assert!(!game_generates(&switch(&mut game, false)));
            switch(&mut game, true);
        }
    }
    #[test]
    fn the_menus_choice_is_kept_in_the_consoles_fields() {
        let config = Config::default();
        let fields = |app: Value| -> std::collections::BTreeMap<String, Value> {
            serde_json::from_value(app).unwrap()
        };
        let value = |fields: &std::collections::BTreeMap<String, Value>| json!(fields);
        let on = |base_fps| Choice {
            enabled: true,
            base_fps,
        };
        let off = |base_fps| Choice {
            enabled: false,
            base_fps,
        };

        // A game nobody set up: up to the target from any base rate, which only the
        // recommended profile does.
        let mut game = fields(json!({"name": "Game"}));
        assert_eq!(Choice::of(&value(&game)), off(None));
        on(Some(60)).write(&mut game);
        assert_eq!(Choice::of(&value(&game)), on(Some(60)));
        let options = options(&value(&game), &config, 165.).unwrap();
        assert_eq!(options.profile.lsfg3_mode, Some("ADAPTIVE"));
        assert_eq!(options.profile.target_fps, Some(165.));
        assert_eq!(options.frame_limit, Some(60));
        // Off keeps the rate for the next time, and automatic takes it away.
        off(Some(60)).write(&mut game);
        assert_eq!(Choice::of(&value(&game)), off(Some(60)));
        assert_eq!(super::options(&value(&game), &config, 165.), None);
        on(None).write(&mut game);
        assert!(!game.contains_key(BASE));
        assert_eq!(
            super::options(&value(&game), &config, 165.)
                .unwrap()
                .frame_limit,
            Some(83)
        );

        // Off means off for the older flag too, which would otherwise turn it on again.
        let mut older = fields(json!({"lossless-scaling-framegen": true}));
        assert_eq!(Choice::of(&value(&older)), on(None));
        off(None).write(&mut older);
        assert_eq!(Choice::of(&value(&older)), off(None));

        // What somebody set up in the console stays as it is, through off and on.
        for set_up in [
            json!({"frame-generation-mode": "lossless-scaling"}),
            json!({"lossless-scaling-enabled": true, "lossless-scaling-target-fps": 100}),
            json!({"lossless-scaling-custom": {"flow-scale": 75}}),
        ] {
            let mut own = fields(set_up.clone());
            off(None).write(&mut own);
            on(None).write(&mut own);
            let options = super::options(&value(&own), &config, 165.).unwrap();
            assert_eq!(options.profile.lsfg3_mode, None, "{set_up}");
            let target = finite_number(&set_up, "lossless-scaling-target-fps").unwrap_or(165.);
            assert_eq!(options.profile.target_fps, Some(target), "{set_up}");
            for (key, kept) in set_up.as_object().unwrap() {
                assert_eq!(&own[key], kept, "{key}");
            }
        }
    }
    #[test]
    fn hotkeys_read_like_vibepollo() {
        assert_eq!(
            hotkey("S", "Alt, Ctrl"),
            Some((vec![0x11, 0x12], u16::from(b'S')))
        );
        assert_eq!(hotkey("F12", ""), Some((vec![], 0x7b)));
        assert_eq!(
            hotkey("numpad5", "shift+win"),
            Some((vec![0x10, 0x5b], 0x65))
        );
        assert_eq!(hotkey("pause", ""), None);
    }
}
