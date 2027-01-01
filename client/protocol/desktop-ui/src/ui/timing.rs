//! The first group in stream diagnostics, also used in LG's stream health view.
use super::{Icon, Tone, icons};
use crate::{
    menu_style as menu,
    strings::{tr, trf},
    theme,
};
use nightjar_policy::timing::{Phase, Press, View};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Export {
    Save,
    Share,
    Pc,
}

type Targets = Vec<(egui::Id, Option<Press>)>;
pub fn show(ui: &mut egui::Ui, v: View, export: Export, focus_first: bool) -> Option<Press> {
    if (v.phase.is_none() && !v.local) || (v.phase == Some(Phase::Idle) && !v.can_start && !v.gone)
    {
        return None;
    }
    let key = ui.scope_id().with("timing-report-actions");
    // Read card focus before drawing: a changed state can reuse an earlier
    // button's auto-id on a non-focusable separator or note and clear focus.
    let previous = ui.data(|d| d.get_temp::<Targets>(key)).unwrap_or_default();
    let was_here = ui.memory(|m| previous.iter().any(|(id, _)| m.has_focus(*id)));
    let mut buttons = Targets::new();
    let mut pressed = None;
    let mut action = |response: egui::Response, p| {
        buttons.push((response.id, Some(p)));
        if response.clicked() {
            pressed = Some(p);
        }
    };
    ui.add_space(theme::space::S);
    let frame = egui::Frame::new()
        .fill(*theme::SURFACE_HIGH)
        .stroke((1., *theme::OUTLINE_VARIANT))
        .inner_margin(theme::space::M)
        .corner_radius(theme::radius::PANEL);
    let card = frame.show(ui, |ui| contents(ui, v, export, &mut action));
    if buttons.is_empty() {
        // Keep the focus inside the card until the next action appears.
        let anchor = ui.interact(
            card.response.rect,
            key.with("progress"),
            egui::Sense::focusable_noninteractive(),
        );
        buttons.push((anchor.id, None));
    }
    if focus_first || (was_here && previous != buttons) {
        ui.memory_mut(|m| m.request_focus(buttons[0].0));
    }
    ui.data_mut(|d| d.insert_temp(key, buttons));
    if export == Export::Share && v.phase == Some(Phase::Ready) {
        menu::note(
            ui,
            tr("Choose where to send the file. Nothing has been posted."),
        );
    }
    pressed
}

