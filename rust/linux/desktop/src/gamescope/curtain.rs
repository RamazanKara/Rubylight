//! The first picture of a private gamescope. It sends none while no window is open, and Steam or a
//! launcher can take longer to open one than a stream waits for its first picture. A viewer who
//! comes back to a window that stands still would get none either.
use crate::game_mode::{Front, Shown};
use anyhow::{Result, ensure};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use x11rb::{
    COPY_DEPTH_FROM_PARENT,
    connection::Connection as _,
    protocol::xproto::{ConnectionExt as _, CreateWindowAux, WindowClass},
    rust_connection::RustConnection,
};

/// Where a gamescope shows its X windows.
#[derive(Clone, Debug, PartialEq)]
pub struct Stage {
    pub display: String,
    /// Steam's controller interface names the window to show (gamescope's `-e`), where gamescope
    /// takes the newest one otherwise.
    pub steam: bool,
}

/// Brings a stream its first picture: of the window in front, or black where there is none. Gone
/// with that picture, so it never covers what opens later.
pub struct Curtain(Arc<AtomicBool>);
impl Curtain {
    const TICK: Duration = Duration::from_millis(40);

    pub fn new(stage: Stage) -> Result<Self> {
        let arrived = Arc::new(AtomicBool::new(false));
        let watched = Arc::downgrade(&arrived);
        std::thread::Builder::new()
            .name("gamescope-curtain".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                let mut rail = None;
                while watched
                    .upgrade()
                    .is_some_and(|arrived| !arrived.load(Ordering::Relaxed))
                {
                    if rail.is_none() {
                        rail = Rail::open(&stage).ok();
                    }
                    if (rail.as_mut()).is_some_and(|rail| rail.look().is_err()) {
                        rail = None;
                    }
                    std::thread::sleep(Self::TICK);
                }
            })?;
        Ok(Self(arrived))
    }

    /// A picture has arrived.
    pub fn drawn(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct Rail {
    front: Front,
    /// A connection of its own, which takes the black window along when it ends. Hiding it would
    /// not do: gamescope goes on naming a window that hides.
    own: RustConnection,
    window: u32,
    steam: bool,
    hangs: bool,
    /// How often it has left the picture to the window in front.
    waited: u8,
}
impl Rail {
    fn open(stage: &Stage) -> Result<Self> {
        let front = Front::on(stage.display.clone())?;
        ensure!(front.ready()?, "gamescope is still starting");
        let (own, screen) = x11rb::connect(Some(&stage.display))?;
        let window = own.generate_id()?;
        let screen = &own.setup().roots[screen];
        // An ordinary window: gamescope takes the newest of them, also where the one before it has
        // drawn nothing yet. What the game opens after this one is newer.
        let options = CreateWindowAux::new().background_pixel(screen.black_pixel);
        own.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            screen.root,
            0,
            0,
            screen.width_in_pixels,
            screen.height_in_pixels,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &options,
        )?
        .check()?;
        Ok(Self {
            front,
            own,
            window,
            steam: stage.steam,
            hangs: false,
            waited: 0,
        })
    }

    /// Asks the window in front for a picture, and hangs the curtain where none comes.
    fn look(&mut self) -> Result<()> {
        let patience = match self.front.shown()? {
            // A Vulkan game draws by itself. It can't be asked, and may be busy loading: hanging
            // the curtain takes the keyboard from it for a moment, so it gets a second.
            Shown::Window(_) => {
                self.front.redraw()?;
                25
            }
            // Can't be asked either. A still one shows once the curtain is gone.
            Shown::Wayland => 5,
            Shown::Nothing => 0,
        };
        let hang = self.waited >= patience;
        self.waited = self.waited.saturating_add(1);
        if hang && !self.hangs {
            if self.steam {
                self.front.speak_for_steam(self.window)?;
            }
            self.own.map_window(self.window)?.check()?;
            self.hangs = true;
        }
        Ok(())
    }
}

