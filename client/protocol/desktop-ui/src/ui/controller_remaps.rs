//! The controller page's lists: what each button and axis sends, in the main mapping or in a PC's or
//! game's remaps over it, and the way from a pressed paddle to its row.

use super::*;
use crate::controller_layers::ControlLayer;
use crate::gamepad_types::{AXIS_NAMES, BUTTON_MAP, BUTTON_NAMES, Mapping};
use crate::pads_view::PadsView;
use nightjar_policy::controller::map_layers::Target;

/// Rows whose label says it all: the list beside each names what it is set to.
const NO_HINT: &str = "";

/// Share, the paddles and the touchpad: the buttons that do nothing on this page, so that pressing
/// one can find its row.
const FINDS: std::ops::RangeInclusive<usize> = 15..=20;

/// What the lists change.
pub(super) enum Remaps<'a> {
    Main(&'a mut Mapping),
    Scope {
        layer: &'a mut ControlLayer,
        /// What the controls the layer leaves alone do.
        inherited: &'a Mapping,
        /// The PC's remaps under a game's.
        pc: Option<&'a ControlLayer>,
        /// "For this PC" or "For this game".
        own: &'static str,
    },
}

fn button_name(target: Option<u32>, own: &'static str) -> &'static str {
    match target {
        None => tr(own),
        Some(0) => tr("Disabled"),
        Some(flag) => BUTTON_MAP
            .iter()
            .position(|b| *b == flag)
            .map_or(tr("Disabled"), |at| tr(BUTTON_NAMES[at])),
    }
}

fn axis_name(source: i8) -> String {
    let axis = tr(AXIS_NAMES[usize::from(source.unsigned_abs().clamp(1, 6)) - 1]);
    match source {
        0 => tr("Disabled").to_owned(),
        s if s < 0 => trf("{} (inverted)", &[&axis]),
        _ => axis.to_owned(),
    }
}

/// The sources an axis can have: any stick axis for a stick's, either trigger for a trigger.
fn axis_sources(axis: usize) -> &'static [i8] {
    if axis < 4 {
        &[1, -1, 2, -2, 3, -3, 4, -4]
    } else {
        &[5, 6]
    }
}

/// The first choice of a scope's list: what the control does when nothing is set here.
fn inherit(from_pc: bool, does: &str) -> String {
    let from = if from_pc {
        tr("Set for this PC")
    } else {
        tr("From main settings")
    };
    format!("{from} ({does})")
}

/// The line under a scope's row: where its value comes from, unless that is the main mapping.
fn source_line(own: Option<&'static str>, from_pc: bool) -> &'static str {
    own.unwrap_or(if from_pc {
        en("Set for this PC")
    } else {
        NO_HINT
    })
}

/// One row for each button. Returns the list of button `find`.
pub(super) fn button_rows(
    ui: &mut Ui,
    remaps: &mut Remaps<'_>,
    find: Option<usize>,
) -> Option<Response> {
    let mut found = None;
    for (i, name) in BUTTON_NAMES.iter().enumerate() {
        let list = Combo::from_id_salt(("button-mapping", i));
        let response = match remaps {
            Remaps::Main(mapping) => {
                let target = &mut mapping.buttons[i];
                let own = en("Default");
                row(ui, name, NO_HINT, |ui| {
                    list.selected_text(button_name(*target, own))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(target, None, tr(own));
                            ui.selectable_value(target, Some(0), tr("Disabled"));
                            for (flag, label) in BUTTON_MAP.iter().zip(BUTTON_NAMES) {
                                ui.selectable_value(target, Some(*flag), tr(label));
                            }
                        })
                        .response
                })
            }
            Remaps::Scope {
                layer,
                inherited,
                pc,
                own: scope,
            } => {
                let own = en("Default button");
                let from_pc = pc.is_some_and(|pc| pc.button(i).is_some());
                let under = button_name(inherited.buttons[i], own);
                let was = layer.button(i);
                let mut target = was;
                let selected = match was {
                    None => under,
                    Some(Target::Own) => tr(own),
                    Some(Target::To(flag)) => button_name(u32::try_from(flag).ok(), own),
                };
                let line = source_line(was.map(|_| *scope), from_pc);
                let response = row(ui, name, line, |ui| {
                    list.selected_text(selected)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut target, None, inherit(from_pc, under));
                            ui.selectable_value(&mut target, Some(Target::Own), tr(own));
                            let off = Some(Target::To(0));
                            ui.selectable_value(&mut target, off, tr("Disabled"));
                            for (flag, label) in BUTTON_MAP.iter().zip(BUTTON_NAMES) {
                                let to = Some(Target::To(i64::from(*flag)));
                                ui.selectable_value(&mut target, to, tr(label));
                            }
                        })
                        .response
                });
                if target != was {
                    layer.set_button(i, target);
                }
                response
            }
        };
        if find == Some(i) {
            found = Some(response);
        }
    }
    found
}

