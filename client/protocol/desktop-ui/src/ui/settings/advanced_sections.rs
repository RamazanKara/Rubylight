//! Settings rows for Advanced and Debug sections.

use super::*;

pub(super) fn draw_advanced_sections(
    ui: &mut Ui,
    commands: &mut Vec<Command>,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    ctx: &mut SectionsCtx<'_, '_>,
) {
    let layered = ctx.layered;
    let links = &mut *ctx.links;
    let pace_pcs = ctx.pace_pcs;
    let test_pc = &mut *ctx.test_pc;
    let game_info_keys = &mut *ctx.game_info_keys;
    let mut open_page = ctx.open_page;
    let gpu_decoder_error = ctx.gpu_decoder_error.as_ref();
    rows.section(ui, en("Advanced"));
    // Windows PCs with two GPUs, for the whole app, not a PC or a profile.
    #[cfg(windows)]
    if let Some((power_saving_name, high_performance_name)) = (crate::platform_hooks::hooks().gpu_pair)().filter(|_| !layered) {
        setting_row(ui, s, rows, &["graphics_card"], "Graphics card", "Choose which GPU decodes and renders streams on dual-GPU Windows PCs. Automatic lets Windows decide.", |ui, s| {
            use crate::config::GraphicsCard;
            let name = |choice: GraphicsCard| match choice {
                GraphicsCard::Automatic => tr(choice.label()).to_owned(),
                GraphicsCard::PowerSaving => format!("{} ({})", tr(choice.label()), power_saving_name),
                GraphicsCard::HighPerformance => format!("{} ({})", tr(choice.label()), high_performance_name),
            };
            Combo::from_id_salt("graphics_card")
                .selected_text(name(s.graphics_card))
                .show_ui(ui, |ui| {
                    for choice in GraphicsCard::ALL {
                        ui.selectable_value(&mut s.graphics_card, choice, name(choice));
                    }
                })
                .response
        });
    }
    // Linux only (Windows draws with Direct3D 11), and for the whole app, not a PC or a profile.
    if cfg!(target_os = "linux") && !layered {
        setting_row(ui, s, rows, &["renderer"], "Renderer", "OpenGL cannot play HDR, upscaling, PyroWave, or 4:4:4 streams. Leave on Automatic to switch to Vulkan automatically when needed.", |ui, s| {
            Combo::from_id_salt("renderer")
                .selected_text(tr(s.renderer.label()))
                .show_ui(ui, |ui| {
                    for choice in crate::config::Renderer::ALL {
                        ui.selectable_value(&mut s.renderer, choice, tr(choice.label()));
                    }
                })
                .response
        });
    }
    // Linux only, for the whole app: a console or kiosk box draws straight to the display (`kms`).
    if cfg!(target_os = "linux") && !layered {
        setting_row(ui, s, rows, &["display_output"], "Display output", "Choose desktop window or direct display output (KMS) when no desktop session is running. Applies on next launch.", |ui, s| {
            Combo::from_id_salt("display_output")
                .selected_text(tr(s.display_output.label()))
                .show_ui(ui, |ui| {
                    for choice in crate::config::DisplayOutput::ALL {
                        ui.selectable_value(&mut s.display_output, choice, tr(choice.label()));
                    }
                })
                .response
        });
        // Only a stream drawn straight to the display has planes (kms::renderer_for).
        if s.display_output == crate::config::DisplayOutput::Desktop {
            unused_with(rows, tr(s.display_output.label()));
        }
        setting_row(ui, s, rows, &["video_planes"], "Video planes", "Present video directly on a dedicated hardware display plane with HDR and zero copy. Off falls back to normal rendering.", |ui, s| {
            toggle(ui, &mut s.video_planes)
        });
        setting_row(ui, s, rows, &["high_performance_gpu_power"], "High-performance AMD GPU mode", "Locks an AMD GPU to high clocks during streams to prevent frame spikes. Uses more power and battery; applies on next stream.", |ui, s| {
            toggle(ui, &mut s.high_performance_gpu_power)
        });
    }
    rows.group(en("Compatibility"));
    setting_row(ui, s, rows, &["sops"], "Optimize game settings (SOPS)", "Allow the PC to adjust in-game settings for streaming. Turn off if you want games to keep your own graphics settings.", |ui, s| toggle(ui, &mut s.sops));
    setting_row(ui, s, rows, &["decode_queue_frames"], "Decoder queue limit", "Max frames buffered before dropping when decoding falls behind. Lower values prevent growing lag on slow devices at the cost of extra stutter.", |ui, s| {
        let current = decode_queue_choice(s.decode_queue_frames);
        Combo::from_id_salt("decode-queue-frames").selected_text(decode_queue_name(current)).show_ui(ui, |ui| {
            for frames in DECODE_QUEUE_CHOICES {
                if ui.selectable_label(current == frames, decode_queue_name(frames)).clicked() {
                    s.decode_queue_frames = frames;
                }
            }
        }).response
    });
    // The player's own keys for SteamGridDB and IGDB, for the whole app: kept apart from the
    // settings (`crate::game_info`), taken in when a field is left.
    if !layered {
        rows.group(en("Artwork and game info"));
        let mut left = false;
        let mut key_field = |ui: &mut Ui, value: &mut String| {
            let response = ui
                .scope(|ui| {
                    ui.visuals_mut().widgets.inactive.bg_stroke =
                        Stroke::new(1.0, *OUTLINE_VARIANT);
                    ui.add(
                        egui::TextEdit::singleline(value)
                            .desired_width(280.0)
                            .char_limit(200)
                            .font(regular(text::BODY))
                            .hint_text(tr("Not set")),
                    )
                })
                .inner;
            left |= response.lost_focus();
            response
        };
        rows.action("steamgriddb_key");
        setting_row(ui, s, rows, &[], "SteamGridDB API key", "Fetch missing cover art from SteamGridDB (sends game names). Leave empty to use only covers from your PC.", |ui, _| {
            key_field(ui, &mut game_info_keys.steamgriddb)
        });
        rows.action("igdb_client_id");
        setting_row(ui, s, rows, &[], "IGDB client ID", "Fetch genres, themes, and playtimes from IGDB using a Twitch developer app (sends game names).", |ui, _| {
            key_field(ui, &mut game_info_keys.igdb_client_id)
        });
        rows.action("igdb_client_secret");
        // Game facts need both: the secret does nothing until the client ID is set.
        rows.applies(!game_info_keys.igdb_client_id.trim().is_empty(), || trf("Not used without {}", &[&tr("IGDB client ID")]));
        rows.held = !game_info_keys.igdb_client_secret.trim().is_empty();
        setting_row(ui, s, rows, &[], "IGDB client secret", "Client secret paired with your IGDB client ID above.", |ui, _| {
            key_field(ui, &mut game_info_keys.igdb_client_secret)
        });
        if left {
            let trimmed = nightjar_policy::game_info::job::Keys {
                steamgriddb: game_info_keys.steamgriddb.trim().to_owned(),
                igdb_client_id: game_info_keys.igdb_client_id.trim().to_owned(),
                igdb_client_secret: game_info_keys.igdb_client_secret.trim().to_owned(),
            };
            commands.push(Command::SetGameInfoKeys(trimmed));
        }
    }
    rows.section(ui, en("Debug"));
    // Android's main rows first, in its order.
    setting_row(ui, s, rows, &["error_correction"], "Error correction (FEC)", "Extra recovery data sent to repair lost packets (shares your video bitrate). Try Automatic if the picture breaks up often.", |ui, s| {
        Combo::from_id_salt("error-correction")
            .selected_text(error_correction_name(s.error_correction))
            .show_ui(ui, |ui| {
                let fixed = ErrorCorrection::PERCENTAGES.map(ErrorCorrection::Percent);
                for mode in [ErrorCorrection::Host, ErrorCorrection::Auto].into_iter().chain(fixed) {
                    ui.selectable_value(&mut s.error_correction, mode, error_correction_name(mode));
                }
            }).response
    });
    // One switch for both stored fields, as on Android; either one on reads On.
    setting_row(ui, s, rows, &["tell_host_wireless", "tell_host_link_speed"], "Report network type to PC", "Share Wi-Fi status and Ethernet speed with the PC so packet pacing tunes immediately. Turn off only for troubleshooting.", |ui, s| {
        let mut on = s.tell_host_wireless || s.tell_host_link_speed;
        let response = toggle(ui, &mut on);
        if on != (s.tell_host_wireless || s.tell_host_link_speed) {
            s.tell_host_wireless = on;
            s.tell_host_link_speed = on;
        }
        response
    });
    // The engine sets socket and thread priorities on Linux and thread priorities on Windows.
    if cfg!(any(target_os = "linux", windows)) {
        setting_row(ui, s, rows, &["network_priority"], "Prioritize stream traffic", "Give streaming threads and network traffic higher OS priority. Turn off only for troubleshooting.", |ui, s| {
            toggle(ui, &mut s.network_priority)
        });
    }
    setting_row(ui, s, rows, &["unbatched_input"], "Unbatched mouse and pen input", "Send mouse and pen events immediately instead of batching for lower latency. High-polling mice use slightly more CPU and bandwidth.", |ui, s| {
        toggle(ui, &mut s.unbatched_input)
    });
    rows.group(en("PyroWave"));
    if let Some(reason) = &gpu_decoder_error {
        rows.note(trf("GPU decoding isn’t available here: {}", &[reason]), *WARN);
    }
    setting_row(ui, s, rows, &["pyrowave_decoder"], "PyroWave decoder", if cfg!(target_os = "macos") { en("Choose CPU or GPU PyroWave decoding. On macOS, GPU requires Apple silicon and macOS 26+; leave on CPU unless CPU decoding cannot keep up.") } else { en("Choose GPU or CPU PyroWave decoding. GPU gives lower latency; switch to CPU if GPU decoding is unavailable.") }, |ui, s| {
        Combo::from_id_salt("pyrowave-decoder")
            .selected_text(tr(s.pyrowave_decoder.label()))
            .show_ui(ui, |ui| {
                for mode in [crate::config::PyroWaveDecoder::Cpu, crate::config::PyroWaveDecoder::Gpu] {
                    ui.selectable_value(&mut s.pyrowave_decoder, mode, tr(mode.label()));
                }
            })
            .response
    });
    rows.group(en("Decoder"));
    rows.when(!s.codec.is_pyrowave());
    setting_row(ui, s, rows, &["decoder"], "Video decoding", "Automatic uses hardware GPU decoding with automatic fallback. Software forces CPU decoding.", |ui, s| {
        Combo::from_id_salt("decoder")
            .selected_text(decoder_name(s.decoder))
            .show_ui(ui, |ui| {
                for decoder in [DecoderPreference::Auto, DecoderPreference::Software] {
                    ui.selectable_value(&mut s.decoder, decoder, decoder_name(decoder));
                }
            })
            .response
    });
    rows.always();
    // Vulkan video is Linux's.
    if cfg!(target_os = "linux") {
        if s.decoder == DecoderPreference::Software {
            unused_with(rows, decoder_name(s.decoder));
        }
        setting_row(ui, s, rows, &["vulkan_video_first"], "Vulkan video first", "Prefer Vulkan Video over VAAPI on Linux. Leave off: VAAPI is zero-copy and recovers from packet loss without full keyframes.", |ui, s| {
            toggle(ui, &mut s.vulkan_video_first)
        });
        if s.decoder == DecoderPreference::Software {
            unused_with(rows, decoder_name(s.decoder));
        }
        setting_row(ui, s, rows, &["vulkan_rfi"], "Vulkan video recovery", "Troubleshooting: use reference-frame invalidation with Vulkan Video to recover from packet loss without full keyframes.", |ui, s| {
            toggle(ui, &mut s.vulkan_rfi)
        });
    }
    // VideoToolbox is macOS's hardware decoder.
    if cfg!(target_os = "macos") {
        if s.decoder == DecoderPreference::Software {
            unused_with(rows, decoder_name(s.decoder));
        }
        setting_row(ui, s, rows, &["videotoolbox_rfi"], "VideoToolbox recovery", "Troubleshooting: use reference-frame invalidation with VideoToolbox to recover from packet loss without full keyframes.", |ui, s| {
            toggle(ui, &mut s.videotoolbox_rfi)
        });
    }
    rows.group("");
    // Automatic draws the PC's cursor here as well, and without it stays Captured.
    if s.mouse_mode == MouseMode::Capture {
        unused_with(rows, mouse_name(s.mouse_mode));
    }
    setting_row(ui, s, rows, &["cursor_shapes"], "Local cursor", "Render the mouse cursor locally in Desktop pointer and Automatic modes for zero cursor lag.", |ui, s| {
        toggle(ui, &mut s.cursor_shapes)
    });
    rows.group(en("Diagnostics"));
    // Where a PC measures it, or a pace was saved; a PC's own page also has it.
    if let Some(pc) = network_test_pc(pace_pcs, *test_pc) {
        let pace = pc.record.pace.as_ref();
        if let Some(pace) = pace {
            rows.note(trf("{} Mbps · {}", &[&pace.pace_mbps, &if pace.qualified { tr("confirmed") } else { tr("best available") }]), *ON_SURFACE_VARIANT);
        }
        rows.action("pyrowave_pace");
        rows.room((if pace_pcs.len() > 1 { TEST_PC_W } else { 0.0 }) + (if pace.is_some() { 80.0 } else { 0.0 }));
        setting_row(ui, s, rows, &[], "PyroWave pace calibration", "Measures and saves the fastest safe PyroWave packet pace for your network (useful for USB Ethernet docks). Takes 1-3 minutes.", |ui, _| {
            let online = pc.reach == Reach::Online;
            let mut action = None;
            if online && pc.info.as_ref().is_some_and(|i| i.pyrowave_burst_probe) {
                let button = quiet_button(ui, "Calibrate");
                if button.clicked() { commands.push(Command::NetworkTest { host: pc.id, calibrate: true }); }
                action = Some(button);
            } else if !online {
                action = Some(offline(ui));
            }
            if pace.is_some() {
                let clear = text_button(ui, "Clear");
                if clear.clicked() { commands.push(Command::ClearPace(pc.id)); }
                action.get_or_insert(clear);
            }
            if pace_pcs.len() > 1 { test_pc_choice(ui, "pace-pc", pace_pcs, pc, test_pc); }
            action.unwrap_or_else(|| offline(ui))
        });
    }
    if !layered {
        setting_row(ui, s, rows, &["post_stream_decode_time"], "Post-stream decode summary", "Show this device's average video decode time when a stream ends (decoding time only, not total latency).", |ui, s| {
            toggle(ui, &mut s.post_stream_decode_time)
        });
        rows.action("latency_benchmark");
        setting_row(ui, s, rows, &[], "Latency benchmark", "Benchmark this device's local video decode and display latency without connecting to a PC.", |ui, _| {
            let button = quiet_button(ui, "Open");
            if button.clicked() { open_page = Some(Screen::LatencyBenchmark); }
            links.push(("latency-benchmark-link", button.clone()));
            button
        });
        rows.action("export_latency_csv");
        setting_row(ui, s, rows, &[], "Export latency CSV", "Export the latest latency benchmark results as a CSV file.", |ui, _| {
            let button = quiet_button(ui, "Export");
            if button.clicked() { commands.push(Command::ExportLatencyCsv); }
            button
        });
    }
    ctx.open_page = open_page;
}
