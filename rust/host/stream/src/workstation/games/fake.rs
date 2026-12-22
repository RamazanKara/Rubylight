//! A background game without Windows behind it, for the tests of the paths
//! that launch, carry and end one.

use super::{
    adapter::{Order, Screen},
    *,
};
use butterpollo_session::{
    state::device_uuid,
    workstation::game::{
        desk::Reel,
        pad::{Maker, PrivatePad, Rumble, Seat, State, Witness},
        play::{Desk, Game as Running, Lease, Pass, Plays, Sound, Stage, Want},
    },
};
use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// Media of one frame or one sound packet.
pub const PICTURE: &[u8] = b"picture";
pub const SOUND: &[u8] = b"sound";
const FRAME: Duration = Duration::from_millis(5);

#[derive(Default)]
pub struct Pc {
    pub vetted: u32,
    pub opened: u32,
    pub started: u32,
    pub closed: u32,
    pub running: bool,
    pub pad: Option<State>,
    pub order: Option<Order>,
    /// The library entry or Windows refuses.
    pub vet: Option<Refusal>,
    pub open: Option<Refusal>,
    /// Runs once while the game starts, as another thread would.
    pub during: Option<Box<dyn FnOnce() + Send>>,
    /// This many times Windows does not confirm the sign-out.
    pub stuck: u32,
}

#[derive(Clone, Default)]
pub struct World(Arc<Mutex<Pc>>);

pub type FakePlays = Plays<World, World, Seat<World, World>>;

impl World {
    pub fn pc(&self) -> MutexGuard<'_, Pc> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn plays(&self) -> (FakePlays, Port) {
        let seat = Seat::new(self.clone(), self.clone());
        let port = seat.port();
        (Plays::new(self.clone(), self.clone(), seat), port)
    }
}

impl Desk for World {
    fn open(
        &mut self,
        _: u64,
        _: &Want,
        _: Instant,
        seat: &mut dyn FnMut(u32) -> Result<(), Refusal>,
    ) -> Result<u32, Refusal> {
        let during = self.pc().during.take();
        if let Some(run) = during {
            run();
        }
        if let Some(refusal) = self.pc().open {
            return Err(refusal);
        }
        seat(7)?;
        self.pc().opened += 1;
        Ok(7)
    }
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        Ok(Lease::new(at, 1))
    }
    fn current(&mut self, _: Lease) -> bool {
        true
    }
    fn start_game(&mut self, _: Stage, _: Instant, go: &dyn Fn() -> bool) -> Result<(), Refusal> {
        if !go() {
            return Err(Refusal::Cancelled);
        }
        let mut pc = self.pc();
        assert!(!pc.running, "a second copy");
        pc.started += 1;
        pc.running = true;
        Ok(())
    }
    fn game(&mut self, _: Stage) -> Running {
        if self.pc().running {
            Running::Running
        } else {
            Running::Exited
        }
    }
    fn close(&mut self, _: u64) -> bool {
        let mut pc = self.pc();
        pc.running = false;
        if pc.stuck > 0 {
            pc.stuck -= 1;
            return false;
        }
        pc.closed += 1;
        true
    }
}

impl Sound for World {
    fn prove(&mut self, at: Stage) -> Result<Lease, Refusal> {
        Ok(Lease::new(at, 1))
    }
    fn current(&mut self, _: Lease) -> bool {
        true
    }
}

struct Plugged(World);

impl PrivatePad for Plugged {
    fn set(&mut self, state: State) -> bool {
        self.0.pc().pad = Some(state);
        true
    }
    fn rumble(&mut self) -> Option<Rumble> {
        None
    }
}

impl Drop for Plugged {
    fn drop(&mut self) {
        self.0.pc().pad = None;
    }
}

impl Maker for World {
    fn plug(&mut self, _: u32) -> Result<Box<dyn PrivatePad>, Refusal> {
        self.pc().pad = Some(State::default());
        Ok(Box::new(Plugged(self.clone())))
    }
}

impl Witness for World {
    fn watch(&mut self, _: Stage) -> Result<u64, Refusal> {
        Ok(1)
    }
    fn reads(&mut self, _: Stage, state: State) -> Result<bool, Refusal> {
        Ok(self.pc().pad == Some(state))
    }
    fn unchanged(&mut self, _: u64) -> bool {
        true
    }
}

struct Film {
    picture: Instant,
    sound: Instant,
}

impl Reel for Film {
    fn due(&self) -> Option<Instant> {
        Some(self.picture)
    }
    fn picture(&mut self, now: Instant, out: &mut Vec<Vec<u8>>) -> Result<(), Refusal> {
        self.picture = now + FRAME;
        out.extend([PICTURE.to_vec(), PICTURE.to_vec()]);
        Ok(())
    }
    fn sound(&mut self, out: &mut Vec<Vec<u8>>) -> Result<(), Refusal> {
        if self.sound <= Instant::now() {
            self.sound += FRAME;
            out.push(SOUND.to_vec());
        }
        Ok(())
    }
}

impl Screen for World {
    fn order(&mut self, order: Order) {
        self.pc().order = Some(order);
    }
    fn stream(&mut self, _: Stage, _: &Arc<Session>, _: Pass) -> Result<Box<dyn Reel>, Refusal> {
        let now = Instant::now();
        Ok(Box::new(Film {
            picture: now,
            sound: now,
        }))
    }
}

/// A provider whose one game already runs with a pad.
#[derive(Clone)]
pub struct Pad {
    world: World,
    plays: Arc<Mutex<FakePlays>>,
    port: Port,
    streamed: Arc<Mutex<Vec<String>>>,
}

impl Pad {
    pub fn plugged() -> Self {
        let world = World::default();
        let (plays, port) = world.plays();
        Self {
            world,
            plays: Arc::new(Mutex::new(plays)),
            port,
            streamed: Arc::default(),
        }
    }

    pub fn bind(&self, launch: &str) {
        let want = Want {
            device: "device".into(),
            app: 1,
        };
        let mut plays = self.plays.lock().unwrap();
        plays.launch(want, launch, &|| true).unwrap();
        let (_, pass) = plays.attach(launch).unwrap();
        self.port.bind(launch, pass);
    }

    pub fn buttons(&self) -> u16 {
        self.world.pc().pad.map_or(0, |state| state.buttons)
    }

    pub fn sticks(&self) -> [i16; 4] {
        self.world.pc().pad.map_or([0; 4], |state| state.sticks)
    }

    pub fn streamed(&self) -> Vec<String> {
        self.streamed.lock().unwrap().clone()
    }
}

impl BackgroundGames for Pad {
    fn check(&self, _: &Client, _: &Game) -> Result<(), &'static str> {
        Ok(())
    }
    fn start(
        &self,
        _: &Shared,
        _: Launch,
        _: Game,
        _: (u32, u32),
        _: &mut dyn FnMut(),
    ) -> anyhow::Result<Launch> {
        anyhow::bail!(mode::UNAVAILABLE)
    }
    fn stream(&self, _: &Media, session: &Arc<Session>) -> anyhow::Result<()> {
        self.streamed
            .lock()
            .unwrap()
            .push(session.launch.id.clone());
        Ok(())
    }
    fn port(&self) -> Option<Port> {
        Some(self.port.clone())
    }
    fn quit(&self, client: &str) -> bool {
        self.plays.lock().unwrap().quit(device_uuid(client))
    }
    fn status(&self) -> Option<Status> {
        self.plays.lock().unwrap().status()
    }
}
