//! `saved_display_layouts`: named monitor arrangements saved from the console.
//!
//! Each saved layout records the display ids, desktop coordinates, sizes and
//! primary choice so the console can draw a preview and re-check every display
//! id before loading the layout into the interactive arrangement draft.

use super::valid_folder_id;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Configuration key in `sunshine.conf`.
pub const SAVED_DISPLAY_LAYOUTS_KEY: &str = "saved_display_layouts";
/// Maximum number of named display layouts stored in `sunshine.conf`.
pub const MAX_SAVED_DISPLAY_LAYOUTS: usize = 32;
/// Maximum character length of a saved display layout name.
pub const MAX_SAVED_LAYOUT_NAME_CHARS: usize = 64;
/// Maximum number of displays stored inside one saved layout.
pub const MAX_SAVED_LAYOUT_DISPLAYS: usize = 32;

/// One display inside a [`SavedDisplayLayout`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedDisplaySlot {
    pub device_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// One named monitor arrangement saved in `sunshine.conf`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedDisplayLayout {
    pub id: String,
    pub name: String,
    pub displays: Vec<SavedDisplaySlot>,
}

fn overlaps(a: &SavedDisplaySlot, b: &SavedDisplaySlot) -> bool {
    let ax = i64::from(a.x);
    let ay = i64::from(a.y);
    let aw = i64::from(a.width);
    let ah = i64::from(a.height);
    let bx = i64::from(b.x);
    let by = i64::from(b.y);
    let bw = i64::from(b.width);
    let bh = i64::from(b.height);
    ax < bx + bw && ax + aw > bx && ay < by + bh && ay + ah > by
}