/// One row for each axis.
pub(super) fn axis_rows(ui: &mut Ui, remaps: &mut Remaps<'_>) {
    for (i, name) in AXIS_NAMES.iter().enumerate() {
        let list = Combo::from_id_salt(("axis-mapping", i));
        match remaps {
            Remaps::Main(mapping) => {
                let source = &mut mapping.axes[i];
                row(ui, name, NO_HINT, |ui| {
                    list.selected_text(axis_name(*source))
                        .show_ui(ui, |ui| {
                            for each in [0].iter().chain(axis_sources(i)) {
                                ui.selectable_value(source, *each, axis_name(*each));
                            }
                        })
                        .response
                });
            }
            Remaps::Scope {
                layer,
                inherited,
                pc,
                own: scope,
            } => {
                let from_pc = pc.is_some_and(|pc| pc.axis(i).is_some());
                let under = axis_name(inherited.axes[i]);
                let was = layer.axis(i);
                let mut source = was;
                let selected = was.map_or_else(|| under.clone(), axis_name);
                let line = source_line(was.map(|_| *scope), from_pc);
                row(ui, name, line, |ui| {
                    list.selected_text(selected)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut source, None, inherit(from_pc, &under));
                            for each in [0].iter().chain(axis_sources(i)) {
                                ui.selectable_value(&mut source, Some(*each), axis_name(*each));
                            }
                        })
                        .response
                });
                if source != was {
                    layer.set_axis(i, source);
                }
            }
        }
    }
}

impl Launcher {
    /// The button of [`FINDS`] that was just pressed on a controller of the chosen model. A press on
    /// another one has the page show that controller first.
    pub(super) fn pressed_to_find(
        &mut self,
        ui: &Ui,
        pads: &PadsView,
        commands: &mut Vec<Command>,
    ) -> Option<usize> {
        let mut pressed = None;
        let mut held = std::collections::BTreeMap::new();
        for pad in &pads.pads {
            let Some(read) = pad.read_raw.as_ref() else {
                continue;
            };
            // As SDL numbers the buttons, not as they are sent.
            let now = read().0;
            // Held since before the page opened, or the controller came, is no press on it.
            let before = self.controller_held.get(&pad.index).copied().unwrap_or(now);
            *held.entry(pad.index).or_default() |= now;
            let button = FINDS.into_iter().find(|i| now & !before & (1 << *i) != 0);
            pressed = pressed.or_else(|| Some((pad, button?)));
        }
        self.controller_held = held;
        let busy = self.controller_test.captures()
            || !matches!(self.dialog, Dialog::None)
            || egui::Popup::is_any_open(ui.ctx());
        if busy {
            self.controller_find = None;
            return None;
        }
        let Some((pad, button)) = pressed else {
            let shown = self
                .controller_find
                .take_if(|(key, _)| *key == self.controller_key);
            return shown.map(|(_, button)| button);
        };
        if pad.key == self.controller_key {
            self.controller_find = None;
            return Some(button);
        }
        commands.push(Command::EditController {
            key: pad.key.clone(),
            name: pad.name.clone(),
        });
        self.controller_find = Some((pad.key.clone(), button));
        ui.ctx().request_repaint();
        None
    }
}
