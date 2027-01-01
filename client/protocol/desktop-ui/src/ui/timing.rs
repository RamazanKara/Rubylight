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

pub fn show(ui: &mut egui::Ui, v: View, export: Export) -> Option<Press> {
    if v.phase.is_none() && !v.local {
        return None;
    }
    let mut pressed = None;
    ui.add_space(theme::space::S);
    egui::Frame::new().fill(*theme::SURFACE_HIGH).stroke((1.,*theme::OUTLINE_VARIANT)).inner_margin(theme::space::M).corner_radius(theme::radius::PANEL).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y=theme::space::S;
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
        ui.horizontal_wrapped(|ui|{
            let (rect,_)=ui.allocate_exact_size(egui::vec2(20.,20.),egui::Sense::hover());
            icons::paint(ui.painter(),if ready{Icon::Check}else{Icon::Stats},rect,ink);
            ui.label(egui::RichText::new(heading).font(theme::semibold(theme::text::CONTROL)).color(ink));
            if phase==Phase::Recording{
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                    ui.label(egui::RichText::new(v.clock()).color(ink).strong());
                });
            }
        });
        if v.local && export == Export::Pc {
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
            let icon=match p {Press::Start=>Icon::Play,Press::Stop=>Icon::Stop,Press::Download=>Icon::Download,Press::Retry=>Icon::Refresh,_=>Icon::Check};
            if menu::wide(ui, s, Some(icon),Tone::Primary).clicked() {
                pressed = Some(p)
            }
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
                if v.consent.is_none() && !v.local {
                    menu::question(ui, tr("Include Nightjar timings?"));
                    menu::note(ui, privacy);
                    primary(ui, tr("Include"), Press::Include);
                    if menu::button(ui, tr("PC only")).clicked() {
                        pressed = Some(Press::Decline);
                    }
                    if menu::button(ui, tr("Stop timing report")).clicked() {
                        pressed = Some(Press::Stop);
                    }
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
                if export==Export::Share && !v.local {
                    menu::note(ui,tr("Saved on your PC under Help. You can also share the same file from this phone."));
                }
                ui.separator();
                menu::name(ui,"stream-timing.zip");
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
                if v.partial != 0 {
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
            Phase::Waiting if v.host_only => primary(ui, tr("Save PC only"), Press::HostOnly),
            _ => {}
        }
        if !v.saving
            && matches!(phase, Phase::Waiting | Phase::Failed | Phase::Ready)
            && menu::wide(ui, tr("Discard"),None,Tone::Quiet).clicked()
        {
            pressed = Some(Press::Discard);
        }
    });
    if export == Export::Share && v.phase == Some(Phase::Ready) {
        menu::note(
            ui,
            tr("Choose where to send the file. Nothing has been posted."),
        );
    }
    pressed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing_report_tv_page_focuses_the_card_on_entry() {
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(Default::default(), |ui| {
            show(
                ui,
                View {
                    phase: Some(Phase::Ready),
                    ..Default::default()
                },
                Export::Pc,
            );
        });
        assert!(ctx.memory(|m| m.focused().is_some()));
    }
}
