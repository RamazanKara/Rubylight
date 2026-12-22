//! The review dump: with `RUBYLIGHT_COUCH_MENU_DUMP_DIR` set, writes each
//! menu state as the viewer sees it, over a game-like picture of the full
//! target size, as PNGs named after the size and the state. The sizes are
//! 1280x720, 1280x800, 1920x1080, 2560x1080 and 3840x2160, or those in
//! `RUBYLIGHT_COUCH_MENU_DUMP_SIZES` ("1920x1080,3840x2160"). `readme.png` is
//! the picture `docs/media/build_readme_media.py` puts over the demo game.
//! Without the variable it does nothing.
use std::path::Path;

use super::super::super::model::tests::snapshot;
use super::super::super::{Applies, Availability, Control, Setting, items};
use super::*;
use rubylight_native_api::radeon::{Choice, Range};

/// A string of the host catalogue in `language`, a locale file's name.
fn catalogue(language: &str) -> impl Fn(&str) -> Option<String> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../assets/locale/{language}.json"));
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    move |key| {
        key.split('/')
            .try_fold(&json, |node, part| node.get(part))?
            .as_str()
            .map(str::to_owned)
    }
}

fn choice(options: &[&str], index: usize) -> Control {
    let options = options
        .iter()
        .map(|label| Choice {
            value: label.to_string(),
            label: label.to_string(),
        })
        .collect();
    Control::Choice { index, options }
}

/// A host with every extension row, as `language` shows it.
fn full(language: &str) -> Snapshot {
    let text = catalogue(language);
    let item = |id: &str, control| Setting {
        id: id.into(),
        label: text(&items::label_path(id)).unwrap(),
        control,
        availability: Availability::Ready,
        applies: Applies::Live,
        needs_host_control: false,
    };
    let off = text("couch_menu/off").unwrap();
    let blank = text("couch_menu/curtain_blank").unwrap();
    let mut snap = snapshot();
    snap.items = vec![
        item(items::AUDIO_NIGHT_MODE, Control::Toggle(false)),
        item(items::AUDIO_HEADPHONE_SURROUND, Control::Toggle(true)),
        item(items::PRIVACY_CURTAIN, choice(&[&off, &blank], 0)),
        item(items::SAVE_CLIP, Control::Action("30 s".into())),
        item(
            items::ENCODER_FOCUS,
            choice(&["Off", "Still areas", "Still areas and centre"], 2),
        ),
        item(
            items::SLEEP_AFTER_IDLE_MINUTES,
            Control::Integer {
                value: 15,
                range: Range {
                    min: 0,
                    max: 240,
                    step: 5,
                },
                unit: Some("min".into()),
            },
        ),
    ];
    snap
}

/// Fewer rows, as on a host where little applies.
fn usual(language: &str) -> Snapshot {
    let mut snap = full(language);
    snap.items.truncate(3);
    snap
}

fn menu(language: &str) -> Menu {
    Menu::new(super::super::super::Strings::from_lookup(catalogue(language)).unwrap())
}

/// Each state for review, by name.
pub(super) fn states(layout: Layout) -> Vec<(String, Driver)> {
    let mut out: Vec<(String, Driver)> = Vec::new();
    for language in ["en", "de"] {
        let text = catalogue(language);
        let text = |key: &str| text(&format!("couch_menu/{key}")).unwrap();
        let open = |snap| Driver::new(menu(language), snap, layout);
        let at = |snap, label: &str| {
            let mut run = open(snap);
            run.focus(label);
            run
        };
        let radeon = |label: &str| {
            let mut run = at(usual(language), &text("radeon"));
            run.nav(Nav::Accept);
            run.focus(label);
            run
        };
        let mut add = |name: &str, run| out.push((format!("{language}-{name}"), run));

        add("main", open(usual(language)));
        add(
            "full",
            at(full(language), &text("items/sleep_after_idle_minutes")),
        );
        add(
            "switch-off",
            at(usual(language), &text("items/audio_night_mode")),
        );
        add(
            "switch-on",
            at(usual(language), &text("items/audio_headphone_surround")),
        );
        add("choice", at(usual(language), "Stream preset"));
        add("end-focused", at(usual(language), &text("end_session")));
        add("radeon", radeon(&text("back")));
        add("radeon-slider", radeon("Image sharpening"));
        add("radeon-locked", radeon("Radeon Chill"));

        let mut run = at(usual(language), &text("end_session"));
        run.nav(Nav::Accept);
        add("confirm", run);
        let mut run = at(full(language), &text("close_game"));
        run.nav(Nav::Accept);
        add("confirm-full", run);

        let mut run = at(usual(language), &text("items/audio_night_mode"));
        assert!(run.nav(Nav::Accept).is_some());
        add("busy", run);
        let failed = |snap, reason: &str| {
            let mut run = at(snap, &text("items/audio_night_mode"));
            assert!(run.nav(Nav::Accept).is_some());
            run.menu.finish(Err(reason.into()));
            run
        };
        add("error", failed(usual(language), "audio device not found"));
        add(
            "error-long",
            failed(
                usual(language),
                "The host could not write its driver settings journal, so nothing was \
                 changed: access to the folder is denied. Check that the disk is not full.",
            ),
        );

        // Nothing but View: every other row is locked.
        let mut snap = usual(language);
        snap.host_control = false;
        add("no-host-control", at(snap, "Stream preset"));

        let mut snap = usual(language);
        snap.items[0].label = "Lower the volume of everything loud at night".into();
        snap.items[2].control = choice(&["A picture chosen by the owner of this PC"], 0);
        snap.commands = vec!["Start the backup of every game folder, then lock this PC".into()];
        add("long", at(snap.clone(), "Start the backup"));

        snap.commands = (1..=14).map(|i| format!("Command {i}")).collect();
        add("list-top", open(snap.clone()));
        add("list-middle", at(snap.clone(), "Command 9"));
        add("list-end", at(snap, &text("close_game")));

        let mut run = open(usual(language));
        run.nav(Nav::Down);
        run.nav(Nav::Hover { x: 0.5, y: 0.5 });
        add("mouse", run);

        // Opened with the keyboard, and by a hold in the corner.
        let mut snap = usual(language);
        snap.close = vec!["Ctrl", "Alt", "Backspace"];
        add("keyboard", open(snap.clone()));
        snap.close.clear();
        add("corner", open(snap));
    }
    // The other languages the menu speaks.
    for language in ["es", "fr", "it", "pt", "pt_BR", "sv"] {
        let run = Driver::new(menu(language), usual(language), layout);
        out.push((format!("{language}-main"), run));
    }
    out
}