fn contents(
    ui: &mut egui::Ui,
    v: View,
    export: Export,
    action: &mut impl FnMut(egui::Response, Press),
) {
    ui.set_width(ui.available_width());
    ui.spacing_mut().item_spacing.y = theme::space::S;
    let phase = v.phase.unwrap_or(Phase::Idle);
    let ready = phase == Phase::Ready;
    let heading = match phase {
        Phase::Idle => tr("Stream timing report"),
        Phase::Recording => tr("Recording timings"),
        Phase::Ready => tr("Timing report ready"),
        Phase::Failed | Phase::Unknown => tr("Couldn’t prepare the report."),
        Phase::Waiting => tr("Waiting for Nightjar"),
        Phase::Draining | Phase::Preparing => tr("Preparing report"),
    };
    let ink = if ready {
        *theme::OK
    } else {
        *theme::ACCENT_TEXT
    };
    ui.horizontal_wrapped(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(20., 20.), egui::Sense::hover());
        icons::paint(
            ui.painter(),
            if ready { Icon::Check } else { Icon::Stats },
            rect,
            ink,
        );
        ui.label(
            egui::RichText::new(heading)
                .font(theme::semibold(theme::text::CONTROL))
                .color(ink),
        );
        if phase == Phase::Recording {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(v.clock()).color(ink).strong());
            });
        }
    });
    if v.gone {
        menu::note(ui, tr("The report is no longer on the PC."));
        if !v.can_start {
            return;
        }
    }
    if v.local && (export == Export::Pc || !v.can_start) {
        menu::note(ui, tr("Update Rubylight on your PC to record timings."));
        return;
    }
    let privacy = tr(
        "No video, sound, keystrokes or names. Runs until you stop it, for up to 30 minutes, and keeps the last 2 minutes.",
    );
    let ends = if v.local {
        tr("Device only")
    } else if v.paired() {
        tr("PC and Nightjar")
    } else {
        tr("PC only")
    };
    if v.failed {
        menu::problem(ui, tr("Couldn’t prepare the report."));
    }
    let mut primary = |ui: &mut egui::Ui, s: &str, p| {
        let icon = match p {
            Press::Start => Icon::Play,
            Press::Stop => Icon::Stop,
            Press::Download => Icon::Download,
            Press::Retry => Icon::Refresh,
            _ => Icon::Check,
        };
        action(menu::wide(ui, s, Some(icon), Tone::Primary), p);
    };
    match phase {
        Phase::Idle => {
            menu::note(
                ui,
                if v.local {
                    ends
                } else {
                    tr("Saves performance data on your PC.")
                },
            );
            menu::note(ui, privacy);
            primary(ui, tr("Start timing report"), Press::Start);
        }
        Phase::Recording => {
            menu::note(ui, ends);
            if v.consent.is_none() && !v.local && v.can_start {
                menu::question(ui, tr("Include Nightjar timings?"));
                menu::note(ui, privacy);
                primary(ui, tr("Include"), Press::Include);
                action(menu::button(ui, tr("PC only")), Press::Decline);
                action(menu::button(ui, tr("Stop timing report")), Press::Stop);
            } else {
                menu::note(
                    ui,
                    tr(
                        "Keep playing until the stream stutters, then stop here. Your game will keep running.",
                    ),
                );
                primary(ui, tr("Stop timing report"), Press::Stop);
            }
        }
        Phase::Ready => {
            if export == Export::Share && !v.local {
                menu::note(
                    ui,
                    tr(
                        "Saved on your PC under Help. You can also share the same file from this phone.",
                    ),
                );
            }
            ui.separator();
            menu::name(ui, "stream-timing.zip");
            menu::note(
                ui,
                &format!(
                    "{ends} · {} · {:.1} MiB",
                    v.clock(),
                    v.bytes as f32 / 1048576.
                ),
            );
            let minutes = v.remaining / 60_000;
            if minutes < 2 {
                menu::note(ui, tr("Removed in less than two minutes"));
            } else {
                menu::note(ui, &trf("Kept for another {} minutes", &[&minutes]));
            }
            if (1..=3).contains(&v.partial) {
                menu::note(ui, tr("No device timings."));
            } else if v.partial != 0 {
                menu::note(ui, tr("Some device timings are missing."));
            }
            if export == Export::Pc {
                menu::note(ui, tr("Ready on your PC · Help → Download report"));
            } else if v.saving {
                menu::note(ui, tr("Preparing report"));
            } else {
                primary(
                    ui,
                    if export == Export::Share {
                        tr("Share report")
                    } else {
                        tr("Save report")
                    },
                    Press::Download,
                );
            }
        }
        Phase::Failed => primary(ui, tr("Retry"), Press::Retry),
        Phase::Waiting => {
            if !v.saving {
                if v.failed {
                    primary(ui, tr("Retry"), Press::Retry);
                    if export != Export::Pc {
                        action(menu::button(ui, tr("Device only")), Press::Download);
                    }
                    if v.host_only {
                        action(menu::button(ui, tr("Save PC only")), Press::HostOnly);
                    }
                } else if v.host_only {
                    primary(ui, tr("Save PC only"), Press::HostOnly);
                }
            }
        }
        _ => {}
    }
    if !v.saving && matches!(phase, Phase::Waiting | Phase::Failed | Phase::Ready) {
        action(
            menu::wide(ui, tr("Discard"), None, Tone::Quiet),
            Press::Discard,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing_report_tv_page_focuses_the_card_on_entry() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            show(
                ui,
                View {
                    phase: Some(Phase::Ready),
                    ..Default::default()
                },
                Export::Pc,
                true,
            );
        });
        output.textures_delta.clear();
        assert!(ctx.memory(|m| m.focused().is_some()));
    }
    fn walk_tv(width: f32) {
        use egui::{Event, Key, RawInput};
        let ctx = egui::Context::default();
        let mut first = true;
        let mut view = View {
            can_start: true,
            ..Default::default()
        };
        for (phase, consent, count) in [
            (Phase::Idle, None, 1),
            (Phase::Recording, None, 3),
            (Phase::Recording, Some(true), 1),
            (Phase::Draining, Some(true), 1),
            (Phase::Waiting, Some(true), 2),
            (Phase::Preparing, Some(true), 1),
            (Phase::Failed, Some(true), 2),
            (Phase::Ready, Some(true), 1),
            (Phase::Idle, None, 1),
        ] {
            view.phase = Some(phase);
            view.consent = consent;
            view.host_only = phase == Phase::Waiting;
            let mut draw = |key: Option<Key>| {
                let mut actions = Targets::new();
                for index in 0..3 {
                    let mut input = RawInput::default();
                    if let Some(key) = key
                        && index < 2
                    {
                        input.events.push(Event::Key {
                            key,
                            physical_key: None,
                            pressed: index == 0,
                            repeat: false,
                            modifiers: Default::default(),
                        });
                    }
                    let mut output = ctx.run_ui(input, |ui| {
                        ui.set_width(width);
                        let id = ui.scope_id().with("timing-report-actions");
                        show(ui, view, Export::Pc, first);
                        let _ = ui.button("Outside the card");
                        actions = ui.data(|d| d.get_temp::<Targets>(id)).unwrap();
                    });
                    output.textures_delta.clear();
                    first = false;
                }
                assert_eq!(actions.len(), count, "{phase:?}");
                ctx.memory(|m| actions.iter().position(|(id, _)| m.has_focus(*id)))
            };
            assert_eq!(draw(None), Some(0), "{phase:?} entry");
            for index in 1..count {
                assert_eq!(draw(Some(Key::ArrowDown)), Some(index), "{phase:?} down");
            }
            for index in (0..count - 1).rev() {
                assert_eq!(draw(Some(Key::ArrowUp)), Some(index), "{phase:?} up");
            }
        }
    }
    #[test]
    fn timing_report_apple_tv_arrows_reach_every_action() {
        walk_tv(520.0)
    }
    #[test]
    fn timing_report_lg_tv_arrows_reach_every_action() {
        walk_tv(388.0)
    }
    #[test]
    fn timing_report_start_visibility_matches_collector_and_export() {
        let targets = |view: View, export: Export| {
            let ctx = egui::Context::default();
            let mut found = None;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                let id = ui.scope_id().with("timing-report-actions");
                show(ui, view, export, false);
                found = ui.data(|d| d.get_temp::<Targets>(id));
            });
            output.textures_delta.clear();
            found
        };
        // Ineligible / unattached session hides the card completely.
        assert!(targets(View::default(), Export::Save).is_none());
        // Older PC: desktop & phone show Start; TV shows upgrade note without Start.
        let older_pc = View {
            phase: Some(Phase::Idle),
            local: true,
            can_start: true,
            ..Default::default()
        };
        for export in [Export::Save, Export::Share] {
            let buttons = targets(older_pc, export).unwrap();
            assert!(buttons.iter().any(|(_, p)| *p == Some(Press::Start)));
        }
        let tv_buttons = targets(older_pc, Export::Pc).unwrap();
        assert!(!tv_buttons.iter().any(|(_, p)| *p == Some(Press::Start)));
        // Interrupted upload in Waiting offers Device only on desktop/phone, never on TV.
        let stalled = View {
            phase: Some(Phase::Waiting),
            can_start: true,
            failed: true,
            host_only: true,
            ..Default::default()
        };
        let desktop_stalled = targets(stalled, Export::Save).unwrap();
        assert!(
            desktop_stalled
                .iter()
                .any(|(_, p)| *p == Some(Press::Download))
        );
        assert!(
            desktop_stalled
                .iter()
                .any(|(_, p)| *p == Some(Press::Retry))
        );
        assert!(
            desktop_stalled
                .iter()
                .any(|(_, p)| *p == Some(Press::HostOnly))
        );
        let tv_stalled = targets(stalled, Export::Pc).unwrap();
        assert!(!tv_stalled.iter().any(|(_, p)| *p == Some(Press::Download)));
        assert!(tv_stalled.iter().any(|(_, p)| *p == Some(Press::Retry)));
    }
}
