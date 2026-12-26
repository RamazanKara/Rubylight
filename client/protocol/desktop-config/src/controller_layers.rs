//! A PC's and a game's controller remaps over the main ones (`controllers.json`). Each control is
//! decided alone (`nightjar_policy::controller::map_layers`): a layer holds only what differs, and
//! the rest follows the PC, then the main mapping. Everything that is no button or axis (Connect
//! as, dead zones, the gyroscope) stays the main mapping's.

use std::collections::BTreeMap;

use nightjar_policy::controller::map_layers::{Layer, Target, resolve};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gamepad_types::{BUTTON_MAP, Mapping, valid_axis_source};

/// The scope key of a PC's own remaps in `HostRecord::controller_maps`; its games' are `uuid:<uuid>`
/// and `id:<id>`, as in `HostRecord::app_settings`.
pub const PC_SCOPE: &str = "pc";

/// The controller's name, for the list while it is not connected. No control.
const NAME: &str = "name";

/// What one PC or game changes for one controller model: `b<n>` is the physical button `n` (an
/// index of [`BUTTON_MAP`]) and `a<n>` the output axis `n` ([`Mapping::axes`]). A button holds the
/// flag it sends, 0 for none or `"own"` for its normal function; an axis its source as in
/// [`Mapping::axes`]. What this version does not know is passed over and kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ControlLayer(BTreeMap<String, Value>);

/// The remaps of one PC or game, by controller model as `controllers.json` keys them.
pub type ScopeMaps = BTreeMap<String, ControlLayer>;

impl ControlLayer {
    /// Whether it changes nothing.
    pub fn is_empty(&self) -> bool {
        self.0.keys().all(|key| key == NAME)
    }

    pub fn name(&self) -> Option<&str> {
        self.0.get(NAME)?.as_str()
    }

    pub fn set_name(&mut self, name: &str) {
        self.0.insert(NAME.into(), name.into());
    }

    /// What it says of the physical button `index`; None where it follows the layers under it.
    pub fn button(&self, index: usize) -> Option<Target> {
        let target = Target::read(self.0.get(&format!("b{index}"))?)?;
        let known = match target {
            Target::Own => true,
            Target::To(flag) => flag == 0 || BUTTON_MAP.iter().any(|b| i64::from(*b) == flag),
        };
        (known && index < BUTTON_MAP.len()).then_some(target)
    }

    pub fn set_button(&mut self, index: usize, target: Option<Target>) {
        self.set(format!("b{index}"), target);
    }

    /// The source of the output axis `index`; None where it follows the layers under it.
    pub fn axis(&self, index: usize) -> Option<i8> {
        let source = match Target::read(self.0.get(&format!("a{index}"))?)? {
            Target::Own => own_axis(index),
            Target::To(source) => i8::try_from(source).ok()?,
        };
        (index < 6 && valid_axis_source(index, source)).then_some(source)
    }

    pub fn set_axis(&mut self, index: usize, source: Option<i8>) {
        self.set(
            format!("a{index}"),
            source.map(|s| Target::To(i64::from(s))),
        );
    }

    fn set(&mut self, control: String, target: Option<Target>) {
        match target {
            Some(target) => self.0.insert(control, target.write()),
            None => self.0.remove(&control),
        };
    }

    /// The controls this version knows.
    fn known(&self) -> Layer {
        let buttons =
            (0..BUTTON_MAP.len()).filter_map(|i| Some((format!("b{i}"), self.button(i)?)));
        let axes =
            (0..6).filter_map(|i| Some((format!("a{i}"), Target::To(i64::from(self.axis(i)?)))));
        buttons.chain(axes).collect()
    }
}

/// The source of an axis nothing remaps.
fn own_axis(index: usize) -> i8 {
    Mapping::default().axes.get(index).copied().unwrap_or(0)
}

