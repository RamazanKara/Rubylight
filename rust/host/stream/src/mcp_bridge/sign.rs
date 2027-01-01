//! An independent notice on the owner's desktop, away from the browser and the tray.
//! Only the End button takes pointer input. No request or grant is decided here.

#[cfg(windows)]
mod windows;

use super::Host;
use butterpollo_session::assist::AccessSign;
use std::sync::Arc;
#[cfg(not(target_os = "macos"))]
use std::time::Duration;

#[cfg(target_os = "macos")]
pub(super) fn show(_: &Arc<Host>, _: bool) -> Option<AccessSign> {
    None
}

#[cfg(not(target_os = "macos"))]
pub(super) fn show(host: &Arc<Host>, control: bool) -> Option<AccessSign> {
    let (ready, receive) = std::sync::mpsc::sync_channel(1);
    let locale = host.config.try_read().ok()?.get("locale", "en").to_owned();
    let host = Arc::downgrade(host);
    std::thread::Builder::new()
        .name("rubylight-access".into())
        .spawn(move || {
            #[cfg(windows)]
            let Some(mut window) = windows::Notice::open(control, &locale) else {
                return;
            };
            #[cfg(target_os = "linux")]
            let Some(mut window) = linux_notice(&host, control, &locale) else {
                return;
            };
            let (sign, pulse) = AccessSign::shown();
            if ready.send(sign).is_err() {
                return;
            }
            while host.strong_count() > 0 && window.visible() && pulse.beat() {
                std::thread::sleep(Duration::from_millis(40));
            }
        })
        .ok()?;
    receive.recv_timeout(Duration::from_secs(2)).ok()
}

