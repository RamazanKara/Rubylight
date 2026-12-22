//! Couch menu page model, state machine, panel geometry and renderer.
//!
//! Input capture, the stream's layout unit and the font stay in
//! `butterpollo_input_policy::couch_menu`, while this module owns the
//! host-facing menu pages, native-API item types, and panel drawing.

pub mod model;
mod panel;
pub mod render;
pub mod theme;
mod widgets;

pub use model::{
    Action, Applies, Availability, Control, Menu, Setting, Snapshot, Strings, Target, items,
};
pub use render::render;