/// The main mapping as the bottom layer.
fn main_layer(main: &Mapping) -> Layer {
    let buttons = main.buttons.iter().enumerate();
    let axes = main.axes.iter().enumerate();
    buttons
        .filter_map(|(i, target)| Some((format!("b{i}"), Target::To(i64::from((*target)?)))))
        .chain(
            axes.filter(|(i, source)| **source != own_axis(*i))
                .map(|(i, source)| (format!("a{i}"), Target::To(i64::from(*source)))),
        )
        .collect()
}

/// The layers over the main mapping that a stream plays with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MappingLayers {
    pub pc: ScopeMaps,
    pub game: ScopeMaps,
}

impl MappingLayers {
    pub fn is_empty(&self) -> bool {
        self.pc.is_empty() && self.game.is_empty()
    }

    /// The mapping controllers of the model `key` play with, over `main`'s.
    pub fn resolve(&self, key: &str, main: Option<&Mapping>) -> Mapping {
        let mut mapping = main.cloned().unwrap_or_default();
        let (pc, game) = (self.pc.get(key), self.game.get(key));
        if pc.is_none() && game.is_none() {
            return mapping;
        }
        let of = |layer: Option<&ControlLayer>| layer.map(ControlLayer::known).unwrap_or_default();
        let layers = [main_layer(&mapping), of(pc), of(game)];
        let resolved = resolve(&layers);
        let target = |control: String| resolved.get(control.as_str()).map(|(target, _)| *target);
        for (i, button) in mapping.buttons.iter_mut().enumerate() {
            *button = match target(format!("b{i}")) {
                None | Some(Target::Own) => None,
                Some(Target::To(flag)) => u32::try_from(flag).ok(),
            };
        }
        for (i, axis) in mapping.axes.iter_mut().enumerate() {
            *axis = match target(format!("a{i}")) {
                None | Some(Target::Own) => own_axis(i),
                Some(Target::To(source)) => i8::try_from(source).unwrap_or(own_axis(i)),
            };
        }
        mapping
    }
}

/// Whether `maps` change anything for any controller.
pub fn remaps(maps: &ScopeMaps) -> bool {
    maps.values().any(|layer| !layer.is_empty())
}

/// `maps` without the controllers nothing is changed for.
pub fn without_empty(mut maps: ScopeMaps) -> ScopeMaps {
    maps.retain(|_, layer| !layer.is_empty());
    maps
}

