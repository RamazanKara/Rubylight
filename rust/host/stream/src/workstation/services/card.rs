//! What draws and encodes Work on Linux: the graphics card that the settings name. Where it can't,
//! the processor does, Work opens or goes on all the same and the console says why.
use super::super::{Lost, WindowVideo};
use anyhow::Result;
use butterpollo_config::config::Config;
use butterpollo_media_policy::{rtsp::Negotiated, workstation::app_video::AppVideo};
use butterpollo_session::{
    session::Warnings,
    workstation::{presentation::feed::Output, supervisor::RefusalStep},
};
use butterpollo_win_graphics::{
    capture::{GpuImage, stream_node},
    encoder::{self, Encoder},
};
use butterpollo_win_io::workstation::supervisor::service::Trouble;
use std::{
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const WARNING: &str = "work_encoder";
/// A graphics card's render node, or why there is none.
pub(super) type Node = std::result::Result<PathBuf, String>;
/// Where the worker says that the card stopped doing its part.
pub(in crate::workstation) type Tell = Rc<dyn Fn(Trouble)>;

fn processor() -> Result<Config> {
    Config::parse("encoder = software")
}

/// Work sees no other card, so what names this one stays with the host.
fn forget_name(config: &mut Config) {
    for name in ["adapter_name", "adapter_pnp_id"] {
        config.values.remove(name);
    }
}

/// The settings Work's encoder gets and the graphics card it may use. None where the settings
/// choose the processor.
pub(super) fn choose(
    mut config: Config,
    video: &Negotiated,
) -> std::result::Result<(Config, Option<Node>), &'static str> {
    let named = config.clone();
    forget_name(&mut config);
    let choice = AppVideo::project(video, &config).and_then(|wanted| {
        if wanted.in_software() {
            return Ok(None);
        }
        stream_node(&named).map(Some)
    });
    let node = match choice {
        Ok(Some(node)) => return Ok((config, Some(Ok(node)))),
        Ok(None) => None,
        Err(error) => Some(Err(format!("{error:#}"))),
    };
    let config = processor().map_err(|_| "The second desktop could not verify the private display. Check Xvfb, Openbox and the H.264 software encoder.")?;
    Ok((config, node))
}

/// What the console says while Work is open.
pub(super) fn told(warnings: &Warnings, trouble: Option<Trouble>) {
    // Whole sentences come with their own full stop.
    let trouble = trouble.map(|mut trouble| {
        let (Trouble::Drawing(reason) | Trouble::Encoding(reason) | Trouble::Everything(reason)) =
            &mut trouble;
        reason.truncate(reason.trim_end_matches('.').len());
        trouble
    });
    let message = match trouble.map(|trouble| match trouble {
        Trouble::Drawing(reason) => format!(
            "The second desktop runs and the graphics card encodes its picture, but the processor draws it. That takes more of the processor, and programs with a lot of graphics are slow. The reason: {reason}."
        ),
        Trouble::Encoding(reason) => format!(
            "The second desktop runs and the graphics card draws it, but the processor encodes the picture. That takes more of the processor, and high resolutions and frame rates may not be reached. The reason: {reason}."
        ),
        Trouble::Everything(reason) => format!(
            "The second desktop runs, but the processor draws and encodes its picture instead of the graphics card. That takes more of the processor, and high resolutions and frame rates may not be reached. The reason: {reason}."
        ),
    }) {
        Some(message) => message,
        None => return warnings.clear(WARNING),
    };
    tracing::warn!("{message}");
    warnings.set(WARNING, message);
}

/// The settings with which the processor does what the card with `config` just failed to do.
/// None where the processor already does it.
pub(in crate::workstation) fn instead(
    config: &Config,
    error: &anyhow::Error,
    tell: Option<&Tell>,
) -> Option<Config> {
    let software = config.get("encoder", "") == "software";
    let config = processor().ok().filter(|_| !software)?;
    if let Some(tell) = tell {
        tell(Trouble::Encoding(format!("{error:#}")));
    }
    Some(config)
}

/// How long the graphics card may keep an answer back, from the start of its encoder on. A driver may
/// hang for good. Work gives up on a window after ten seconds, so half of that is left for the
/// processor. A card needs about two to wake up.
const ANSWER: Duration = Duration::from_secs(5);

/// An encoder that the driver still opens, and the picture that waits for it. Sound and all other
/// windows share the worker, so nobody waits here.
pub(in crate::workstation) struct Starting {
    encoder: encoder::Starting,
    image: GpuImage,
    key: bool,
    kbps: u32,
}

/// Whether an answer has been due for too long. `asked` is when the encoder got its oldest picture.
fn silent(asked: &mut Option<Instant>, pending: bool, now: Instant) -> bool {
    if !pending {
        *asked = None;
        return false;
    }
    now.saturating_duration_since(*asked.get_or_insert(now)) >= ANSWER
}

impl WindowVideo {
    /// `done`, unless the graphics card has kept its answer back for too long.
    pub(in crate::workstation) fn in_time(
        &mut self,
        done: Result<Output<Vec<u8>>, Lost>,
    ) -> Result<Output<Vec<u8>>, Lost> {
        let on_card = self.starting.is_some()
            || (self.encoder.as_ref()).is_some_and(|encoder| encoder.backend() != "software");
        let pending = on_card && matches!(done, Ok(Output::Pending));
        if !silent(&mut self.asked, pending, Instant::now()) {
            return done;
        }
        self.asked = None;
        (self.encoder, self.starting) = (None, None);
        Err(Lost::Encoder(
            RefusalStep::FeedEncode,
            anyhow::anyhow!("the graphics card's encoder doesn't answer"),
        ))
    }