/// `cargo test -p rubylight-linux-desktop --lib curtain -- --ignored`, in a login with a GPU.
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
        time::Instant,
    };

    #[derive(Clone, Copy, PartialEq)]
    enum Game {
        Ordinary,
        Unmanaged,
        Undrawn,
    }
    struct Gamescope(Child, Stage);
    impl Gamescope {
        fn start(steam: bool) -> Self {
            let mut command = Command::new("gamescope");
            command.args(["--backend", "headless", "-W", "640", "-H", "400"]);
            command
                .args(steam.then_some("-e"))
                .args(["--", "sleep", "20"]);
            let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
            let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
            let display = lines
                .find_map(|line| {
                    let line = line.ok()?;
                    Some(line.split_once("Starting Xwayland on ")?.1.trim().into())
                })
                .unwrap();
            std::thread::spawn(move || lines.for_each(drop));
            let this = Self(child, Stage { display, steam });
            until("gamescope is up", || {
                Front::on(this.1.display.clone()).is_ok_and(|front| front.ready().unwrap())
            });
            this
        }
        fn shown(&self) -> Shown {
            Front::on(self.1.display.clone()).unwrap().shown().unwrap()
        }
        /// A window of a game. It is gone with its connection.
        fn open(&self, kind: Game) -> (RustConnection, u32) {
            let (game, screen) = x11rb::connect(Some(&self.1.display)).unwrap();
            let window = game.generate_id().unwrap();
            let screen = &game.setup().roots[screen];
            let mut options =
                CreateWindowAux::new().override_redirect(u32::from(kind == Game::Unmanaged));
            // Without a colour there is nothing to show before the game has drawn.
            options.background_pixel = (kind != Game::Undrawn).then_some(screen.white_pixel);
            let class = WindowClass::INPUT_OUTPUT;
            let (depth, root) = (COPY_DEPTH_FROM_PARENT, screen.root);
            game.create_window(depth, window, root, 0, 0, 320, 200, 0, class, 0, &options)
                .unwrap()
                .check()
                .unwrap();
            if self.1.steam {
                let front = Front::on(self.1.display.clone()).unwrap();
                front.speak_for_steam(window).unwrap();
            }
            game.map_window(window).unwrap().check().unwrap();
            (game, window)
        }
        /// The window of the curtain, once it hangs.
        fn black(&self) -> u32 {
            let mut black = 0;
            until("the curtain hangs", || match self.shown() {
                Shown::Window(window) => {
                    black = window;
                    true
                }
                _ => false,
            });
            black
        }
    }
    impl Drop for Gamescope {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    #[ignore = "starts gamescope"]
    fn it_hangs_until_the_first_picture_and_covers_no_window() {
        for steam in [false, true] {
            let gamescope = Gamescope::start(steam);
            assert_eq!(gamescope.shown(), Shown::Nothing, "{steam}");
            let curtain = Curtain::new(gamescope.1.clone()).unwrap();
            let black = gamescope.black();
            // A game that opens before the first picture comes to the front.
            let (game, window) = gamescope.open(Game::Ordinary);
            until("the game is in front", || {
                gamescope.shown() == Shown::Window(window)
            });
            drop(game);
            until("black again", || gamescope.shown() == Shown::Window(black));
            curtain.drawn();
            until("the curtain is gone", || {
                gamescope.shown() == Shown::Nothing
            });
            // A window without a window manager, as launchers and old games open them.
            let (game, window) = gamescope.open(Game::Unmanaged);
            until("the launcher is in front", || {
                gamescope.shown() == Shown::Window(window)
            });
            // Somebody who comes back finds it, and gets black where it hides.
            let returned = Curtain::new(gamescope.1.clone()).unwrap();
            std::thread::sleep(Curtain::TICK * 10);
            assert_eq!(gamescope.shown(), Shown::Window(window), "{steam}");
            game.unmap_window(window).unwrap().check().unwrap();
            assert_ne!(gamescope.black(), window, "{steam}");
            returned.drawn();
            until("the curtain is gone", || {
                gamescope.shown() == Shown::Nothing
            });
            // Nor does a window that has drawn nothing yet keep a stream waiting.
            let (_game, window) = gamescope.open(Game::Undrawn);
            std::thread::sleep(Curtain::TICK * 5);
            assert_eq!(gamescope.shown(), Shown::Nothing, "{steam}");
            let _curtain = Curtain::new(gamescope.1.clone()).unwrap();
            assert_ne!(gamescope.black(), window, "{steam}");
        }
    }
}
