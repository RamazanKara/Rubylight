//! The one graphics card Work may use: its render node and the read-only facts drivers ask the
//! system for. A render node draws, computes and encodes. It can't show, read or change a screen.
//!
//! Before each start a sandbox of its own tries the card, so that neither a driver that isn't
//! there nor one that hangs or crashes can keep Work from opening: it then uses the processor.
use super::{
    WorkstationMedia,
    display::{Display, Look, authority},
    sandbox,
};
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::workstation::app_video::AppVideo;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) const TRY: &str = "--work-try-card";
/// A sleeping laptop's card needs about two seconds to wake up.
const PATIENCE: Duration = Duration::from_secs(7);

/// What the graphics card doesn't do for the Work that is open, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trouble {
    /// The processor draws the desktop.
    Drawing(String),
    /// The processor encodes the picture, or one window's.
    Encoding(String),
    /// The processor does both.
    Everything(String),
}

/// Hears of trouble while Work is open, and `None` when that is over.
pub(super) type Told = Arc<dyn Fn(Option<Trouble>) + Send + Sync>;

#[derive(Clone)]
pub(super) struct Offer {
    /// The card's render node, or why there is none.
    pub node: std::result::Result<PathBuf, String>,
    pub told: Told,
    /// Counts the desktops, so that only the newest one's end clears what is said.
    pub desktops: Arc<AtomicU64>,
    /// Why a desktop that the card drew broke while it was open. A rehearsal can't foresee that,
    /// so the processor draws all later ones until the host starts again.
    broke: Broke,
}
type Broke = Arc<Mutex<Option<String>>>;
/// One for the whole host: cleaning up after such a desktop checks Work anew, with a new offer.
static BROKE: LazyLock<Broke> = LazyLock::new(Broke::default);

/// What a card does for the desktop that opens now.
pub(super) struct Tried<'a> {
    /// Without one the processor does everything.
    pub node: Option<&'a Path>,
    pub draws: bool,
    trouble: Option<Trouble>,
}
impl Offer {
    pub fn new(node: std::result::Result<PathBuf, String>, told: Told) -> Self {
        Self {
            node,
            told,
            desktops: Arc::default(),
            broke: BROKE.clone(),
        }
    }
    /// Tries the card in a sandbox of its own.
    pub fn tried(&self, video: &AppVideo) -> Tried<'_> {
        let began = Instant::now();
        let trouble = match &self.node {
            Ok(node) => {
                attempt(node, video).unwrap_or_else(|e| Some(Trouble::Everything(words(&e))))
            }
            Err(reason) => Some(Trouble::Everything(reason.clone())),
        };
        let tried = self.decide(trouble);
        tracing::info!(
            trouble = ?tried.trouble,
            took_ms = began.elapsed().as_millis() as u64,
            "tried the graphics card for Work"
        );
        tried
    }
    /// What the card does after a rehearsal that found this `trouble`.
    fn decide(&self, trouble: Option<Trouble>) -> Tried<'_> {
        let trouble = trouble.or_else(|| {
            let broke = self.broke.lock().unwrap();
            broke.clone().map(Trouble::Drawing)
        });
        Tried {
            node: (self.node.as_deref().ok())
                .filter(|_| !matches!(trouble, Some(Trouble::Everything(_)))),
            draws: trouble.is_none(),
            trouble,
        }
    }
}

impl Tried<'_> {
    /// The desktop itself didn't start with the card.
    pub fn without(error: &anyhow::Error) -> Self {
        Self {
            node: None,
            draws: false,
            trouble: Some(Trouble::Everything(words(error))),
        }
    }
}
/// Starts a desktop with the card at `node`, or without one, and then says why.
pub(super) fn or_without<T>(
    node: Option<&Path>,
    mut start: impl FnMut(Option<&Path>) -> Result<T>,
) -> Result<(T, Option<anyhow::Error>)> {
    match start(node) {
        Err(error) if node.is_some() => Ok((start(None)?, Some(error))),
        started => Ok((started?, None)),
    }
}

