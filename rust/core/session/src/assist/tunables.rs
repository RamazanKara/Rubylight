//! The settings an assistant may read and propose: the ones that shape the
//! picture and its way to the device. Never permissions, encryption, ports,
//! commands, programs, folders or accounts, and none that needs a restart,
//! since a change must be undoable from the same page.
//!
//! Their words and choices come from the settings catalog, so an assistant and
//! the console explain a setting the same way.
use butterpollo_config::config::Config;
use serde::Serialize;
use std::{collections::BTreeMap, sync::LazyLock};

const CATALOG: &str = crate::mcp_bridge::SETTINGS_TOML;

/// In the order an assistant reads them.
pub const KEYS: [&str; 20] = [
    "stream_preset",
    "max_bitrate",
    "bitrate_adaptation",
    "packet_pacing",
    "fec_percentage",
    "dscp_tagging",
    "max_stream_resolution",
    "limit_framerate",
    "frame_pacing",
    "phase_lock",
    "minimum_fps_target",
    "capture",
    "virtual_display_refresh",
    "frame_limiter_enable",
    "amd_quality",
    "amd_preanalysis",
    "nvenc_preset",
    "dd_hdr_option",
    "hdr_dynamic_metadata",
    "stream_audio",
];

/// The lowest bitrate cap an assistant may propose: less is no picture.
const MIN_MAX_BITRATE_KBPS: u32 = 2_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Choice {
    pub value: String,
    pub means: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Tunable {
    pub setting: &'static str,
    pub label: String,
    pub about: String,
    pub default: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
    /// Whether one device can have its own value.
    pub per_device: bool,
    #[serde(skip)]
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Switch,
    Whole,
    Choice,
    Text,
}

/// A one-line `name = "text"` or `name = value` of a catalog block.
fn line<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    block
        .lines()
        .find_map(|line| line.strip_prefix(name)?.trim_start().strip_prefix('='))
        .map(str::trim)
}

/// The text behind a TOML string or bare value on one line.
fn plain(value: &str) -> String {
    let inner = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(value);
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

/// Each `{ value = "x", label = "y" }` of a control line.
fn choices(control: &str) -> Vec<Choice> {
    let quoted = |text: &str, name: &str| -> Option<String> {
        let rest = &text[text.find(name)? + name.len()..];
        let rest = &rest[rest.find('"')? + 1..];
        Some(rest[..rest.find('"')?].to_owned())
    };
    let Some(options) = control.split_once("options = [").map(|(_, rest)| rest) else {
        return Vec::new();
    };
    options
        .split('{')
        .skip(1)
        .filter_map(|option| {
            Some(Choice {
                value: quoted(option, "value")?,
                means: quoted(option, "label")?,
            })
        })
        .collect()
}

static TUNABLES: LazyLock<Vec<Tunable>> = LazyLock::new(|| {
    let blocks: BTreeMap<String, &str> = CATALOG
        .split("[[setting]]")
        .skip(1)
        .filter_map(|block| Some((plain(line(block, "key ")?), block)))
        .collect();
    KEYS.iter()
        .filter_map(|&setting| {
            let block = blocks.get(setting)?;
            let text = |name: &str| line(block, name).map(plain).unwrap_or_default();
            let choices = if setting == butterpollo_media_policy::stream_preset::SETTING {
                butterpollo_media_policy::stream_preset::table()
                    .presets
                    .iter()
                    .map(|preset| Choice {
                        value: preset.id.clone(),
                        means: preset.label.clone(),
                    })
                    .collect()
            } else {
                choices(line(block, "control ").unwrap_or_default())
            };
            let kind = match text("type ").as_str() {
                "bool" => Kind::Switch,
                "int" => Kind::Whole,
                _ if !choices.is_empty() => Kind::Choice,
                _ => Kind::Text,
            };
            Some(Tunable {
                setting,
                label: text("label "),
                about: text("description "),
                default: text("default "),
                choices,
                per_device: butterpollo_config::config::override_allowed(setting),
                kind,
            })
        })
        .collect()
});

pub fn all() -> &'static [Tunable] {
    &TUNABLES
}

pub fn find(setting: &str) -> Option<&'static Tunable> {
    TUNABLES.iter().find(|tunable| tunable.setting == setting)
}

impl Tunable {
    /// The value `config` has, else the default.
    pub fn value(&self, config: &Config) -> String {
        match config.get(self.setting, "") {
            "" => self.default.clone(),
            value => butterpollo_config::config::unquote(value.trim())
                .trim()
                .to_owned(),
        }
    }

    /// `value` in the words of the console.
    pub fn in_words(&self, value: &str) -> String {
        let value = if value.is_empty() {
            &self.default
        } else {
            value
        };
        if let Some(choice) = self.choices.iter().find(|choice| choice.value == value) {
            return choice.means.clone();
        }
        match (self.kind, value) {
            (Kind::Switch, "true" | "enabled" | "on" | "1" | "yes") => "On".into(),
            (Kind::Switch, "false" | "disabled" | "off" | "0" | "no") => "Off".into(),
            (_, "") => "Automatic".into(),
            _ => value.to_owned(),
        }
    }

    /// Whether an assistant may propose `value`; what is wrong with it if not.
    /// Empty means the default. The save itself checks once more.
    pub fn check(&self, value: &str) -> Result<(), String> {
        if value.is_empty() {
            return Ok(());
        }
        let refuse = |want: &str| Err(format!("{} must be {want}", self.setting));
        match self.kind {
            Kind::Switch if !matches!(value, "true" | "false") => refuse("true or false"),
            Kind::Choice if !self.choices.iter().any(|choice| choice.value == value) => {
                let values: Vec<_> = self.choices.iter().map(|c| c.value.as_str()).collect();
                refuse(&format!("one of: {}", values.join(", ")))
            }
            Kind::Whole => match value.parse::<u32>() {
                Err(_) => refuse("a whole number"),
                Ok(kbps)
                    if self.setting == "max_bitrate"
                        && (1..MIN_MAX_BITRATE_KBPS).contains(&kbps) =>
                {
                    refuse(&format!(
                        "0 (no limit) or at least {MIN_MAX_BITRATE_KBPS} Kbps"
                    ))
                }
                Ok(_) => Ok(()),
            },
            Kind::Text
                if value.len() > 32
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) =>
            {
                refuse("a short plain value")
            }
            _ => Ok(()),
        }
    }
}
