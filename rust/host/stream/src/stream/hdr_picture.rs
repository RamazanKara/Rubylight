//! Reading a game's picture as HDR10 although Windows calls it ordinary
//! (`butterpollo_media_policy::hdr_picture`), for games that switch HDR on through the graphics
//! card's own interface.
//!
//! The player chooses it: the `hdr_picture` setting, or the Stream Doctor's remedy for the
//! running stream ([`Session::reads_hdr10`]). Only the game's own fullscreen picture is
//! relabelled, never the desktop or a launcher, whose white would become 10000 nits, and only
//! from a real display in HDR: on any other the game's picture is ordinary. Without the
//! choice, and for the known games only, a check looks at a few rows about once a second and
//! suggests it. An SDR stream without the choice does none of this.
use crate::state::{Session, Shared};
use butterpollo_config::config::Config;
use butterpollo_media_policy::hdr_picture::{self, Check, Look, Verdict};
use butterpollo_win_graphics::{
    capture::{Display, GpuImage, Pixel, Rows},
    foreground::{self, Tracker},
};
use std::sync::{Arc, Mutex, PoisonError, Weak, mpsc};
use std::time::{Duration, Instant};

/// The session warning that the game's picture looks like HDR10.
pub(crate) const LOOKS_HDR10: &str = "hdr_picture_unlabelled";
/// The session warning that the game keeps its HDR switch grey on this virtual display.
pub(crate) const NEEDS_DISPLAY: &str = "hdr_needs_real_display";

/// How often the game in front is looked up: the choice follows it, the check needs it rarely.
const FOLLOW: Duration = Duration::from_millis(100);
const WATCH: Duration = Duration::from_secs(1);
/// Between two pictures the check reads.
const SAMPLE: Duration = Duration::from_secs(1);
/// How long the display's kind is kept: asking Windows for it takes milliseconds.
const DISPLAY_KEPT: Duration = Duration::from_secs(5);

/// What is on the streamed display.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Scene {
    /// The display this was looked up for, by its Windows name.
    display: String,
    /// The fullscreen game in front: its program and process.
    front: Option<(String, u32)>,
    /// It, or the app the stream launched, is one of [`hdr_picture::GAMES`].
    known: bool,
    /// The display is a real one. Asked of Windows only when [`Scene::asks_kind`]; `None` also
    /// while Windows does not say.
    real_display: Option<bool>,
}

impl Scene {
    /// Whether the display's kind matters: for a known game, and for any game the player has
    /// read as HDR10, which only a real display can show.
    fn asks_kind(&self, chosen: bool) -> bool {
        self.known || (chosen && self.front.is_some())
    }

    /// This scene while the stream still shows its display, else nothing: a stream moves to
    /// another display when its monitor is unplugged.
    fn on(self, display: &str) -> Self {
        if self.display == display {
            self
        } else {
            Self::default()
        }
    }
}

/// Looks the scene up on a thread of its own: enumerating windows, programs and displays never
/// runs on the encode thread.
struct Scout {
    requests: Option<mpsc::SyncSender<(Shared, Display, bool)>>,
    scene: Arc<Mutex<Scene>>,
}

impl Scout {
    fn new() -> Self {
        let scene = Arc::new(Mutex::new(Scene::default()));
        let (requests, receiver) = mpsc::sync_channel::<(Shared, Display, bool)>(1);
        let shared = scene.clone();
        let started = std::thread::Builder::new()
            .name("hdr-picture".into())
            .spawn(move || {
                let tracker = Tracker::default();
                let mut kind: Option<(String, Instant, Option<bool>)> = None;
                while let Ok((h, display, chosen)) = receiver.recv() {
                    let Some(mut found) = look(&h, &tracker, &display) else {
                        continue;
                    };
                    if found.asks_kind(chosen) {
                        let name = &display.display_name;
                        let fresh = kind.as_ref().is_some_and(|(of, at, real)| {
                            of == name && real.is_some() && at.elapsed() < DISPLAY_KEPT
                        });
                        if !fresh {
                            let real = butterpollo_win_display::display::is_real(name);
                            kind = Some((name.clone(), Instant::now(), real));
                        }
                        found.real_display = kind.as_ref().and_then(|(_, _, real)| *real);
                    }
                    *shared.lock().unwrap_or_else(PoisonError::into_inner) = found;
                }
            })
            .is_ok();
        Self {
            requests: started.then_some(requests),
            scene,
        }
    }

    fn ask(&self, h: &Shared, display: &Display, chosen: bool) {
        if let Some(requests) = &self.requests {
            let _ = requests.try_send((h.clone(), display.clone(), chosen));
        }
    }