/// What the console says about the card, from when this Work is open until it ends.
pub(super) struct Report {
    offer: Offer,
    desktop: u64,
    /// The card was to draw this desktop.
    draws: bool,
    now: Mutex<Option<Trouble>>,
}
impl Report {
    pub fn new(offer: &Offer, tried: Tried<'_>) -> Self {
        Self {
            desktop: offer.desktops.fetch_add(1, Ordering::AcqRel) + 1,
            offer: offer.clone(),
            draws: tried.draws,
            now: Mutex::new(tried.trouble),
        }
    }
    /// Found out while Work still opens.
    pub fn note(&self, trouble: Trouble) {
        *self.now.lock().unwrap() = Some(trouble);
    }
    pub fn opened(&self) {
        (self.offer.told)(self.now.lock().unwrap().clone());
    }
    pub fn tell(&self, trouble: Trouble) {
        let mut now = self.now.lock().unwrap();
        *now = Some(match (now.take(), trouble) {
            (Some(Trouble::Drawing(first)), Trouble::Encoding(then)) => {
                Trouble::Everything(format!("{first}; {then}"))
            }
            // Each window that changes over says so.
            (Some(before @ Trouble::Everything(_)), Trouble::Encoding(_)) => before,
            (_, trouble) => trouble,
        });
        (self.offer.told)(now.clone());
    }
    /// The desktop broke while Work was open or opening.
    pub fn broke(&self, reason: &str) {
        if self.draws && !matches!(*self.now.lock().unwrap(), Some(Trouble::Drawing(_))) {
            tracing::warn!(reason, "Work's desktop on the graphics card broke");
            *self.offer.broke.lock().unwrap() = Some(format!(
                "the desktop on the graphics card broke while Work was open ({reason}). Work tries the card again when Rubylight restarts"
            ));
        }
    }
}
impl Drop for Report {
    fn drop(&mut self) {
        if self.offer.desktops.load(Ordering::Acquire) == self.desktop {
            (self.offer.told)(None);
        }
    }
}

fn attempt(node: &Path, video: &AppVideo) -> Result<Option<Trouble>> {
    let until = Instant::now() + PATIENCE;
    let (host, peer) = WorkstationMedia::pair()?;
    let sandbox = sandbox::Sandbox::for_trying(node, peer)?;
    host.write(&(node, video), until)?;
    let answer = || -> Result<()> {
        let reason: Option<String> = host
            .receive(until)
            .context("the graphics driver gave no answer")?;
        reason.map_or(Ok(()), |reason| Err(anyhow::anyhow!(reason)))
    };
    answer()?;
    let draws = answer();
    // The desktop itself opens on the same card next.
    sandbox.stop();
    sandbox.exited(Duration::from_secs(1));
    Ok(draws.err().map(|error| Trouble::Drawing(words(&error))))
}

/// An error as another process is told it. A driver's own words can be long, and one message has
/// its limit.
pub(super) fn words(error: &anyhow::Error) -> String {
    let mut words = format!("{error:#}");
    words.truncate(words.floor_char_boundary(1000));
    words
}

/// The sandbox's side of [`attempt`]: whether the card encodes, then whether it also draws.
pub(super) fn answer<F: super::WindowFactory>() -> Result<()> {
    let pipe = WorkstationMedia::stdin()?;
    sandbox::device_lease()?;
    let (node, video): (PathBuf, AppVideo) = pipe.receive(Instant::now() + PATIENCE)?;
    let tell = |tried: &Result<()>| {
        let reason = tried.as_ref().err().map(words);
        pipe.write(&reason, Instant::now() + Duration::from_secs(1))
    };
    let encodes = F::try_card(&video);
    tell(&encodes)?;
    if encodes.is_ok() {
        tell(&draw::<F>(&node, &video))?;
    }
    Ok(())
}
fn draw<F: super::WindowFactory>(node: &Path, video: &AppVideo) -> Result<()> {
    let look = Look {
        size: video.desktop_size(),
        fps: video.fps(),
    };
    authority()?;
    Display::on_card(node, look, |display| F::try_desktop(display.id(), video)).map(drop)
}

const NVIDIA: &str = "0x10de";

/// Where a card is on this PC.
struct Card {
    /// `226:128`
    number: String,
    /// `/sys/devices/…/drm/renderD128`
    render: PathBuf,
    /// `/sys/devices/…/0000:03:00.0`
    device: PathBuf,
}

impl Card {
    fn find(node: &Path) -> Result<Self> {
        ensure!(
            node.parent() == Some(Path::new("/dev/dri")) && is_render(node.file_name()),
            "not a render node"
        );
        let meta = node.symlink_metadata()?;
        ensure!(
            meta.file_type().is_char_device(),
            "the render node isn't a device"
        );
        let number = format!("{}:{}", libc::major(meta.rdev()), libc::minor(meta.rdev()));
        let render = fs::canonicalize(format!("/sys/dev/char/{number}"))?;
        let device = fs::canonicalize(render.join("device"))?;
        ensure!(
            device.starts_with("/sys/devices") && render.starts_with(&device),
            "the graphics card has no place on a bus"
        );
        Ok(Self {
            number,
            render,
            device,
        })
    }

    /// The card's other name, which the search for graphics cards goes by. Its node stays outside.
    fn display_name(&self) -> Result<OsString> {
        fs::read_dir(self.device.join("drm"))?
            .flatten()
            .map(|entry| entry.file_name())
            .find(|name| is_card(name.to_str()))
            .context("the graphics card has no name")
    }