/// The game behind the menu at (`x`, `y`): a dusky landscape in coarse steps,
/// so the PNGs stay small.
fn backdrop([width, height]: [u32; 2], x: u32, y: u32) -> [u8; 3] {
    let (fx, fy) = (
        (x / 32) as f32 / (width / 32) as f32,
        (y / 32) as f32 / (height / 32) as f32,
    );
    let sky = [152., 158., 170.].map(|c: f32| c - 110. * fy);
    let ground = [58., 44., 38.].map(|c: f32| c + 60. * fx - 40. * fy);
    let mix = ((fy - 0.5) * 6.).clamp(0., 1.);
    [0, 1, 2].map(|c| (sky[c] + (ground[c] - sky[c]) * mix).clamp(0., 255.) as u8)
}

/// The panel's premultiplied pixel at a stream position, or nothing.
fn over(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    let at = [x, y];
    if !(0..2).all(|i| (frame.origin[i]..frame.origin[i] + frame.size[i]).contains(&at[i])) {
        return [0; 4];
    }
    let [px, py] = [0, 1].map(|i| ((at[i] - frame.origin[i]) / frame.scale) as i32);
    pixel(frame, px, py)
}

fn composite(frame: &Frame) -> Vec<u8> {
    let [width, height] = frame.target;
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let [r, g, b, a] = over(frame, x, y);
            let below = backdrop(frame.target, x, y);
            for (panel, below) in [r, g, b].into_iter().zip(below) {
                let rest = u32::from(below) * (255 - u32::from(a)) + 127;
                rgb.push((u32::from(panel) + rest / 255).min(255) as u8);
            }
        }
    }
    rgb
}

fn write_png(path: &Path, [width, height]: [u32; 2], colour: png::ColorType, data: &[u8]) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(colour);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(data).unwrap();
}

#[test]
fn couch_menu_render_dump() {
    let Some(dir) = std::env::var_os("RUBYLIGHT_COUCH_MENU_DUMP_DIR") else {
        return;
    };
    let dir = Path::new(&dir);
    std::fs::create_dir_all(dir).unwrap();
    let sizes = std::env::var("RUBYLIGHT_COUCH_MENU_DUMP_SIZES")
        .unwrap_or_else(|_| "1280x720,1280x800,1920x1080,2560x1080,3840x2160".into());
    for size in sizes.split(',') {
        let (w, h) = size.split_once('x').unwrap();
        let layout = Layout::for_stream(w.parse().unwrap(), h.parse().unwrap()).unwrap();
        // Four threads: one alone takes longer than a test may.
        let states = std::sync::Mutex::new(states(layout).into_iter());
        let next = || states.lock().unwrap().next();
        let largest = std::sync::Mutex::new((std::time::Duration::ZERO, 0));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while let Some((name, run)) = next() {
                        let started = Instant::now();
                        let frame = run.frame();
                        let took = started.elapsed();
                        let path = dir.join(format!("{size}-{name}.png"));
                        write_png(&path, frame.target, png::ColorType::Rgb, &composite(&frame));
                        let mut largest = largest.lock().unwrap();
                        *largest = (largest.0.max(took), largest.1.max(frame.rgba.len()));
                    }
                });
            }
        });
        let (slowest, bytes) = largest.into_inner().unwrap();
        println!("{size}: at most {slowest:?} and {bytes} bytes for a drawing");
    }
    // Only the panel, straight alpha, for a picture put together elsewhere.
    let layout = Layout::for_stream(1600, 1000).unwrap();
    let mut run = Driver::new(menu("en"), usual("en"), layout);
    run.focus("Headphone surround");
    let frame = run.frame();
    let mut rgba = Vec::new();
    for y in 0..1000 {
        for x in 0..1600 {
            let [r, g, b, a] = over(&frame, x, y);
            let straight = |c: u8| (u32::from(c) * 255 / u32::from(a).max(1)).min(255) as u8;
            rgba.extend([straight(r), straight(g), straight(b), a]);
        }
    }
    write_png(
        &dir.join("readme.png"),
        [1600, 1000],
        png::ColorType::Rgba,
        &rgba,
    );
}