    fn scene(&self) -> Scene {
        self.scene
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The scene now, `None` while another thread holds the running app.
fn look(h: &Shared, tracker: &Tracker, display: &Display) -> Option<Scene> {
    let app = h.try_current_app()?;
    let running = app.as_ref().map(|app| app.id);
    let owned = app
        .as_ref()
        .and_then(|app| app.child.as_ref())
        .and_then(|child| child.process_ids().ok())
        .unwrap_or_default();
    drop(app);
    let front = tracker
        .poll_process(&owned, display)
        .filter(|(program, _)| !opens_games(program));
    let launched = running.is_some_and(|id| {
        h.apps
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|app| app.id() == id)
            .is_some_and(|app| butterpollo_session::native::card_hdr_game(app).is_some())
    });
    let known = launched
        || front
            .as_ref()
            .is_some_and(|(program, _)| hdr_picture::known(None, Some(program), "").is_some());
    Some(Scene {
        display: display.display_name.clone(),
        front,
        known,
        real_display: None,
    })
}

/// Whether `program` is a launcher: its fullscreen window is ordinary sRGB, before and after the
/// game.
fn opens_games(program: &str) -> bool {
    let name = program.rsplit(['\\', '/']).next().unwrap_or(program);
    butterpollo_session::launcher_prompt::launcher_of(name).is_some()
        || name
            .get(..9)
            .is_some_and(|start| start.eq_ignore_ascii_case("playnite."))
        || name.eq_ignore_ascii_case("playcaddy.exe")
}

/// A stream's reading of its game's picture. It lives in the stream's
/// [`Enhancer`](crate::nvidia_enhance::Enhancer), which hands every picture to the encoder.
#[derive(Default)]
pub(crate) struct Picture {
    scout: Option<Scout>,
    due: Option<Instant>,
    scene: Scene,
    /// The game is in front this very moment.
    in_front: bool,
    /// The setting as last read, so that a change of it, and only that, overrules the player's
    /// live choice.
    configured: Option<bool>,
    /// The last picture relabelled and its copy: the encoder sees a repeat as the same picture.
    labelled: Option<(Weak<GpuImage>, Arc<GpuImage>)>,
    reading: bool,
    check: Check,
    rows: Rows,
    sample_due: Option<Instant>,
    rows_failed: bool,
}

impl Picture {
    /// Follows the setting, the game in front and, without the choice, the check. Once for each
    /// picture, before [`Self::apply`].
    pub(crate) fn look(&mut self, h: &Shared, s: &Session, config: &Config, image: &GpuImage) {
        let configured = hdr_picture::chosen(config);
        if self.configured != Some(configured) {
            self.configured = Some(configured);
            s.set_reads_hdr10(configured);
        }
        let chosen = s.reads_hdr10();
        if !s.config.hdr && !(chosen && s.config.sdr_tone_map) {
            return;
        }
        let now = Instant::now();
        let display = &image.gpu.display;
        if !self.scene.display.is_empty() && self.scene.display != display.display_name {
            self.scene = Scene::default();
            self.due = None;
        }
        if self.due.is_none_or(|due| now >= due) {
            self.due = Some(now + if chosen { FOLLOW } else { WATCH });
            let scout = self.scout.get_or_insert_with(Scout::new);
            scout.ask(h, display, chosen);
            let scene = scout.scene().on(&display.display_name);
            if scene.front.as_ref().map(|(program, _)| program)
                != self.scene.front.as_ref().map(|(program, _)| program)
                && scene.front.is_some()
            {
                // Another game: what the last one showed says nothing about it.
                self.check = Check::default();
                s.launch.warnings.clear(LOOKS_HDR10);
            }
            self.scene = scene;
            if hdr_picture::needs_real_display(
                s.config.hdr,
                butterpollo_media_policy::nvidia_enhance::rtx_hdr_runs(config),
                self.scene.known,
                self.scene.real_display,
            ) {
                s.launch.warnings.set(
                    NEEDS_DISPLAY,
                    "This game only offers HDR on a real HDR display, not on a virtual one. Open the game in the library to play it on a connected HDR display.",
                );
            } else {
                s.launch.warnings.clear(NEEDS_DISPLAY);
            }
        }
        self.in_front = chosen
            && self
                .scene
                .front
                .as_ref()
                .is_some_and(|(_, pid)| foreground::process() == Some(*pid));
        if hdr_picture::check_applies(
            self.scene.known,
            chosen,
            self.scene.real_display == Some(true),
            image.gpu.display_in_hdr(),
            image.gpu.vendor,
        ) {
            self.sample(s, image, now);
        } else {
            s.launch.warnings.clear(LOOKS_HDR10);
        }
    }