/// Leaves out a scope or controller that is no list of controls, so a bad one costs neither the
/// others nor the PC.
pub(crate) fn lenient_maps<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, ScopeMaps>, D::Error> {
    let Value::Object(scopes) = Value::deserialize(deserializer)? else {
        return Ok(BTreeMap::new());
    };
    let read = |scope: Value| -> Option<ScopeMaps> {
        let Value::Object(models) = scope else {
            return None;
        };
        let models = models.into_iter();
        Some(
            models
                .filter_map(|(key, layer)| Some((key, serde_json::from_value(layer).ok()?)))
                .collect(),
        )
    };
    let scopes = scopes.into_iter();
    Ok(scopes
        .filter_map(|(key, scope)| Some((key, read(scope)?)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::gamepad_constants::button;

    const PADDLE1: usize = 16;
    const PADDLE2: usize = 17;
    const PADDLE3: usize = 18;
    const KEY: &str = "usb:1532:0717";

    fn maps(json: Value) -> ScopeMaps {
        BTreeMap::from([(KEY.to_owned(), serde_json::from_value(json).unwrap())])
    }

    #[test]
    fn paddles_are_remapped_for_the_main_mapping_a_pc_and_a_game() {
        let mut main = Mapping::default();
        main.buttons[PADDLE1] = Some(button::A);
        main.buttons[PADDLE2] = Some(button::B);
        main.connect_as = crate::gamepad_types::CTYPE_PS;
        main.deadzone = 12;
        let layers = MappingLayers {
            pc: maps(serde_json::json!({"b17": button::X, "b18": button::Y})),
            game: maps(serde_json::json!({"b16": "own", "b18": 0})),
        };
        let mapping = layers.resolve(KEY, Some(&main));
        assert_eq!(
            mapping.buttons[PADDLE1], None,
            "Default button undoes the main one"
        );
        assert_eq!(mapping.buttons[PADDLE2], Some(button::X), "the PC's");
        assert_eq!(
            mapping.buttons[PADDLE3],
            Some(0),
            "the game's Nothing over the PC's"
        );
        assert_eq!(
            (mapping.connect_as, mapping.deadzone),
            (main.connect_as, 12),
            "main only"
        );
        assert_eq!(mapping.map_buttons(1 << PADDLE1, false), button::PADDLE1);
        assert_eq!(mapping.map_buttons(1 << PADDLE2, false), button::X);
        assert_eq!(mapping.map_buttons(1 << PADDLE3, false), 0);
        // Another controller model and no layer at all play with the main mapping.
        assert_eq!(layers.resolve("usb:045e:02e0", Some(&main)), main);
        assert_eq!(MappingLayers::default().resolve(KEY, Some(&main)), main);
        // No main mapping was ever saved for it.
        assert_eq!(layers.resolve(KEY, None).buttons[PADDLE2], Some(button::X));
    }

    #[test]
    fn own_buttons_still_follow_the_nintendo_layout() {
        let mut main = Mapping::default();
        main.buttons[0] = Some(button::X);
        let game = maps(serde_json::json!({"b0": "own"}));
        let mapping = MappingLayers {
            game,
            ..Default::default()
        }
        .resolve(KEY, Some(&main));
        assert_eq!(mapping.map_buttons(1, true), button::B);
        assert_eq!(mapping.map_buttons(1, false), button::A);
    }

    #[test]
    fn an_axis_goes_back_to_its_own_stick() {
        let main = Mapping {
            axes: [3, 4, 1, 2, 6, 5],
            ..Default::default()
        };
        let pc = maps(serde_json::json!({"a0": 1, "a1": -2, "a4": "own"}));
        let mapping = MappingLayers {
            pc,
            ..Default::default()
        }
        .resolve(KEY, Some(&main));
        assert_eq!(mapping.axes, [1, -2, 1, 2, 5, 5]);
        assert!(mapping.valid());
    }

    #[test]
    fn what_this_version_does_not_know_is_passed_over_and_kept() {
        let json = serde_json::json!({
            "b0": 3, "b1": "later", "b2": button::A, "b21": 1, "b016": 1, "a0": 5, "a9": 1, "a4": 1,
            "gyro": {"x": 1}, "name": "Pad",
        });
        let mut layer: ControlLayer = serde_json::from_value(json.clone()).unwrap();
        let mapping = MappingLayers {
            game: maps(json.clone()),
            ..Default::default()
        }
        .resolve(KEY, None);
        let mut expected = Mapping::default();
        expected.buttons[2] = Some(button::A);
        assert_eq!(mapping, expected);
        assert_eq!(layer.name(), Some("Pad"));
        layer.set_button(2, None);
        layer.set_axis(1, Some(-2));
        let mut kept = json;
        kept.as_object_mut().unwrap().remove("b2");
        kept["a1"] = (-2).into();
        assert_eq!(serde_json::to_value(&layer).unwrap(), kept);
    }

    #[test]
    fn a_name_alone_changes_nothing() {
        let mut layer = ControlLayer::default();
        layer.set_name("Pad");
        assert!(layer.is_empty());
        layer.set_button(PADDLE1, Some(Target::Own));
        assert!(!layer.is_empty());
        let maps = BTreeMap::from([
            ("a".to_owned(), layer),
            ("b".to_owned(), ControlLayer::default()),
        ]);
        assert_eq!(without_empty(maps).into_keys().collect::<Vec<_>>(), ["a"]);
    }
}