    /// NVIDIA's driver works through nodes of its own beside the render node. The one left out,
    /// `/dev/nvidia-modeset`, changes screens. NVIDIA's containers draw and encode without it.
    fn nvidia(&self) -> Result<Vec<PathBuf>> {
        if fs::read_to_string(self.device.join("vendor"))?.trim() != NVIDIA {
            return Ok(vec![]);
        }
        let slot = self.device.file_name().context("missing PCI place")?;
        let about = Path::new("/proc/driver/nvidia/gpus")
            .join(slot)
            .join("information");
        // Without NVIDIA's own driver (nouveau) there are none.
        let Ok(about) = fs::read_to_string(about) else {
            return Ok(vec![]);
        };
        let number = device_minor(&about).context("NVIDIA's driver names no device")?;
        Ok([
            format!("/dev/nvidia{number}"),
            "/dev/nvidiactl".into(),
            "/dev/nvidia-uvm".into(),
        ]
        .map(PathBuf::from)
        .into())
    }
}

fn device_minor(about: &str) -> Option<u32> {
    about
        .lines()
        .find_map(|line| line.strip_prefix("Device Minor:"))?
        .trim()
        .parse()
        .ok()
}
fn numbered(name: Option<&str>, prefix: &str) -> bool {
    name.and_then(|name| name.strip_prefix(prefix))
        .is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
        })
}
fn is_render(name: Option<&std::ffi::OsStr>) -> bool {
    numbered(name.and_then(|name| name.to_str()), "renderD")
}
fn is_card(name: Option<&str>) -> bool {
    numbered(name, "card")
}

/// Bubblewrap's arguments that let a desktop use the card at `node`, and nothing else of this PC.
pub(super) fn access(node: &Path) -> Result<Vec<OsString>> {
    let card = Card::find(node)?;
    let mut args: Vec<OsString> = vec![];
    let mut add = |all: [OsString; 3]| args.extend(all);
    add(["--dev-bind".into(), node.into(), node.into()]);
    for node in card.nvidia()? {
        add(["--dev-bind-try".into(), node.clone().into(), node.into()]);
    }
    add([
        "--ro-bind".into(),
        card.device.clone().into(),
        card.device.clone().into(),
    ]);
    // Its screens are described there, down to a monitor's serial number.
    let name = card.display_name()?;
    let screens = card.device.join("drm").join(&name);
    args.extend(["--tmpfs".into(), screens.clone().into()]);
    let mut add = |all: [OsString; 3]| args.extend(all);
    add([
        "--symlink".into(),
        card.device.clone().into(),
        screens.join("device").into(),
    ]);
    add([
        "--symlink".into(),
        card.render.clone().into(),
        format!("/sys/dev/char/{}", card.number).into(),
    ]);
    // How the processor is built, which CUDA and Mesa choose their threads and memory by.
    for about in ["/sys/devices/system/cpu", "/sys/devices/system/node"] {
        add(["--ro-bind-try".into(), about.into(), about.into()]);
    }
    add([
        "--symlink".into(),
        screens.into(),
        Path::new("/sys/class/drm").join(&name).into(),
    ]);
    Ok(args)
}

