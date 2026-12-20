//! Unit tests for `overlay_must_run` pass-skipping rules.

use super::overlay_must_run;

#[test]
fn an_unchanged_overlay_repaints_its_shapes_without_egui() {
    assert!(!overlay_must_run(Some(7), 7, false, false, false));
}

#[test]
fn a_first_or_changed_overlay_runs_egui() {
    assert!(overlay_must_run(None, 7, false, false, false));
    assert!(overlay_must_run(Some(6), 7, false, false, false));
}

#[test]
fn a_live_screen_runs_egui_every_pass() {
    assert!(overlay_must_run(Some(7), 7, true, false, false), "the stream menu, mic-only and Remote Input");
}

#[test]
fn input_for_egui_runs_it_even_when_nothing_changed() {
    assert!(overlay_must_run(Some(7), 7, false, true, false));
}

#[test]
fn a_pass_egui_asked_to_repeat_runs_again() {
    assert!(overlay_must_run(Some(7), 7, false, false, true));
}

#[test]
fn an_unchanged_menu_on_the_kms_plane_skips_its_software_repaint() {
    use super::overlay_paint_skippable as skip;
    assert!(skip(true, Some(9), 9, false));
    assert!(!skip(false, Some(9), 9, false), "the plane lost its frame");
    assert!(!skip(true, Some(8), 9, false), "the shapes changed");
    assert!(!skip(true, None, 9, false), "nothing painted yet");
    assert!(!skip(true, Some(9), 9, true), "a texture changed");
}

#[test]
fn sdl_and_software_overlay_paint_paths_keep_font_atlas_in_sync() {
    use super::Gui;
    use egui::{Pos2, Rect, TextureId, Vec2};
    use nightjar_desktop_media::stream::kms_overlay::SoftwareCanvas;
    use sdl3_sys::everything::*;

    let mut gui = Gui::new();
    // SAFETY: software surface and renderer need no display server.
    let (surface, renderer) = unsafe {
        let surface = SDL_CreateSurface(160, 64, SDL_PIXELFORMAT_ARGB8888);
        assert!(!surface.is_null());
        let renderer = SDL_CreateSoftwareRenderer(surface);
        assert!(!renderer.is_null());
        (surface, renderer)
    };

    let run_label = |gui: &mut Gui, text: &str| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(160.0, 64.0))),
            ..Default::default()
        };
        gui.ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label(text);
            });
        })
    };

    // Pass 1: SDL overlay paint uploads the initial font atlas.
    let out1 = run_label(&mut gui, "A");
    assert!(
        out1.textures_delta.set.contains_key(&TextureId::Managed(0)),
        "first pass must upload the egui font atlas"
    );
    gui.overlay_paint(renderer, out1, 1);
    assert!(gui.textures.contains_key(&TextureId::Managed(0)));
    assert!(gui.sw_textures.get(TextureId::Managed(0)).is_some());

    // Pass 2: switching directly to software overlay paint with a new glyph emits a partial
    // font-atlas delta; sw_textures must already hold the base atlas and render non-zero pixels
    // while keeping SDL's texture table intact.
    let out2 = run_label(&mut gui, "A \u{03A9}\u{2192}");
    let delta_entries = out2
        .textures_delta
        .set
        .get(&TextureId::Managed(0))
        .expect("new glyphs must emit a partial font-atlas delta");
    assert!(
        delta_entries.iter().all(|d| d.pos.is_some()),
        "expected partial font-atlas update rather than full re-upload"
    );

    let mut buf = vec![0u8; 160 * 64 * 4];
    let canvas = SoftwareCanvas {
        pixels: buf.as_mut_ptr(),
        pitch: 160 * 4,
        width: 160,
        height: 64,
    };
    let painted = gui.overlay_paint_software_unchanged(renderer, out2, 2, false, canvas, |_| {});
    assert!(painted);
    assert!(
        buf.iter().any(|&b| b != 0),
        "software overlay pass must render non-zero pixels after SDL font-atlas upload"
    );
    assert!(
        gui.textures.contains_key(&TextureId::Managed(0)),
        "SDL font-atlas texture must remain intact after software overlay paint"
    );

    // Pass 3: switching back to SDL overlay paint keeps working without missing textures.
    let out3 = run_label(&mut gui, "A \u{03A9}\u{2192} 60 fps");
    gui.overlay_paint(renderer, out3, 3);
    assert!(gui.textures.contains_key(&TextureId::Managed(0)));

    gui.destroy();
    // SAFETY: created above and `gui.destroy()` already freed all textures on `renderer`.
    unsafe {
        SDL_DestroyRenderer(renderer);
        SDL_DestroySurface(surface);
    }
}
