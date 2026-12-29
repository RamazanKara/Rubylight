//! The Xbox 360 pad that works without focus (`gamepad = xinput_x360`, #224).
//!
//! Each pad is a software device of its own, which Rubylight's gamepad driver answers XInput
//! for. It is there as long as this file holds its two handles: the driver hides the pad when
//! the first closes, and Windows removes the device with the second, also when the host dies.

use anyhow::{Context, Result, anyhow, bail};
use rubylight_vgamepad_proto::xinput::{
    HARDWARE_ID, HOST_INTERFACE_GUID, MAX_PADS, container_id,
    host::{Feedback, IOCTL_FEEDBACK, IOCTL_PLUG, IOCTL_SUBMIT, PadIdentity, Submit},
    wire::{BUTTONS, Battery, GUIDE, PadState},
};
use std::{
    collections::BTreeMap,
    ffi::c_void,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::*,
            Enumeration::Pnp::{
                HSWDEVICE, SW_DEVICE_CREATE_INFO, SWDeviceCapabilitiesDriverRequired,
                SWDeviceCapabilitiesRemovable, SWDeviceCapabilitiesSilentInstall, SwDeviceClose,
                SwDeviceCreate,
            },
            Properties::*,
        },
        Foundation::*,
        Storage::FileSystem::*,
        System::IO::DeviceIoControl,
    },
    core::{GUID, HRESULT, PCWSTR, w},
};

const HOST_INTERFACE: GUID = GUID::from_u128(HOST_INTERFACE_GUID);
/// How long Windows may take to start a pad's device. The first one on a PC waits for the
/// driver to be installed on it; the others take a fraction of a second.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a pad that would not start isn't tried again, after its first miss in a row, its
/// second and so on. Every input asks for a missing pad. The first rests are short: after a sleep
/// or an update the driver may only be a moment late, and somebody holds the controller.
const RETRY_AFTER: [Duration; 4] = [
    Duration::from_secs(3),
    Duration::from_secs(6),
    Duration::from_secs(12),
    Duration::from_secs(30),
];
/// Names a player's device may have. A game that still holds a pad that is gone keeps its name
/// taken, so the next pad moves on to another.
const NAMES: u8 = 4;

/// The players that have a pad, for the whole host. XInput has four numbers in a session, and
/// the host keeps to four for all sessions together.
static PLAYERS: Mutex<[bool; MAX_PADS as usize]> = Mutex::new([false; MAX_PADS as usize]);

/// Whether a stream's pads are for the programs of this host's own Windows session alone. The
/// host turns it on while this PC can run a background game: that game has a session of its own,
/// reads every controller it can open, and so stays closed beside a pad that every session reads.
/// The driver then refuses the game's session, as it refuses every other session a game's own pad
/// (the idea of a pad for one session is Nonary's Multiseat, see NOTICE).
static OWN_SESSION_ONLY: AtomicBool = AtomicBool::new(false);

/// See [`OWN_SESSION_ONLY`]. Each pad is asked for when it is plugged in, and keeps the readers
/// it got then.
pub fn keep_stream_pads_to_this_session(keep: bool) {
    if OWN_SESSION_ONLY.swap(keep, Ordering::AcqRel) != keep {
        tracing::info!(
            keep,
            "XInput pads of streams: only this Windows session reads them"
        );
    }
}

/// The one session that may read a stream's pads, `None` for every session. The services'
/// session and one that can't be told are no session a game runs in, and the driver takes
/// neither.
fn stream_session(keep: bool, own: impl FnOnce() -> Option<u32>) -> Option<u32> {
    keep.then(own)
        .flatten()
        .filter(|session| !matches!(*session, 0 | u32::MAX))
}