#[cfg(target_os = "linux")]
fn notice_output(mut active: impl Iterator<Item = Option<String>>) -> Option<String> {
    match active.next() {
        None => Some(String::new()),
        Some(Some(name))
            if active.next().is_none() && !name.is_empty() && !name.starts_with("window:") =>
        {
            Some(name)
        }
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn linux_notice(
    host: &std::sync::Weak<Host>,
    control: bool,
    locale: &str,
) -> Option<butterpollo_win_io::input::agent::notice::Notice> {
    use butterpollo_win_io::input::agent::{Target, notice::Notice};
    // The player can see the same notice as the desktop owner. Keep both
    // scopes on one identified output, including on each visibility check.
    let host = host.clone();
    let output = move || {
        let h = host.upgrade()?;
        let sessions = h.sessions.lock().ok()?;
        notice_output(
            sessions
                .active
                .values()
                .map(|session| session.output.read().ok().map(|output| output.clone())),
        )
    };
    let target = Target::find(&output()?).ok()?;
    let name = target.name.clone();
    let private = move || output().is_some_and(|current| current.is_empty() || current == name);
    if !private() {
        return None;
    }
    let scale = target.pixels.0 as f32 / target.monitor.width as f32;
    let dark =
        !std::env::var("GTK_THEME").is_ok_and(|theme| theme.to_ascii_lowercase().contains("light"));
    let image = NoticeImage::draw(control, dark, scale, locale);
    Notice::open(
        target,
        image.width,
        image.height,
        image.button,
        &image.pixels,
        private,
    )
    .ok()
}

#[cfg(any(test, not(target_os = "macos")))]
struct NoticeImage {
    width: u32,
    height: u32,
    button: u32,
    // Little-endian BGRX for both native window implementations.
    pixels: Vec<u8>,
}

#[cfg(any(test, not(target_os = "macos")))]
impl NoticeImage {
    fn draw(control: bool, dark: bool, scale: f32, locale: &str) -> Self {
        use butterpollo_input_policy::couch_menu::font::{Type, Weight};
        let scale = scale.clamp(1.0, 4.0);
        let unit = |n: f32| (scale * n).round() as u32;
        let (paper, ink, muted, edge, button_ink) = if dark {
            (
                [28, 27, 34],
                [255, 253, 255],
                [227, 222, 230],
                [85, 78, 94],
                [255, 174, 181],
            )
        } else {
            (
                [255, 255, 255],
                [27, 25, 31],
                [66, 62, 72],
                [189, 183, 195],
                [149, 18, 53],
            )
        };
        let product = Type::new(Weight::Bold, 14.0 * scale);
        let text = Type::new(Weight::Semibold, 14.0 * scale);
        let (scope, end) = crate::couch_menu::assistant_notice(locale, control);
        let scope = scope.as_str();
        let end = end.as_str();
        let x = unit(30.0);
        let middle = x + product.width("Rubylight").ceil() as u32 + unit(10.0);
        let button = middle + text.width(scope).ceil() as u32 + unit(15.0);
        let width = button + unit(58.0).max(product.width(end).ceil() as u32 + unit(24.0));
        let height = unit(44.0);
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let dot = if control {
            [227, 73, 91]
        } else {
            [14, 160, 119]
        };
        for y in 0..height {
            for x in 0..width {
                let rgb = if x == 0 || x == width - 1 || y == 0 || y == height - 1 || x == button {
                    edge
                } else if (x.abs_diff(unit(16.0)).pow(2) + y.abs_diff(height / 2).pow(2))
                    <= unit(4.0).pow(2)
                {
                    dot
                } else {
                    paper
                };
                let offset = ((y * width + x) * 4) as usize;
                pixels[offset..offset + 4].copy_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
            }
        }
        let baseline = (height as f32 + 10.0 * scale) / 2.0;
        for (face, label, left, rgb) in [
            (product, "Rubylight", x as f32, ink),
            (text, scope, middle as f32, muted),
            (
                product,
                end,
                (width + button) as f32 / 2.0 - product.width(end) / 2.0,
                button_ink,
            ),
        ] {
            face.draw(label, [left, baseline], |x, y, c| {
                if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                    return;
                }
                let offset = (y as usize * width as usize + x as usize) * 4;
                for i in 0..3 {
                    pixels[offset + i] =
                        ((1.0 - c) * paper[2 - i] as f32 + c * rgb[2 - i] as f32).round() as u8;
                }
            });
        }
        Self {
            width,
            height,
            button,
            pixels,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn corner_sign_follows_one_streamed_desktop_for_measurements_or_control() {
        let output =
            |names: &[&str]| notice_output(names.iter().map(|name| Some(name.to_string())));
        assert_eq!(output(&[]).as_deref(), Some(""));
        assert_eq!(output(&["DP-1"]).as_deref(), Some("DP-1"));
        assert!(output(&["window:1"]).is_none());
        assert!(output(&[""]).is_none());
        assert!(output(&["DP-1", "DP-2"]).is_none());
        assert!(notice_output([None].into_iter()).is_none());
    }

    #[test]
    fn corner_sign_gives_every_translated_end_button_room() {
        for locale in ["de", "es", "fr", "it", "pt", "pt_BR", "sv"] {
            for control in [true, false] {
                let (scope, end) = crate::couch_menu::assistant_notice(locale, control);
                assert_ne!(end, "End");
                assert_ne!(scope, crate::couch_menu::assistant_notice("en", control).0);
                for scale in [1.0, 1.5] {
                    let picture = NoticeImage::draw(control, true, scale, locale);
                    assert!(picture.width as f32 <= 400.0 * scale, "{locale}: {scope}");
                    assert!((picture.width - picture.button) as f32 >= 58.0 * scale);
                }
            }
        }
    }

    #[test]
    fn corner_sign_fits_and_only_end_is_a_target() {
        for (name, dark) in [("dark", true), ("light", false)] {
            for (pct, scale) in [(100, 1.0), (150, 1.5)] {
                for (mode, control) in [("control", true), ("measurements", false)] {
                    let picture = NoticeImage::draw(control, dark, scale, "en");
                    assert!(picture.width <= 400 * pct / 100);
                    assert!(picture.height >= 44 * pct / 100);
                    assert!(picture.width - picture.button >= 44 * pct / 100);
                    assert_eq!(
                        picture.pixels.len(),
                        (picture.width * picture.height * 4) as usize
                    );
                    if let Some(dir) = std::env::var_os("RUBYLIGHT_SIGN_SHOTS") {
                        let path = std::path::PathBuf::from(dir).join(format!(
                            "sign-{mode}-{name}-{pct}-{}x{}.bgra",
                            picture.width, picture.height
                        ));
                        std::fs::write(path, picture.pixels).unwrap();
                    }
                }
            }
        }
    }
}
