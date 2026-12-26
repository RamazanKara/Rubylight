//! Controller remaps in layers: the main mapping, a PC's own and a game's own. Each control (a
//! button, a direction, an axis) is decided alone by the topmost layer that names it, so a game
//! stores only what differs and follows the layers under it for the rest.
//!
//! What a control and a target are called is each app's own business (Android key codes, SDL
//! indices); an app leaves out what it does not know before it asks. The rule runs when a
//! controller connects or its page is drawn, never for an input. Both apps call [`resolve`]:
//! desktop and webOS directly, Android through `protocol/android/src/controller_maps.rs` with the
//! JSON of [`json::call`].

use std::collections::BTreeMap;

use serde_json::Value;

/// What a layer says of a control. A control no layer names is not remapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The control's normal function, also where a layer under this one remaps it.
    Own,
    /// The app's number for another function, 0 for none.
    To(i64),
}

impl Target {
    /// How [`Target::Own`] is written.
    pub const OWN: &'static str = "own";

    /// None for what is neither a whole number nor `"own"`, so the layer under it shows through.
    pub fn read(value: &Value) -> Option<Self> {
        match value {
            Value::String(text) if text == Self::OWN => Some(Self::Own),
            other => other.as_i64().map(Self::To),
        }
    }

    pub fn write(self) -> Value {
        match self {
            Self::Own => Self::OWN.into(),
            Self::To(target) => target.into(),
        }
    }
}

/// One layer: the controls it names.
pub type Layer = BTreeMap<String, Target>;

/// What each control does, and the place in `layers` of the one that says so. `layers` go from the
/// bottom (the main mapping) to the top (the game's).
pub fn resolve(layers: &[Layer]) -> BTreeMap<&str, (Target, usize)> {
    layers
        .iter()
        .enumerate()
        .flat_map(|(at, layer)| {
            layer
                .iter()
                .map(move |(control, target)| (control.as_str(), (*target, at)))
        })
        .collect()
}

/// One JSON call for Android, answering in the same shape as [`resolve`].
pub mod json {
    use super::{Layer, Target, resolve};
    use serde::Deserialize;
    use serde_json::{Map, Value};

    #[derive(Deserialize)]
    struct Request {
        layers: Vec<Option<Map<String, Value>>>,
    }

    /// `{"layers":[{"b96":99},{"b96":"own","b97":0}]}`, from the main mapping up, answers
    /// `{"controls":{"b96":{"to":"own","layer":1},"b97":{"to":0,"layer":1}}}`. A layer with nothing
    /// in it may be `null` or `{}` and keeps its place in the count. An entry that is neither a
    /// whole number nor `"own"` is passed over. A request that can't be read answers
    /// `{"error":"invalid","detail":…}`.
    pub fn call(request: &str) -> String {
        let request: Request = match serde_json::from_str(request) {
            Ok(request) => request,
            Err(e) => {
                return serde_json::json!({ "error": "invalid", "detail": e.to_string() })
                    .to_string();
            }
        };
        let layers: Vec<Layer> = request
            .layers
            .into_iter()
            .map(|layer| {
                layer
                    .into_iter()
                    .flatten()
                    .filter_map(|(control, value)| Some((control, Target::read(&value)?)))
                    .collect()
            })
            .collect();
        let controls: Map<String, Value> = resolve(&layers)
            .into_iter()
            .map(|(control, (target, layer))| {
                let said = serde_json::json!({ "to": target.write(), "layer": layer });
                (control.to_owned(), said)
            })
            .collect();
        serde_json::json!({ "controls": controls }).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(controls: &[(&str, Target)]) -> Layer {
        controls
            .iter()
            .map(|(control, target)| ((*control).to_owned(), *target))
            .collect()
    }

    #[test]
    fn each_control_follows_the_topmost_layer_that_names_it() {
        let main = layer(&[
            ("b0", Target::To(2)),
            ("b16", Target::To(1)),
            ("b17", Target::To(4)),
        ]);
        let pc = layer(&[("b16", Target::To(8))]);
        let game = layer(&[("b0", Target::Own), ("b18", Target::To(0))]);
        let layers = [main, pc, game];
        let resolved = resolve(&layers);
        assert_eq!(resolved["b0"], (Target::Own, 2), "its own function again");
        assert_eq!(
            resolved["b16"],
            (Target::To(8), 1),
            "the PC's over the main one"
        );
        assert_eq!(
            resolved["b17"],
            (Target::To(4), 0),
            "what no layer changes follows"
        );
        assert_eq!(resolved["b18"], (Target::To(0), 2), "nothing at all");
        assert_eq!(resolved.len(), 4);
        assert!(resolve(&[]).is_empty());
    }

    #[test]
    fn an_empty_layer_keeps_its_place() {
        let answer = json::call(r#"{"layers":[{"b96":99,"b97":98},null,{"b96":"own","b97":0}]}"#);
        assert_eq!(
            answer,
            r#"{"controls":{"b96":{"layer":2,"to":"own"},"b97":{"layer":2,"to":0}}}"#
        );
        assert_eq!(json::call(r#"{"layers":[]}"#), r#"{"controls":{}}"#);
    }

    #[test]
    fn what_cannot_be_read_lets_the_layer_under_it_through() {
        let answer = json::call(r#"{"layers":[{"b96":99},{"b96":"later","b97":1.5,"b98":null}]}"#);
        assert_eq!(answer, r#"{"controls":{"b96":{"layer":0,"to":99}}}"#);
        for bad in ["", "[]", "{}", r#"{"layers":[3]}"#] {
            let answer: Value = serde_json::from_str(&json::call(bad)).unwrap();
            assert_eq!(answer["error"], "invalid", "{bad}");
        }
    }
}