/// Inside the desktop: at most the one card the host chose, by its render node alone.
pub(super) fn only_one_in_reach() -> Result<()> {
    let names = |folder: &str| -> Result<Vec<OsString>> {
        match fs::read_dir(folder) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
            entries => Ok(entries?
                .map(|entry| Ok(entry?.file_name()))
                .collect::<std::io::Result<_>>()?),
        }
    };
    let nodes = names("/dev/dri")?;
    let classes = names("/sys/class")?;
    let cards = names("/sys/class/drm")?;
    ensure!(
        nodes.len() <= 1
            && nodes.iter().all(|name| is_render(Some(name)))
            && classes.iter().all(|name| name == "drm")
            && cards.len() == nodes.len()
            && cards.iter().all(|name| is_card(name.to_str())),
        "non-private worker environment"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_render_node_can_be_named() {
        for path in [
            "/dev/dri/card0",
            "/dev/dri/renderD",
            "/dev/dri/renderD128x",
            "/dev/dri/../input/event0",
            "/dev/dri/by-path/renderD128",
            "/tmp/renderD128",
            "renderD128",
        ] {
            assert!(access(Path::new(path)).is_err(), "{path}");
        }
    }

    #[test]
    fn nvidias_driver_names_the_cards_own_node() {
        let about = "Model: \t\t NVIDIA GeForce\nIRQ:   \t\t 100\nDevice Minor: \t 1\n";
        assert_eq!(device_minor(about), Some(1));
        assert_eq!(device_minor("Model: other\n"), None);
    }

    #[test]
    fn only_the_newest_desktops_end_clears_what_is_said() {
        let said = Arc::new(Mutex::new(vec![]));
        let heard = said.clone();
        let offer = Offer {
            node: Err("no card".into()),
            told: Arc::new(move |trouble| heard.lock().unwrap().push(trouble)),
            desktops: Arc::default(),
            broke: Arc::default(),
        };
        let tried = || Tried {
            node: None,
            draws: false,
            trouble: Some(Trouble::Everything("no card".into())),
        };
        let first = Report::new(&offer, tried());
        assert!(said.lock().unwrap().is_empty(), "Work isn't open yet");
        first.note(Trouble::Drawing("it went".into()));
        first.opened();
        first.tell(Trouble::Encoding("busy".into()));
        first.tell(Trouble::Encoding("the next window".into()));
        let second = Report::new(&offer, tried());
        drop(first);
        drop(second);
        assert_eq!(
            *said.lock().unwrap(),
            [
                Some(Trouble::Drawing("it went".into())),
                Some(Trouble::Everything("it went; busy".into())),
                Some(Trouble::Everything("it went; busy".into())),
                None
            ]
        );
    }

    #[test]
    fn a_desktop_that_broke_on_the_card_is_not_drawn_there_again() {
        let offer = Offer {
            node: Err("no card".into()),
            told: Arc::new(|_| ()),
            desktops: Arc::default(),
            broke: Arc::default(),
        };
        let open = |draws| {
            Report::new(
                &offer,
                Tried {
                    node: None,
                    draws,
                    trouble: None,
                },
            )
        };
        open(false).broke("Xvfb went");
        let fell_back = open(true);
        fell_back.note(Trouble::Drawing("it couldn't".into()));
        fell_back.broke("Xvfb went");
        assert!(
            offer.broke.lock().unwrap().is_none(),
            "the card didn't draw"
        );
        assert!(offer.decide(None).draws);
        open(true).broke("it crashed");
        // The rehearsal is fine, as it was before.
        let next = offer.decide(None);
        assert!(!next.draws);
        assert!(matches!(next.trouble, Some(Trouble::Drawing(why)) if why.contains("it crashed")));
        let checked_anew = || Offer::new(Err("no card".into()), Arc::new(|_| ()));
        assert!(Arc::ptr_eq(&checked_anew().broke, &checked_anew().broke));
    }

    #[test]
    fn a_desktop_that_does_not_start_with_the_card_starts_without_it() {
        let node = Path::new("/dev/dri/renderD128");
        let gone = |node: Option<&Path>| match node {
            Some(_) => Err(anyhow::anyhow!("the card is gone")),
            None => Ok(7),
        };
        let (started, trouble) = or_without(Some(node), gone).unwrap();
        assert_eq!(started, 7);
        assert_eq!(trouble.unwrap().to_string(), "the card is gone");
        assert!(or_without(Some(node), |node| Ok(node.is_some())).unwrap().0);
        let mut tries = 0;
        let broken = or_without(None, |_| -> Result<()> {
            tries += 1;
            anyhow::bail!("no bwrap")
        });
        assert!(broken.is_err() && tries == 1);
    }

    /// Nothing but render nodes and read-only facts, whatever cards this PC has.
    #[test]
    fn a_card_brings_no_screen_and_nothing_to_write_to() {
        let Ok(nodes) = fs::read_dir("/dev/dri") else {
            return;
        };
        for node in nodes.flatten().map(|entry| entry.path()) {
            let Ok(args) = access(&node) else { continue };
            let mut args = args.iter().map(|part| part.to_str().unwrap());
            let mut screens = 0;
            while let (Some(how), Some(from)) = (args.next(), args.next()) {
                if how == "--tmpfs" {
                    // Nothing of its monitors is left to read.
                    assert!(is_card(from.rsplit('/').next()), "{from}");
                    screens += 1;
                    continue;
                }
                let to = args.next().unwrap();
                match how {
                    "--dev-bind" => assert!(from == to && from.starts_with("/dev/dri/renderD")),
                    "--dev-bind-try" => assert!(
                        from == to && from.starts_with("/dev/nvidia") && !from.contains("modeset")
                    ),
                    "--ro-bind" | "--ro-bind-try" => {
                        assert!(from == to && from.starts_with("/sys/devices/"))
                    }
                    "--symlink" => assert!(
                        from.starts_with("/sys/devices/")
                            && (to.starts_with("/sys/dev/char/226:")
                                || to.starts_with("/sys/class/drm/card")
                                || to.starts_with("/sys/devices/") && to.ends_with("/device"))
                    ),
                    other => panic!("{other}"),
                }
            }
            assert_eq!(screens, 1);
        }
    }
}