struct Player(u8);
impl Player {
    fn reserve() -> Result<Self> {
        let mut players = PLAYERS.lock().unwrap();
        let free = players
            .iter()
            .position(|taken| !taken)
            .context(butterpollo_input_policy::xinput_players::XINPUT_FULL)?;
        players[free] = true;
        Ok(Self(free as u8))
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        PLAYERS.lock().unwrap()[usize::from(self.0)] = false;
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn device_name(player: u8, name: u8) -> String {
    match name {
        0 => format!("Pad{player}"),
        _ => format!("Pad{player}_{name}"),
    }
}

/// What Windows says about a software device it was asked for: its instance ID, or why not.
type Created = Mutex<Option<windows::core::Result<String>>>;

struct SoftwareDevice {
    device: HSWDEVICE,
    created: Arc<Created>,
}
// SAFETY: the handle names a device, not a thread's state, and only its owner closes it.
unsafe impl Send for SoftwareDevice {}

/// What Windows is told about a pad's device. An ordinary pad is one somebody plugged in. A
/// `private` pad belongs to a background game that nobody at the PC sees, so it isn't announced
/// there as something to plug in and pull out.
fn capabilities(private: bool) -> u32 {
    let own = SWDeviceCapabilitiesSilentInstall.0 | SWDeviceCapabilitiesDriverRequired.0;
    let pulled_out = if private {
        0
    } else {
        SWDeviceCapabilitiesRemovable.0
    };
    (own | pulled_out) as u32
}

/// Asks Windows to play no sound when the device comes or goes. It does so for a device that says
/// this and whose parent belongs to another container, as every pad's does.
fn no_connect_sound() -> DEVPROPERTY {
    static YES: DEVPROP_BOOLEAN = DEVPROP_TRUE;
    DEVPROPERTY {
        CompKey: DEVPROPCOMPKEY {
            Key: DEVPKEY_Device_NoConnectSound,
            Store: DEVPROP_STORE_SYSTEM,
            LocaleName: PCWSTR::null(),
        },
        Type: DEVPROP_TYPE_BOOLEAN,
        BufferSize: size_of::<DEVPROP_BOOLEAN>() as u32,
        Buffer: (&raw const YES).cast_mut().cast(),
    }
}

/// Whether a pad comes and goes without a sound at the PC. A private one does, as nobody there
/// has anything to do with it. Its last `name` is tried without that wish, in case Windows
/// refuses it: a pad with a sound is better than none.
fn silent(private: bool, name: u8) -> bool {
    private && name + 1 < NAMES
}

impl SoftwareDevice {
    fn create(name: &str, player: u8, private: bool, silent: bool) -> Result<Self> {
        let name = wide(name);
        // A list of strings ends with an empty one.
        let hardware_ids = wide(&format!("{HARDWARE_ID}\0"));
        let container = GUID::from_u128(container_id(player));
        let info = SW_DEVICE_CREATE_INFO {
            cbSize: size_of::<SW_DEVICE_CREATE_INFO>() as u32,
            pszInstanceId: PCWSTR(name.as_ptr()),
            pszzHardwareIds: PCWSTR(hardware_ids.as_ptr()),
            pContainerId: &container,
            CapabilityFlags: capabilities(private),
            pszDeviceDescription: w!("Rubylight Xbox 360 Controller"),
            ..Default::default()
        };
        let quiet = [no_connect_sound()];
        let created = Arc::new(Created::default());
        let context = Arc::into_raw(created.clone());
        // SAFETY: every pointer in `info` and `quiet` outlives the call. `context` is one
        // reference to `created`, which `on_created` takes back; if Windows never calls it, the
        // reference stays, so the callback can't meet freed memory however late it comes.
        let device = unsafe {
            SwDeviceCreate(
                w!("RubylightXInput"),
                w!("HTREE\\ROOT\\0"),
                &info,
                silent.then_some(&quiet),
                Some(on_created),
                Some(context.cast()),
            )
        };
        match device {
            Ok(device) => Ok(Self { device, created }),
            Err(error) => {
                // SAFETY: a refused call has no callback, so the reference is still ours.
                drop(unsafe { Arc::from_raw(context) });
                Err(error).context("Windows would not create the controller's device")
            }
        }
    }

    /// The instance ID, once Windows has made the device.
    fn instance(&self, until: Instant, cancelled: &AtomicBool) -> Result<String> {
        wait_unless(cancelled, until, || self.created.lock().unwrap().take())
            .context("Windows did not create the controller's device in time")?
            .context("Windows could not create the controller's device")
    }
}
impl Drop for SoftwareDevice {
    fn drop(&mut self) {
        // SAFETY: `SwDeviceCreate` returned this handle, and it is closed once.
        unsafe { SwDeviceClose(self.device) };
    }
}

unsafe extern "system" fn on_created(
    _device: HSWDEVICE,
    result: HRESULT,
    context: *const c_void,
    instance: PCWSTR,
) {
    // SAFETY: `context` is the reference `SoftwareDevice::create` gave away, and Windows calls
    // back once per device.
    let created = unsafe { Arc::from_raw(context.cast::<Created>()) };
    // SAFETY: on success Windows passes a terminated string that lives through the callback.
    let instance = result
        .ok()
        .and_then(|()| Ok(unsafe { instance.to_string() }?));
    *created.lock().unwrap() = Some(instance);
}

/// Asks `check` every few milliseconds until it has something or the time is up.
fn wait_until<T>(until: Instant, mut check: impl FnMut() -> Option<T>) -> Option<T> {
    loop {
        if let Some(found) = check() {
            return Some(found);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// [`wait_until`], which also ends when nobody wants the answer any more.
fn wait_unless<T>(
    cancelled: &AtomicBool,
    until: Instant,
    mut check: impl FnMut() -> Option<T>,
) -> Option<T> {
    wait_until(until, || {
        if cancelled.load(Ordering::Acquire) {
            return Some(None);
        }
        check().map(Some)
    })
    .flatten()
}

/// The path of the host's interface on a device, once the driver runs on it.
fn host_interface(instance: &[u16]) -> Option<Vec<u16>> {
    interfaces(&HOST_INTERFACE, Some(instance))?
        .into_iter()
        .next()
}

/// The paths of the present devices with an interface of `class`, each terminated: those of the
/// device `instance` (terminated), or of all. `None` when Windows didn't give the whole list.
pub(crate) fn interfaces(class: &GUID, instance: Option<&[u16]>) -> Option<Vec<Vec<u16>>> {
    if instance.is_some_and(|instance| instance.last() != Some(&0)) {
        return None;
    }
    let instance = instance.map_or(PCWSTR::null(), |instance| PCWSTR(instance.as_ptr()));
    let mut len = 0;
    // SAFETY: `instance` is terminated or null and `len` receives the size in characters.
    let found = unsafe {
        CM_Get_Device_Interface_List_SizeW(
            &mut len,
            class,
            instance,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    if found != CR_SUCCESS || !(1..=65536).contains(&len) {
        return None;
    }
    let mut paths = vec![0u16; len as usize];
    // SAFETY: as above; `paths` has the size Windows asked for.
    let found = unsafe {
        CM_Get_Device_Interface_ListW(
            class,
            instance,
            &mut paths,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    (found == CR_SUCCESS && paths.ends_with(&[0])).then(|| listed(&paths))
}

/// The strings of a list that ends with an empty one.
fn listed(list: &[u16]) -> Vec<Vec<u16>> {
    list.split_inclusive(|&unit| unit == 0)
        .take_while(|path| path.len() > 1)
        .map(<[u16]>::to_vec)
        .collect()
}

/// Opens a device by its terminated path.
pub(super) fn open(path: &[u16], access: u32) -> windows::core::Result<OwnedHandle> {
    if path.last() != Some(&0) {
        return Err(ERROR_INVALID_PARAMETER.into());
    }
    // SAFETY: `path` is terminated, and the new handle goes to its only owner.
    unsafe {
        let handle = CreateFileW(
            PCWSTR(path.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )?;
        Ok(OwnedHandle::from_raw_handle(handle.0))
    }
}

/// The number Device Manager shows for a device that doesn't run ("Code 52").
fn problem(instance: &[u16]) -> Option<u32> {
    let mut node = 0;
    let mut state = CM_DEVNODE_STATUS_FLAGS::default();
    let mut problem = CM_PROB::default();
    // SAFETY: `instance` is terminated and the three locals receive the answers.
    let known = unsafe {
        CM_Locate_DevNodeW(
            &mut node,
            PCWSTR(instance.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        ) == CR_SUCCESS
            && CM_Get_DevNode_Status(&mut state, &mut problem, node, 0) == CR_SUCCESS
    };
    (known && problem.0 != 0).then_some(problem.0)
}

/// Creates the device and opens the host's side of it.
fn start(
    name: &str,
    player: u8,
    private: bool,
    silent: bool,
    until: Instant,
    cancelled: &AtomicBool,
) -> Result<(OwnedHandle, SoftwareDevice)> {
    let device = SoftwareDevice::create(name, player, private, silent)?;
    let instance = wide(&device.instance(until, cancelled)?);
    let Some(path) = wait_unless(cancelled, until, || host_interface(&instance)) else {
        match problem(&instance) {
            Some(code) => bail!("Windows did not start the controller's driver (Code {code})"),
            None => bail!("the controller's driver did not start in time"),
        }
    };
    let handle = open(&path, GENERIC_READ.0 | GENERIC_WRITE.0)
        .context("the gamepad driver did not let the host open the controller")?;
    Ok((handle, device))
}

/// One request to a pad's driver, and how many bytes it answered.
pub(super) fn control(
    handle: &OwnedHandle,
    code: u32,
    input: &[u8],
    output: &mut [u8],
) -> windows::core::Result<usize> {
    let mut written = 0;
    // SAFETY: both buffers live through this synchronous call, with their own lengths.
    unsafe {
        DeviceIoControl(
            HANDLE(handle.as_raw_handle()),
            code,
            (!input.is_empty()).then_some(input.as_ptr().cast()),
            input.len() as u32,
            (!output.is_empty()).then_some(output.as_mut_ptr().cast()),
            output.len() as u32,
            Some(&mut written),
            None,
        )?;
    }
    Ok(written as usize)
}

/// A pad that no longer takes requests has lost its device: the host never sends one the driver
/// refuses. The pads create it again on this error, as after a sleep.
fn gone(error: windows::core::Error) -> anyhow::Error {
    anyhow::Error::new(windows::core::Error::from(ERROR_DEVICE_REMOVED))
        .context(format!("the controller's device is gone ({error})"))
}

fn state(buttons: u32, left: u8, right: u8, sticks: &[i16; 4]) -> PadState {
    // Moonlight's lower half is XInput's own order. Its Misc button (Share) has no place on an
    // Xbox 360 pad and is Guide here, as on the ViGEmBus one.
    let misc = if buttons & 0x20_0000 != 0 { GUIDE } else { 0 };
    PadState {
        buttons: (buttons as u16 & BUTTONS) | misc,
        left_trigger: left,
        right_trigger: right,
        left_x: sticks[0],
        left_y: sticks[1],
        right_x: sticks[2],
        right_y: sticks[3],
    }
}

/// Moonlight's battery (`LI_BATTERY_STATE_*`, percent or 255) in XInput's four steps. Only a
/// controller that runs on its battery has one here: XInput can't say that it is charging.
fn battery(state: u8, percent: u8) -> Battery {
    const DISCHARGING: u8 = 2;
    if state != DISCHARGING {
        return Battery::default();
    }
    let (kind, level) = match percent {
        0..10 => (Battery::NIMH, 0),
        10..40 => (Battery::NIMH, 1),
        40..70 => (Battery::NIMH, 2),
        70..=100 => (Battery::NIMH, Battery::FULL),
        _ => (Battery::UNKNOWN, Battery::FULL),
    };
    Battery { kind, level }
}

/// The motors as Moonlight's rumble report, when a game changed them since `seen`.
fn rumble(seen: &mut u32, feedback: Feedback) -> Option<(u16, Vec<u8>)> {
    if std::mem::replace(seen, feedback.sequence) == feedback.sequence {
        return None;
    }
    let mut report = vec![0; 8];
    report[..2].copy_from_slice(&(u16::from(feedback.large_motor) * 257).to_le_bytes());
    report[2..4].copy_from_slice(&(u16::from(feedback.small_motor) * 257).to_le_bytes());
    Some((4, report))
}

/// The driver's side of a pad that runs.
pub(super) trait Device: Send {
    fn submit(&self, next: Submit) -> Result<()>;
    fn feedback(&self) -> Result<Feedback>;
}

struct DriverPad {
    // In the order they go: the driver hides the pad, then Windows removes the device.
    handle: OwnedHandle,
    _device: SoftwareDevice,
}
impl DriverPad {
    /// `private` is a background game's pad, which nobody at the PC sees. A stream's pad for
    /// its own session alone is still one that somebody plugged in there.
    fn plug(
        player: u8,
        session: Option<u32>,
        private: bool,
        cancelled: &AtomicBool,
    ) -> Result<Box<dyn Device>> {
        let until = Instant::now() + START_TIMEOUT;
        let mut name = 0;
        let (handle, device) = loop {
            let named = device_name(player, name);
            let silent = silent(private, name);
            match start(&named, player, private, silent, until, cancelled) {
                Ok(started) => break started,
                Err(error) => {
                    name += 1;
                    if name == NAMES || Instant::now() >= until || cancelled.load(Ordering::Acquire)
                    {
                        return Err(error);
                    }
                    tracing::debug!(
                        player,
                        error = format!("{error:#}"),
                        "an XInput pad's device did not start; trying its next name"
                    );
                }
            }
        };
        if cancelled.load(Ordering::Acquire) {
            bail!("the controller left before its device had started");
        }
        let identity = PadIdentity { player, session };
        control(&handle, IOCTL_PLUG, &identity.to_bytes(), &mut [])
            .context("the gamepad driver refused the controller")?;
        Ok(Box::new(Self {
            handle,
            _device: device,
        }))
    }
}
impl Device for DriverPad {
    fn submit(&self, next: Submit) -> Result<()> {
        control(&self.handle, IOCTL_SUBMIT, &next.to_bytes(), &mut [])
            .map(|_| ())
            .map_err(gone)
    }
    fn feedback(&self) -> Result<Feedback> {
        let mut reply = [0; Feedback::LEN];
        let len = control(&self.handle, IOCTL_FEEDBACK, &[], &mut reply).map_err(gone)?;
        Feedback::from_bytes(&reply[..len])
            .context("the gamepad driver's rumble answer has another format")
    }
}

struct Pad {
    // The player is free for another once the device is gone.
    device: Box<dyn Device>,
    _player: Player,
    last: Submit,
    /// The last [`Feedback::sequence`] a game's motors were read at.
    rumble: u32,
}
impl Pad {
    fn submit(&mut self, next: Submit) -> Result<()> {
        self.device.submit(next)?;
        self.last = next;
        Ok(())
    }
}

/// What a start and the client that waits for it share.
#[derive(Default)]
struct Handover {
    cancelled: AtomicBool,
    ended: Mutex<Option<Result<Pad>>>,
}
impl Handover {
    /// The start's thread hands its pad over, or unplugs it when nobody wants it any more. The
    /// lock leaves no moment in between, so no pad stays plugged in without a controller.
    fn finish(&self, ended: Result<Pad>) {
        let mut place = self.ended.lock().unwrap();
        if !self.cancelled.load(Ordering::Acquire) {
            *place = Some(ended);
        }
    }
}

/// Tells a start that nobody waits for it any more, and unplugs a pad it has handed over.
struct CancelOnDrop(Arc<Handover>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancelled.store(true, Ordering::Release);
        let unwanted = self.0.ended.lock().unwrap().take();
        drop(unwanted);
    }
}

/// A pad whose device Windows still starts, on a thread of its own.
struct Starting {
    thread: JoinHandle<()>,
    cancel: CancelOnDrop,
    /// What the controller holds meanwhile. The pad begins with it.
    wanted: Submit,
}

enum Place {
    Starting(Starting),
    Ready(Pad),
}

/// Player light, the session that may read the pad, whether it is a background game's.
type Plug = dyn Fn(u8, Option<u32>, bool, &AtomicBool) -> Result<Box<dyn Device>> + Send + Sync;

/// Whose pads a client's are, which says who may read each of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Readers {
    /// One session alone, or every session: what the tests ask for.
    #[cfg(test)]
    Fixed(Option<u32>),
    /// A stream at the PC: what [`keep_stream_pads_to_this_session`] says when the pad is
    /// plugged in.
    Stream,
    /// A background game in its session, which nobody at the PC sees.
    Game(u32),
}

impl Readers {
    fn session(self) -> Option<u32> {
        match self {
            #[cfg(test)]
            Self::Fixed(session) => session,
            Self::Stream => stream_session(OWN_SESSION_ONLY.load(Ordering::Acquire), || {
                crate::process::current_session().ok()
            }),
            Self::Game(session) => Some(session),
        }
    }

    fn private(self) -> bool {
        matches!(self, Self::Game(_))
    }
}

/// One client's pads that work without focus. A pad may take [`START_TIMEOUT`] to start, and the
/// client's other pads play on meanwhile.
pub(super) struct Client {
    pads: BTreeMap<u32, Place>,
    /// Starts whose controller left. Each may hold its player number for a moment longer.
    leaving: Vec<JoinHandle<()>>,
    /// Who may read these pads.
    readers: Readers,
    /// When a pad last would not start, and why.
    failed: Option<(Instant, String)>,
    /// How many starts in a row have failed.
    misses: usize,
    /// [`DriverPad::plug`]; tests need no driver.
    plug: Arc<Plug>,
}
impl Client {
    /// Pads for `session` alone or for every session.
    #[cfg(test)]
    pub(super) fn open(session: Option<u32>) -> Self {
        Self::with(Readers::Fixed(session))
    }
    /// A stream's pads at the PC, each for whom [`keep_stream_pads_to_this_session`] says when
    /// it is plugged in.
    pub(super) fn of_stream() -> Self {
        Self::with(Readers::Stream)
    }
    /// The pad of a background game in `session`, which nobody at the PC sees.
    pub(super) fn of_game(session: u32) -> Self {
        Self::with(Readers::Game(session))
    }
    fn with(readers: Readers) -> Self {
        Self {
            pads: BTreeMap::new(),
            leaving: Vec::new(),
            readers,
            failed: None,
            misses: 0,
            plug: Arc::new(DriverPad::plug),
        }
    }
    /// The slot's pad, with a start that has ended taken in. A slot without one says that its
    /// device is gone, on which the pads ask for it again.
    fn place(&mut self, slot: u32) -> Result<&mut Place> {
        if let Some(Place::Starting(starting)) = self.pads.get(&slot)
            && starting.thread.is_finished()
            && let Some(Place::Starting(starting)) = self.pads.remove(&slot)
        {
            let _ = starting.thread.join();
            let ended = starting.cancel.0.ended.lock().unwrap().take();
            match ended.unwrap_or_else(|| Err(anyhow!("starting the controller panicked"))) {
                Ok(mut pad) => {
                    self.failed = None;
                    self.misses = 0;
                    let sent = pad.submit(starting.wanted);
                    self.pads.insert(slot, Place::Ready(pad));
                    sent?;
                }
                Err(error) => {
                    let why = format!("{error:#}");
                    tracing::warn!(slot, error = why, "an XInput pad did not start");
                    // Several pads that fail together, as after a sleep, are one miss.
                    if self.resting().is_none() {
                        self.misses += 1;
                    }
                    self.failed = Some((Instant::now(), why));
                }
            }
        }
        if !self.pads.contains_key(&slot) {
            let why = self.failed.as_ref().map(|(_, why)| why.clone());
            return Err(
                anyhow::Error::new(windows::core::Error::from(ERROR_DEVICE_REMOVED))
                    .context(why.unwrap_or_else(|| format!("no XInput pad in slot {slot}"))),
            );
        }
        Ok(self.pads.get_mut(&slot).expect("the slot has a pad"))
    }
    /// Why no pad may start now: one failed a moment ago.
    fn resting(&self) -> Option<&str> {
        self.failure().map(|(_, why)| why)
    }
    /// The last failed start and its reason, until pads may start again.
    pub(super) fn failure(&self) -> Option<(Instant, &str)> {
        let (when, why) = self.failed.as_ref()?;
        let rest = RETRY_AFTER[self.misses.clamp(1, RETRY_AFTER.len()) - 1];
        (when.elapsed() < rest).then_some((*when, why.as_str()))
    }
    /// Whether games can see the slot's pad.
    pub(super) fn started(&self, slot: u32) -> bool {
        matches!(self.pads.get(&slot), Some(Place::Ready(_)))
    }
    fn remove(&mut self, slot: u32) {
        self.leaving.retain(|thread| !thread.is_finished());
        if let Some(Place::Starting(Starting { thread, cancel, .. })) = self.pads.remove(&slot) {
            drop(cancel);
            self.leaving.push(thread);
        }
    }
    fn reserve(&mut self) -> Result<Player> {
        Player::reserve().or_else(|full| {
            if self.leaving.is_empty() {
                return Err(full);
            }
            // They were told to stop, so this takes milliseconds.
            for thread in self.leaving.drain(..) {
                let _ = thread.join();
            }
            Player::reserve()
        })
    }
    /// Starts a pad and returns at once; [`Self::submit`] and [`Self::feedback`] take it in,
    /// and [`Self::started`] says when.
    pub(super) fn plug(&mut self, slot: u32) -> Result<()> {
        // The old pad gives its player number back first.
        self.remove(slot);
        let player = self.reserve()?;
        if let Some(why) = self.resting() {
            bail!("{why}");
        }
        let cancel = CancelOnDrop(Arc::default());
        let (plug, handover) = (self.plug.clone(), cancel.0.clone());
        let (session, private) = (self.readers.session(), self.readers.private());
        let thread = std::thread::Builder::new()
            .name("xinput-pad-start".into())
            .spawn(move || {
                let asked = Instant::now();
                let started = plug(player.0, session, private, &handover.cancelled).map(|device| {
                    tracing::info!(
                        player = player.0,
                        started_ms = asked.elapsed().as_millis() as u64,
                        "an XInput pad started"
                    );
                    Pad {
                        device,
                        _player: player,
                        last: Submit::default(),
                        rumble: 0,
                    }
                });
                handover.finish(started);
            })
            .context("no thread to start the controller on")?;
        let starting = Starting {
            thread,
            cancel,
            wanted: Submit::default(),
        };
        self.pads.insert(slot, Place::Starting(starting));
        Ok(())
    }
    /// Removes the pad, if the slot has one: a pad that never started is gone already.
    pub(super) fn unplug(&mut self, slot: u32) {
        self.remove(slot);
    }
    fn send(&mut self, slot: u32, change: impl FnOnce(Submit) -> Submit) -> Result<()> {
        match self.place(slot)? {
            Place::Ready(pad) => pad.submit(change(pad.last)),
            Place::Starting(starting) => {
                starting.wanted = change(starting.wanted);
                Ok(())
            }
        }
    }
    pub(super) fn submit(
        &mut self,
        slot: u32,
        buttons: u32,
        left: u8,
        right: u8,
        sticks: &[i16; 4],
    ) -> Result<()> {
        let state = state(buttons, left, right, sticks);
        self.send(slot, |last| Submit { state, ..last })
    }
    pub(super) fn battery(&mut self, slot: u32, state: u8, percent: u8) -> Result<()> {
        let battery = battery(state, percent);
        self.send(slot, |last| Submit { battery, ..last })
    }
    pub(super) fn feedback(&mut self, slot: u32) -> Result<Option<(u16, Vec<u8>)>> {
        // Nothing to ask for again yet, so no poll has to fail for it.
        if !self.pads.contains_key(&slot) && self.resting().is_some() {
            return Ok(None);
        }
        match self.place(slot)? {
            Place::Ready(pad) => {
                let feedback = pad.device.feedback()?;
                Ok(rumble(&mut pad.rumble, feedback))
            }
            Place::Starting(_) => Ok(None),
        }
    }
}

#[cfg(test)]
#[path = "xinput_pad_driver_tests.rs"]
mod driver_tests;
#[cfg(test)]
#[path = "xinput_pad_tests.rs"]
pub(super) mod tests;