/// Validate and normalize `saved_display_layouts` JSON text.
pub fn parse_saved_display_layouts(text: &str) -> Result<Vec<SavedDisplayLayout>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut layouts: Vec<SavedDisplayLayout> = serde_json::from_str(trimmed)
        .map_err(|e| format!("saved_display_layouts is not a JSON list of layouts: {e}"))?;
    if layouts.len() > MAX_SAVED_DISPLAY_LAYOUTS {
        return Err(format!(
            "saved_display_layouts takes up to {MAX_SAVED_DISPLAY_LAYOUTS} layouts"
        ));
    }
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    for layout in &mut layouts {
        if !valid_folder_id(&layout.id) {
            return Err(format!(
                "saved display layout id {:?} is not a plain name",
                layout.id
            ));
        }
        if !ids.insert(layout.id.clone()) {
            return Err(format!(
                "saved display layout id {:?} is listed twice",
                layout.id
            ));
        }
        let name = layout.name.trim().to_owned();
        if name.is_empty() {
            return Err(format!("saved display layout {} has no name", layout.id));
        }
        if name.chars().count() > MAX_SAVED_LAYOUT_NAME_CHARS {
            return Err(format!(
                "saved display layout {} name exceeds {MAX_SAVED_LAYOUT_NAME_CHARS} characters",
                layout.id
            ));
        }
        if name.chars().any(char::is_control) {
            return Err(format!(
                "saved display layout {} name contains control characters",
                layout.id
            ));
        }
        if !names.insert(name.to_lowercase()) {
            return Err(format!(
                "saved display layout name {:?} is listed twice",
                name
            ));
        }
        layout.name = name;

        if layout.displays.is_empty() {
            return Err(format!(
                "saved display layout {:?} must include at least one usable display",
                layout.name
            ));
        }
        if layout.displays.len() > MAX_SAVED_LAYOUT_DISPLAYS {
            return Err(format!(
                "saved display layout {:?} takes up to {MAX_SAVED_LAYOUT_DISPLAYS} displays",
                layout.name
            ));
        }

        let mut seen_devices = BTreeSet::new();
        let mut primaries = 0usize;
        for slot in &mut layout.displays {
            let device_id = slot.device_id.trim().to_owned();
            if device_id.is_empty() || device_id.chars().count() > 256 {
                return Err(format!(
                    "saved display layout {:?} has an invalid display id",
                    layout.name
                ));
            }
            if device_id.chars().any(char::is_control) {
                return Err(format!(
                    "saved display layout {:?} display id contains control characters",
                    layout.name
                ));
            }
            if !seen_devices.insert(device_id.clone()) {
                return Err(format!(
                    "saved display layout {:?} lists display {:?} twice",
                    layout.name, device_id
                ));
            }
            slot.device_id = device_id;
            slot.display_name = slot.display_name.trim().to_owned();
            slot.label = slot.label.trim().to_owned();
            if slot.display_name.chars().count() > 128
                || slot.display_name.chars().any(char::is_control)
                || slot.label.chars().count() > 128
                || slot.label.chars().any(char::is_control)
            {
                return Err(format!(
                    "saved display layout {:?} has an invalid display label",
                    layout.name
                ));
            }
            if slot.width == 0 || slot.width > 32768 || slot.height == 0 || slot.height > 32768 {
                return Err(format!(
                    "saved display layout {:?} has a display with no usable resolution",
                    layout.name
                ));
            }
            if slot.x.unsigned_abs() > 1_000_000 || slot.y.unsigned_abs() > 1_000_000 {
                return Err(format!(
                    "saved display layout {:?} display position exceeds the limit",
                    layout.name
                ));
            }
            if slot.primary {
                primaries += 1;
                if slot.x != 0 || slot.y != 0 {
                    return Err(format!(
                        "saved display layout {:?} primary display must sit at (0, 0)",
                        layout.name
                    ));
                }
            }
        }
        if primaries != 1 {
            return Err(format!(
                "saved display layout {:?} must designate exactly one primary display",
                layout.name
            ));
        }
        for i in 0..layout.displays.len() {
            for j in (i + 1)..layout.displays.len() {
                if overlaps(&layout.displays[i], &layout.displays[j]) {
                    return Err(format!(
                        "saved display layout {:?} has overlapping displays",
                        layout.name
                    ));
                }
            }
        }
    }
    Ok(layouts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn sample_layouts() -> serde_json::Value {
        serde_json::json!([
            {
                "id": "work-a1b2",
                "name": "Work",
                "displays": [
                    { "device_id": "{d1}#1", "display_name": "\\\\.\\DISPLAY1", "label": "Desk", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": true },
                    { "device_id": "{d2}#2", "display_name": "\\\\.\\DISPLAY2", "label": "TV", "x": 1920, "y": 0, "width": 1920, "height": 1080, "primary": false }
                ]
            },
            {
                "id": "movie-c3d4",
                "name": "Movie night #1",
                "displays": [
                    { "device_id": "{d1}#1", "display_name": "\\\\.\\DISPLAY1", "label": "Desk", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": true },
                    { "device_id": "{d2}#2", "display_name": "\\\\.\\DISPLAY2", "label": "TV", "x": 0, "y": -1080, "width": 1920, "height": 1080, "primary": false }
                ]
            }
        ])
    }

    fn save(config: &mut Config, layouts: serde_json::Value) -> anyhow::Result<()> {
        let saved = serde_json::json!({ SAVED_DISPLAY_LAYOUTS_KEY: layouts });
        let object = saved.as_object().unwrap();
        config.update(object)?;
        config.check_saved(object.keys())
    }

    #[test]
    fn saved_layouts_round_trip_through_sunshine_conf_and_keep_old_configs_readable() {
        // Older configs without the key read cleanly with an empty list.
        let old = Config::parse("sunshine_name = Gaming PC\nvirtual_display_layout = exclusive\n")
            .unwrap();
        assert!(old.saved_display_layouts().is_empty());

        let mut config = old;
        save(&mut config, sample_layouts()).unwrap();
        assert_eq!(config.saved_display_layouts().len(), 2);
        assert_eq!(config.saved_display_layouts()[1].name, "Movie night #1");

        // Serialize to sunshine.conf text and re-parse, including '#' inside names and device ids.
        let text = config.text();
        let reparsed = Config::parse(&text).unwrap();
        assert_eq!(
            reparsed.saved_display_layouts(),
            config.saved_display_layouts()
        );
        assert_eq!(reparsed.get("sunshine_name", ""), "Gaming PC");

        // Clearing removes the key cleanly.
        save(&mut config, serde_json::json!([])).unwrap();
        assert!(!config.values.contains_key(SAVED_DISPLAY_LAYOUTS_KEY));
        assert!(config.saved_display_layouts().is_empty());
    }

    #[test]
    fn invalid_saved_layouts_are_refused_and_cannot_save_without_a_usable_display() {
        let mut config = Config::default();
        save(&mut config, sample_layouts()).unwrap();
        let before = config.saved_display_layouts();

        let bad_cases = [
            // Empty displays (no usable display).
            serde_json::json!([{ "id": "empty", "name": "Empty", "displays": [] }]),
            // Zero resolution (unusable display).
            serde_json::json!([{ "id": "zero", "name": "Zero", "displays": [{ "device_id": "d1", "x": 0, "y": 0, "width": 0, "height": 1080, "primary": true }] }]),
            // No primary display.
            serde_json::json!([{ "id": "noprim", "name": "No primary", "displays": [{ "device_id": "d1", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": false }] }]),
            // Primary not at (0, 0).
            serde_json::json!([{ "id": "off", "name": "Off origin", "displays": [{ "device_id": "d1", "x": 10, "y": 0, "width": 1920, "height": 1080, "primary": true }] }]),
            // Overlapping displays.
            serde_json::json!([{ "id": "ov", "name": "Overlap", "displays": [
                { "device_id": "d1", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": true },
                { "device_id": "d2", "x": 100, "y": 0, "width": 1920, "height": 1080, "primary": false }
            ] }]),
            // Duplicate device id.
            serde_json::json!([{ "id": "dupdev", "name": "Dup", "displays": [
                { "device_id": "d1", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": true },
                { "device_id": "d1", "x": 1920, "y": 0, "width": 1920, "height": 1080, "primary": false }
            ] }]),
            // Duplicate names (case-insensitive).
            serde_json::json!([
                { "id": "a", "name": "Work", "displays": [{ "device_id": "d1", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": true }] },
                { "id": "b", "name": "work", "displays": [{ "device_id": "d1", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": true }] }
            ]),
            // Reserved prototype id.
            serde_json::json!([{ "id": "__proto__", "name": "Bad", "displays": [{ "device_id": "d1", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": true }] }]),
            // Blank name.
            serde_json::json!([{ "id": "blank", "name": "   ", "displays": [{ "device_id": "d1", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": true }] }]),
            // Unknown field.
            serde_json::json!([{ "id": "extra", "name": "Extra", "unknown": 1, "displays": [{ "device_id": "d1", "x": 0, "y": 0, "width": 1920, "height": 1080, "primary": true }] }]),
        ];

        for bad in bad_cases {
            assert!(save(&mut config, bad.clone()).is_err(), "{bad}");
            assert_eq!(config.saved_display_layouts(), before);
        }
    }

    #[test]
    fn hand_edited_corrupt_saved_layouts_do_not_block_reading_or_other_saves() {
        let mut config =
            Config::parse("sunshine_name = Den\nsaved_display_layouts = not-json\n").unwrap();
        assert!(config.saved_display_layouts().is_empty());
        // Updating another key succeeds without being blocked by the hand-edited bad value.
        let update = serde_json::json!({ "sunshine_name": "Studio" });
        config.update(update.as_object().unwrap()).unwrap();
        assert_eq!(config.get("sunshine_name", ""), "Studio");
    }
}