    /// Starts the graphics card's encoder for `image` where there is none yet. False where one is
    /// there, or where the processor encodes, which needs no driver.
    pub(in crate::workstation) fn start_on_card(
        &mut self,
        image: &GpuImage,
        key: bool,
        kbps: u32,
    ) -> Result<bool, Lost> {
        if self.encoder.is_some() || self.config.get("encoder", "") == "software" {
            return Ok(false);
        }
        self.starting = Some(Starting {
            encoder: Encoder::start(&self.negotiated, image, &self.config)
                .map_err(|error| Lost::Encoder(RefusalStep::FeedEncoderStart, error))?,
            image: image.clone(),
            key,
            kbps,
        });
        Ok(true)
    }

    /// How far the encoder's start is. None where none starts.
    pub(in crate::workstation) fn started(&mut self) -> Option<Result<Output<Vec<u8>>, Lost>> {
        let starting = self.starting.take()?;
        Some(match starting.encoder.finished() {
            None => {
                self.starting = Some(starting);
                Ok(Output::Pending)
            }
            Some(Ok(encoder)) => {
                self.encoder = Some(encoder);
                self.encoded(&starting.image, starting.key, starting.kbps)
            }
            Some(Err(error)) => Err(Lost::Encoder(RefusalStep::FeedEncoderStart, error)),
        })
    }

    /// Goes on with the processor after the graphics card failed. A picture of now takes the place
    /// of the lost one. None where the processor already encodes or the window is gone.
    pub(in crate::workstation) fn leave_card(
        &mut self,
        error: &anyhow::Error,
    ) -> Option<Arc<GpuImage>> {
        self.on_processor(error)?;
        self.capture.next_gpu(0).ok()?
    }

    /// From the next picture on. None where the processor already encodes or the window is gone.
    pub(in crate::workstation) fn on_processor(&mut self, error: &anyhow::Error) -> Option<()> {
        self.config = instead(&self.config, error, self.tell.as_ref())?;
        (self.encoder, self.starting) = (None, None);
        self.capture.leave_card().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn work_opens_without_a_graphics_card_and_says_why() {
        let video = Negotiated::webrtc(
            1920,
            1080,
            60,
            butterpollo_media_policy::rtsp::WebRtcCodec::H264,
            false,
            12_000,
            2,
        );
        let missing = Config::parse("adapter_name = A card this PC doesn't have").unwrap();
        let (config, card) = choose(missing, &video).unwrap();
        assert!(!card.unwrap().unwrap_err().is_empty());
        assert_eq!(config.get("encoder", ""), "software");

        // By its address, as the settings show it. Only the host needs to know which one it is.
        let address = Config::parse("adapter_pnp_id = PCI\\ffff:1f:1f.7").unwrap();
        let reason = choose(address, &video).unwrap().1.unwrap().unwrap_err();
        assert!(!reason.contains("invalid adapter_pnp_id"), "{reason}");
        let mut named = Config::parse("adapter_pnp_id = PCI\\0000:03:00.0").unwrap();
        forget_name(&mut named);
        assert!(AppVideo::project(&video, &named).is_ok());

        // Somebody who chose the processor needs no word about it.
        let chosen = Config::parse("encoder = software").unwrap();
        assert!(choose(chosen, &video).unwrap().1.is_none());
    }

    #[test]
    fn the_console_names_the_reason_until_it_is_over() {
        let warnings = Warnings::default();
        for trouble in [Trouble::Drawing, Trouble::Encoding, Trouble::Everything] {
            told(&warnings, Some(trouble("No H.264 in this driver.".into())));
            let shown = warnings.snapshot();
            assert!(shown.len() == 1 && shown[0].code == WARNING, "{shown:?}");
            assert!(shown[0].message.ends_with(": No H.264 in this driver."));
        }
        told(&warnings, None);
        assert!(warnings.snapshot().is_empty());
    }

    #[test]
    fn an_encoder_that_says_nothing_has_its_time() {
        let mut asked = None;
        let start = Instant::now();
        assert!(!silent(&mut asked, true, start));
        assert!(!silent(&mut asked, true, start + ANSWER / 2));
        // It answered, and the next picture has the whole time again.
        assert!(!silent(&mut asked, false, start + ANSWER / 2));
        assert!(!silent(&mut asked, true, start + ANSWER));
        assert!(silent(&mut asked, true, start + ANSWER * 2));
    }

    #[test]
    fn the_processor_takes_over_once_and_says_so() {
        let heard = Rc::new(RefCell::new(vec![]));
        let said = heard.clone();
        let tell: Tell = Rc::new(move |trouble| said.borrow_mut().push(trouble));
        let error = anyhow::anyhow!("no session left").context("NVENC could not start");
        let config = instead(&Config::default(), &error, Some(&tell)).unwrap();
        assert_eq!(config.get("encoder", ""), "software");
        assert!(instead(&config, &error, Some(&tell)).is_none());
        let reason = "NVENC could not start: no session left";
        assert_eq!(*heard.borrow(), [Trouble::Encoding(reason.into())]);
    }
}
