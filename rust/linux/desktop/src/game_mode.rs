//! The Game Mode of SteamOS: a Gamescope that owns the display is the whole login session. It has
//! none of a desktop's protocols. Its own Wayland socket lists the display and names the PipeWire
//! node of the picture, and keyboard and mouse go to its libei socket.
use anyhow::{Context, Result, bail};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    protocol::wl_registry::{self, WlRegistry},
};
use x11rb::{
    connection::Connection as _,
    protocol::xproto::{
        AtomEnum, ConnectionExt as _, CreateGCAux, MapState, PropMode, SubwindowMode,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

#[allow(non_camel_case_types, unused_imports, clippy::all)]
mod protocol {
    use wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("./protocols/gamescope-pipewire.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("./protocols/gamescope-pipewire.xml");
}
use protocol::gamescope_pipewire::{self, GamescopePipewire};

/// What Gamescope calls the one display it has.
const OUTPUT: &str = "gamescope";

/// The display to use for a chosen name. Game Mode has one, with a name of its own, so a choice made
/// in Desktop Mode means nothing here, and the other way round.
pub fn display(chosen: &str) -> &str {
    if chosen == OUTPUT || active() {
        ""
    } else {
        chosen
    }
}

/// Whether this login is one. A Gamescope window on a desktop does not make it one.
pub fn active() -> bool {
    crate::desktop_names()
        .iter()
        .any(|name| name == "gamescope")
}

/// A variable of the session. SteamOS notes them in a file for the programs it starts, because
/// Gamescope chooses its displays only after the login's services got their environment.
fn variable(name: &str) -> Option<String> {
    let noted = || {
        let file = runtime()?.join("gamescope-environment");
        noted(&std::fs::read_to_string(file).ok()?, name)
    };
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(noted)
}
fn noted(file: &str, name: &str) -> Option<String> {
    file.lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}
fn runtime() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
}

pub(crate) fn socket() -> Option<PathBuf> {
    let name = variable("GAMESCOPE_WAYLAND_DISPLAY").unwrap_or_else(|| "gamescope-0".into());
    let path = runtime()?.join(name);
    path.exists().then_some(path)
}
/// Where it takes keyboard and mouse.
pub fn input_socket() -> Option<PathBuf> {
    let mut path = socket()?.into_os_string();
    path.push("-ei");
    Some(path.into())
}

/// The X display for the games the host starts. Call it before the process has threads.
pub fn adopt_display() {
    if active()
        && std::env::var_os("DISPLAY").is_none()
        && let Some(display) = variable("DISPLAY")
    {
        // SAFETY: the caller is the only thread.
        unsafe { std::env::set_var("DISPLAY", display) }
    }
}

x11rb::atom_manager! {
    Notes: NotesCookie {
        GAMESCOPE_FOCUSED_WINDOW,
        GAMESCOPE_FOCUS_DISPLAY,
        GAMESCOPE_MOUSE_FOCUS_DISPLAY,
        GAMESCOPE_NEW_SCALING_SCALER,
        GAMESCOPECTRL_BASELAYER_APPID,
        STEAM_GAME,
        STEAM_SCREEN_SCALE,
    }
}

/// What Gamescope has in front.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shown {
    Nothing,
    Wayland,
    Window(u32),
}

/// The window Gamescope shows, by what it notes on the session's X display. Steam gives its games
/// a second one.
pub(crate) struct Front {
    display: String,
    session: RustConnection,
    root: u32,
    notes: Notes,
    games: Option<(String, RustConnection)>,
}
impl Front {
    fn connect() -> Result<Self> {
        Self::on(variable("DISPLAY").context("the session names no X display")?)
    }
    pub(crate) fn on(display: String) -> Result<Self> {
        let (session, screen) = x11rb::connect(Some(&display))?;
        let notes = Notes::new(&session)?.reply()?;
        Ok(Self {
            root: session.setup().roots[screen].root,
            notes,
            games: None,
            display,
            session,
        })
    }

    fn note(&self, name: u32) -> Result<Vec<u32>> {
        let value =
            (self.session).get_property(false, self.root, name, AtomEnum::CARDINAL, 0, 8)?;
        Ok(value
            .reply()?
            .value32()
            .map(Iterator::collect)
            .unwrap_or_default())
    }

    /// Whether Gamescope has started to note anything. It overlooks a window from before that.
    pub(crate) fn ready(&self) -> Result<bool> {
        let name = self.notes.GAMESCOPE_FOCUSED_WINDOW;
        let note = (self.session).get_property(false, self.root, name, AtomEnum::ANY, 0, 0)?;
        Ok(note.reply()?.type_ != x11rb::NONE)
    }

    /// Makes a window of the host's own count as Steam's, and names Steam as what to show, until
    /// Steam itself names something.
    pub(crate) fn speak_for_steam(&self, window: u32) -> Result<()> {
        const STEAM: [u32; 1] = [769];
        let name = |window, note| {
            (self.session)
                .change_property32(PropMode::REPLACE, window, note, AtomEnum::CARDINAL, &STEAM)?
                .check()?;
            anyhow::Ok(())
        };
        name(window, self.notes.STEAM_GAME)?;
        if self
            .note(self.notes.GAMESCOPECTRL_BASELAYER_APPID)?
            .is_empty()
        {
            name(self.root, self.notes.GAMESCOPECTRL_BASELAYER_APPID)?;
        }
        Ok(())
    }

    pub(crate) fn shown(&mut self) -> Result<Shown> {
        let place = self.place_of_window()?;
        if !place.is_empty() && !place.contains(':') {
            return Ok(Shown::Wayland);
        }
        let Some((window, connection)) = self.window()? else {
            return Ok(Shown::Nothing);
        };
        // Gamescope goes on naming a window that hides, and has no picture of it.
        let state = connection.get_window_attributes(window)?.reply();
        Ok(match state {
            Ok(state) if state.map_state == MapState::VIEWABLE => Shown::Window(window),
            _ => Shown::Nothing,
        })
    }

    /// The display of the window in front: an X display, or a socket's name for a Wayland window.
    fn place_of_window(&self) -> Result<String> {
        // The name comes in 32-bit pieces.
        let name = self.note(self.notes.GAMESCOPE_FOCUS_DISPLAY)?;
        let name = name.iter().flat_map(|piece| piece.to_le_bytes());
        Ok(String::from_utf8(
            name.take_while(|&byte| byte != 0).collect(),
        )?)
    }

    /// The window in front and the connection to its display.
    fn window(&mut self) -> Result<Option<(u32, &RustConnection)>> {
        let window = self.note(self.notes.GAMESCOPE_FOCUSED_WINDOW)?;
        let Some(&window) = window.first().filter(|&&window| window != 0) else {
            return Ok(None);
        };
        let name = self.place_of_window()?;
        if name.is_empty() || name == self.display {
            return Ok(Some((window, &self.session)));
        }
        if self.games.as_ref().is_none_or(|(known, _)| *known != name) {
            let connection = x11rb::connect(Some(&name))?.0;
            self.games = Some((name, connection));
        }
        Ok(Some((
            window,
            &self.games.as_ref().expect("connected above").1,
        )))
    }

    /// Makes the window count as drawn, by copying one of its pixels onto itself. False when there
    /// is none.
    pub(crate) fn redraw(&mut self) -> Result<bool> {
        let Some((window, connection)) = self.window()? else {
            return Ok(false);
        };
        let context = connection.generate_id()?;
        let options = CreateGCAux::new()
            .subwindow_mode(SubwindowMode::INCLUDE_INFERIORS)
            .graphics_exposures(0);
        connection.create_gc(context, window, &options)?.check()?;
        connection.copy_area(window, window, context, 0, 0, 0, 0, 1, 1)?;
        connection.free_gc(context)?.check()?;
        Ok(true)
    }

    /// Notes how what takes the mouse lies on the screen.
    fn place(&mut self) -> Result<()> {
        let scaler = self.note(self.notes.GAMESCOPE_NEW_SCALING_SCALER)?;
        let shrunk = self.note(self.notes.STEAM_SCREEN_SCALE)?;
        // The quick access menu takes the mouse away from a game, which has another display.
        let menu = self.note(self.notes.GAMESCOPE_MOUSE_FOCUS_DISPLAY)?
            != self.note(self.notes.GAMESCOPE_FOCUS_DISPLAY)?;
        let window = if menu {
            let window = self.session.query_pointer(self.root)?.reply()?.child;
            (window != 0).then_some((window, &self.session))
        } else {
            self.window()?
        };
        let size = match window {
            Some((window, connection)) => {
                let shape = connection.get_geometry(window)?.reply()?;
                // Gamescope takes nothing narrower for the menu: that is a notification.
                (!menu || shape.width > 1200)
                    .then(|| [shape.width.max(1).into(), shape.height.max(1).into()])
            }
            None => None,
        };
        let placed = Placed {
            size,
            scaler: scaler.first().copied().unwrap_or(0),
            shrunk: (shrunk.first().filter(|&&shrunk| shrunk != 0))
                .map_or(1., |&shrunk| f64::from(shrunk) / f64::from(u32::MAX)),
        };
        *PLACED.lock().unwrap_or_else(PoisonError::into_inner) = Some(placed);
        Ok(())
    }
}

/// What takes the mouse, as [`Still`] last saw it: input never waits for an X display.
static PLACED: Mutex<Option<Placed>> = Mutex::new(None);

/// A window's size, `None` for the whole screen, and how Gamescope scales it, always in the middle.
#[derive(Clone, Copy)]
struct Placed {
    size: Option<[f64; 2]>,
    scaler: u32,
    /// Steam's setting for a television that cuts off the edges.
    shrunk: f64,
}
impl Placed {
    fn point(self, at: [f64; 2], screen: [f64; 2]) -> [f64; 2] {
        let size = self.size.unwrap_or(screen);
        let ratio = [screen[0] / size[0], screen[1] / size[1]];
        let fit = ratio[0].min(ratio[1]);
        // The scaling modes of the quick access menu.
        let scale = match self.scaler {
            1 if fit > 1. => [fit.floor(); 2],
            1 | 2 => [fit; 2],
            3 => [ratio[0].max(ratio[1]); 2],
            4 => ratio,
            // At most twice the size on a screen 1280 wide, which is then scaled to the real one:
            // SteamOS starts Gamescope with -w 1280 --max-scale 2.
            _ => [fit.min(screen[0] / 640.); 2],
        };
        [0, 1].map(|i| {
            let scale = scale[i] * self.shrunk;
            (at[i] - (screen[i] - size[i] * scale) / 2.) / scale
        })
    }
}
/// A point of the screen as Gamescope's input takes it: in the pixels of the window in front,
/// whatever their size on the screen.
pub fn point(at: [f64; 2], screen: [f64; 2]) -> [f64; 2] {
    let placed = *PLACED.lock().unwrap_or_else(PoisonError::into_inner);
    placed.map_or(at, |placed| placed.point(at, screen))
}

/// Keeps the picture of a screen that stands still coming. Gamescope sends one only when the
/// window in front has drawn since the last one it sent, no matter to whom: a viewer who comes back
/// to a still menu would get none, and one who opens the quick access menu over it wouldn't see it.
/// A Vulkan game has a surface of its own, which this can't reach. It draws all the time anyway.
pub struct Still(Arc<AtomicU32>);
impl Still {
    /// Waits a moment for a window: without one there is no picture either.
    pub fn watch() -> Result<Self> {
        let until = Instant::now() + Duration::from_secs(5);
        let mut front = Front::connect();
        while let Ok(known) = &mut front {
            match known.redraw() {
                Ok(true) => break,
                Ok(false) if Instant::now() >= until => {
                    bail!("Game Mode shows no window yet. Wait until Steam is up, then try again.")
                }
                Ok(false) => std::thread::sleep(Pace::TICK),
                Err(error) => front = Err(error),
            }
        }
        if let Err(error) = &front {
            tracing::warn!("pictures come only while the screen changes: {error:#}");
        }
        let pictures = Arc::new(AtomicU32::new(0));
        let watched = Arc::downgrade(&pictures);
        std::thread::Builder::new()
            .name("game-mode-still".into())
            .spawn(move || {
                let mut front = front.ok();
                let mut pace = Pace::default();
                for tick in (0..3).cycle() {
                    let Some(pictures) = watched.upgrade() else {
                        break;
                    };
                    let asks = pace.asks(pictures.swap(0, Ordering::Relaxed));
                    drop(pictures);
                    let seen = front.as_mut().is_some_and(|front| {
                        (tick != 0 || front.place().is_ok()) && (!asks || front.redraw().is_ok())
                    });
                    // A game that ends takes its window or its display along.
                    if !seen {
                        front = Front::connect().ok();
                    }
                    std::thread::sleep(Pace::TICK);
                }
            })?;
        Ok(Self(pictures))
    }
    /// A picture has arrived.
    pub fn drawn(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// When to ask for a picture: 25 times a second while the screen stands still, never between the
/// pictures of a slow game.
#[derive(Default)]
struct Pace {
    asked: bool,
    quiet: u8,
}
impl Pace {
    const TICK: Duration = Duration::from_millis(40);
    /// Every tick, with the pictures that have arrived since the last one.
    fn asks(&mut self, pictures: u32) -> bool {
        // More than the one asked for: something moves by itself.
        self.quiet = if pictures > u32::from(self.asked) {
            0
        } else {
            self.quiet.saturating_add(1)
        };
        self.asked = self.quiet > 2;
        self.asked
    }
}

#[derive(Default)]
struct Found(Option<GamescopePipewire>, Option<u32>);
/// The PipeWire node with the picture of the display.
pub fn video_node(connection: &Connection) -> Result<u32> {
    let mut events = connection.new_event_queue();
    let queue = events.handle();
    connection.display().get_registry(&queue, ());
    let mut found = Found::default();
    // The globals, then the node of the one bound.
    for _ in 0..2 {
        events.roundtrip(&mut found)?;
    }
    if let Some(pipewire) = found.0 {
        pipewire.destroy();
    }
    found
        .1
        .filter(|node| !matches!(*node, 0 | u32::MAX))
        .context("Gamescope shares no picture: it runs without PipeWire")
}
impl Dispatch<WlRegistry, ()> for Found {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
            && interface == GamescopePipewire::interface().name
        {
            state.0 = Some(registry.bind(name, 1, queue, ()));
        }
    }
}
impl Dispatch<GamescopePipewire, ()> for Found {
    fn event(
        state: &mut Self,
        _: &GamescopePipewire,
        event: gamescope_pipewire::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let gamescope_pipewire::Event::StreamNode { node_id } = event;
        state.1 = Some(node_id);
    }
}

#[test]
fn the_sessions_note_names_its_displays() {
    let file = "XDG_SESSION_TYPE=x11\nDISPLAY=:0\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\nSTEAM=\n";
    assert_eq!(noted(file, "DISPLAY").as_deref(), Some(":0"));
    assert_eq!(
        noted(file, "GAMESCOPE_WAYLAND_DISPLAY").as_deref(),
        Some("gamescope-0")
    );
    assert_eq!(noted(file, "STEAM"), None);
    assert_eq!(noted(file, "WAYLAND_DISPLAY"), None);
}

#[test]
fn a_point_of_the_screen_lies_in_the_scaled_window() {
    let point = |size, scaler, shrunk, at| {
        let size = Some(size);
        Placed {
            size,
            scaler,
            shrunk,
        }
        .point(at, [3840., 2160.])
    };
    // 2.7 times its size in the middle, with a border at the sides.
    let deck = [1280., 800.];
    assert_eq!(point(deck, 0, 1., [192., 0.]), [0., 0.]);
    assert_eq!(point(deck, 0, 1., [1920., 1080.]), [640., 400.]);
    assert_eq!(point(deck, 4, 1., [3840., 2160.]), deck);
    // A small one gets six times its size at most, a whole number of times in the second mode.
    assert_eq!(point([320., 200.], 0, 1., [960., 480.]), [0., 0.]);
    assert_eq!(point(deck, 1, 1., [640., 280.]), [0., 0.]);
    // On a television that cuts off the edges.
    assert_eq!(point([3840., 2160.], 0, 0.5, [960., 540.]), [0., 0.]);
}

#[test]
fn only_a_still_screen_is_asked_for_pictures() {
    let mut pace = Pace::default();
    // 24 pictures a second leave a tick without one now and then.
    assert!(
        [1, 1, 0, 1, 1, 0, 1]
            .iter()
            .all(|&pictures| !pace.asks(pictures))
    );
    // Then nothing moves, and only what was asked for arrives.
    let asked: Vec<_> = [0, 0, 0, 1, 1].map(|pictures| pace.asks(pictures)).into();
    assert_eq!(asked, [false, false, true, true, true]);
    // The game goes on.
    assert!(!pace.asks(2) && !pace.asks(1));
}
