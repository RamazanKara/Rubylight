//! The last group in stream diagnostics, also used in LG's stream health view.
use crate::{menu_style as menu, strings::tr, theme};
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
    menu::group(ui, |ui| {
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
        ui.label(
            egui::RichText::new(heading)
                .font(theme::semibold(theme::text::LABEL))
                .color(ink),
        );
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
            if menu::primary(ui, s, None).clicked() {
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
                menu::note(ui, &format!("{} · {}", ends, v.clock()));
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
                menu::note(
                    ui,
                    &format!(
                        "stream-timing.zip · {ends} · {} · {:.1} MiB",
                        v.clock(),
                        v.bytes as f32 / 1048576.
                    ),
                );
                menu::note(ui, &format!("{} · {}", tr("Time left"), v.left()));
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
                    if export == Export::Share {
                        menu::note(
                            ui,
                            tr("Choose where to send the file. Nothing has been posted."),
                        );
                    }
                }
            }
            Phase::Failed => primary(ui, tr("Retry"), Press::Retry),
            Phase::Waiting if v.host_only => primary(ui, tr("Save PC only"), Press::HostOnly),
            _ => {}
        }
        if !v.saving
            && matches!(phase, Phase::Waiting | Phase::Failed | Phase::Ready)
            && menu::button(ui, tr("Discard")).clicked()
        {
            pressed = Some(Press::Discard);
        }
    });
    pressed
}