    fn sample(&mut self, s: &Session, image: &GpuImage, now: Instant) {
        // Scene tracking and display warnings still run. Only the pixel
        // sampler requires the original desktop texture.
        #[cfg(windows)]
        if image.direct_rgb().is_some() {
            return;
        }
        if self.rows_failed || self.scene.front.is_none() {
            return;
        }
        let read = if self.rows.pending() {
            self.rows.read(&image.gpu)
        } else if self.sample_due.is_none_or(|due| now >= due) {
            self.sample_due = Some(now + SAMPLE);
            self.rows.copy(image).map(|_| None)
        } else {
            return;
        };
        let pixels = match read {
            Ok(Some(pixels)) => pixels,
            Ok(None) => return,
            Err(error) => {
                // A lost device ends the capture by itself; the check is not worth a retry.
                self.rows_failed = true;
                tracing::debug!(%error, "the picture check cannot read the capture");
                return;
            }
        };
        self.check
            .observe(&pixels, image.gpu.sdr_white_nits() / 80.);
        match self.check.verdict() {
            Verdict::LooksHdr10 => s.launch.warnings.set(
                LOOKS_HDR10,
                "This game's picture looks like HDR10, but Windows reports an ordinary one. If its colours look washed out, set \"HDR picture\" to \"Read as HDR10\" for this game.",
            ),
            Verdict::Ordinary => s.launch.warnings.clear(LOOKS_HDR10),
            Verdict::Unsure => {}
        }
    }

    /// Whether `image` is read as HDR10.
    pub(crate) fn reads(&self, s: &Session, image: &GpuImage) -> bool {
        hdr_picture::reads_as_hdr10(Look {
            chosen: s.reads_hdr10(),
            fp16: image.pixel == Pixel::RgbaF16,
            game_in_front: self.in_front,
            carries_hdr: s.hdr_active() || s.config.sdr_tone_map,
            real_display: self.scene.real_display,
            windows_hdr: image.gpu.display_in_hdr(),
        })
    }

    /// The picture to encode for `image`, and whether it is read another way than the last one.
    pub(crate) fn apply(&mut self, s: &Session, image: Arc<GpuImage>) -> (Arc<GpuImage>, bool) {
        let reads = self.reads(s, &image);
        let changed = reads != self.reading;
        if changed {
            self.reading = reads;
            tracing::info!(
                client = %s.launch.client.name,
                output = %image.gpu.display.display_name,
                hdr10 = reads,
                sdr_white_nits = image.gpu.sdr_white_nits(),
                "the game's picture is read as {}",
                if reads { "HDR10" } else { "Windows reports it" }
            );
        }
        if !reads {
            self.labelled = None;
            return (image, changed);
        }
        if let Some((source, labelled)) = &self.labelled
            && std::ptr::eq(source.as_ptr(), Arc::as_ptr(&image))
        {
            return (labelled.clone(), changed);
        }
        let Some(labelled) = image.read_as_hdr10().map(Arc::new) else {
            return (image, changed);
        };
        self.labelled = Some((Arc::downgrade(&image), labelled.clone()));
        (labelled, changed)
    }

    /// The capture is made again: lets go of its pictures and keeps the rest.
    pub(crate) fn release(&mut self) {
        self.labelled = None;
        self.rows = Rows::default();
        self.rows_failed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The choice holds for games outside the list too, so their display has to be asked about:
    /// without an answer nothing is relabelled.
    #[test]
    fn the_displays_kind_is_asked_for_known_and_for_chosen_games() {
        let scene = |known, front: bool| Scene {
            front: front.then(|| ("game.exe".into(), 7)),
            known,
            ..Scene::default()
        };
        assert!(scene(true, false).asks_kind(false));
        assert!(scene(false, true).asks_kind(true));
        assert!(!scene(false, true).asks_kind(false));
        assert!(!scene(false, false).asks_kind(true), "the desktop");
    }

    #[test]
    fn a_scene_ends_with_its_display() {
        let tv = Scene {
            display: r"\\.\DISPLAY1".into(),
            front: Some(("game.exe".into(), 7)),
            known: true,
            real_display: Some(true),
        };
        assert_eq!(tv.clone().on(r"\\.\DISPLAY1"), tv);
        assert_eq!(tv.on(r"\\.\DISPLAY9"), Scene::default());
    }

    #[test]
    fn a_launcher_in_front_is_no_game() {
        for program in [
            r"C:\Program Files (x86)\Steam\steamwebhelper.exe",
            r"D:\Playnite\Playnite.FullscreenApp.exe",
            "EpicGamesLauncher.exe",
        ] {
            assert!(opens_games(program), "{program}");
        }
        for program in [r"D:\Games\ELDEN RING\Game\eldenring.exe", "game.exe", ""] {
            assert!(!opens_games(program), "{program}");
        }
    }
}
