//! Test only, never merged (#315). SDR, HDR and SDR again in one window, with the SDL Nightjar ships
//! and the renderers Nightjar makes. Copied to desktop-media/examples by layer_after_hdr.sh.
//!
//! `layer`: Nightjar's own check from `--check-metal`, in a hidden window as there.
//! `picture`: what macOS shows of four grays, before and after HDR, from a screenshot.
//! `all`: the whole `--check-metal`, only for information: it also wants a hardware decoder.
use std::ptr::null_mut;

use nightjar_desktop_media::{mac_layer, sdl, stream};
use sdl3_sys::everything::*;

const GRAYS: [u8; 4] = [48, 76, 100, 130];

unsafe fn draw(renderer: *mut SDL_Renderer) {
    unsafe {
        let (mut w, mut h) = (0, 0);
        assert!(SDL_GetCurrentRenderOutputSize(renderer, &mut w, &mut h));
        for _ in 0..12 {
            for (i, gray) in GRAYS.into_iter().enumerate() {
                let band = w as f32 / 4.0;
                let rect = SDL_FRect { x: band * i as f32, y: 0.0, w: band + 1.0, h: h as f32 };
                SDL_SetRenderDrawColor(renderer, gray, gray, gray, 255);
                SDL_RenderFillRect(renderer, &rect);
            }
            SDL_RenderPresent(renderer);
            SDL_PumpEvents();
            SDL_Delay(40);
        }
        SDL_Delay(300);
    }
}

fn shown(name: &str) -> [u8; 4] {
    let path = std::env::temp_dir().join(format!("layer-after-hdr-{name}.png"));
    let status = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-x", "-m", "-t", "png"])
        .arg(&path)
        .status()
        .expect("screencapture");
    assert!(status.success(), "screencapture: {status}");
    let image = image::open(&path).expect("the screenshot").to_rgb8();
    let (w, h) = image.dimensions();
    [0, 1, 2, 3].map(|i| image.get_pixel(w * (2 * i + 1) / 8, h / 2).0[0])
}

fn picture() {
    unsafe {
        let mut bounds = SDL_Rect::default();
        assert!(SDL_GetDisplayBounds(SDL_GetPrimaryDisplay(), &mut bounds));
        let window = SDL_CreateWindow(
            c"Layer after HDR".as_ptr(),
            bounds.w,
            bounds.h,
            SDL_WINDOW_BORDERLESS | SDL_WINDOW_ALWAYS_ON_TOP | SDL_WINDOW_HIGH_PIXEL_DENSITY,
        );
        assert!(!window.is_null(), "{}", sdl::error());
        SDL_SetWindowPosition(window, bounds.x, bounds.y);
        let mut seen = Vec::new();
        for (name, hdr) in [("sdr", false), ("hdr", true), ("sdr-again", false)] {
            sdl::set_hdr_stream(hdr);
            let renderer = sdl::create_renderer_with(window, false, false);
            assert!(!renderer.is_null() && renderer != null_mut(), "{}", sdl::error());
            let layer = std::ptr::NonNull::new(SDL_GetRenderMetalLayer(renderer)).expect("a layer");
            draw(renderer);
            let grays = shown(name);
            println!("PICTURE {name}: drawn {GRAYS:?}, shown {grays:?}, {layer:?} {:?}", mac_layer::state(layer));
            seen.push(grays);
            let _ = sdl::destroy_renderer(renderer);
        }
        SDL_DestroyWindow(window);
        // The window and nothing else was captured: every band is brighter than the one before.
        let ours = [seen[0], seen[2]].iter().all(|s| s.windows(2).all(|p| p[1] >= p[0].saturating_add(8)));
        let away = seen[0].iter().zip(seen[2]).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        let verdict = match away {
            _ if !ours => "CAN'T TELL",
            0..=1 => "SAME AFTER HDR",
            2..=3 => "NOT CLEAR",
            _ => "OTHER COLORS AFTER HDR",
        };
        println!("VERDICT picture: {verdict} (at most {away} of 255 apart)");
    }
}

fn main() {
    let what = std::env::args().nth(1).unwrap_or_default();
    if what == "all" {
        stream::check_metal();
        println!("VERDICT all: PASSED");
        return;
    }
    unsafe {
        assert!(SDL_Init(SDL_INIT_VIDEO), "{}", sdl::error());
        println!("SDL {}", SDL_GetVersion());
        if what == "picture" {
            picture();
        } else {
            let window = SDL_CreateWindow(c"Nightjar Metal check".as_ptr(), 256, 256, SDL_WINDOW_HIDDEN);
            assert!(!window.is_null(), "{}", sdl::error());
            stream::check_layer_after_hdr(window);
            println!("VERDICT layer: PASSED");
        }
        SDL_Quit();
    }
}
