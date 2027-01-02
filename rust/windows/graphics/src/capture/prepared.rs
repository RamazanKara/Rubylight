//! The GPU devices of a stream, made while its launch still starts the game and the client still
//! negotiates. Opening them takes 100 to 250 ms, needs nothing the client says, and otherwise
//! begins only with PLAY.
//!
//! They are made after the stream's display is in place, never before: Windows hands out a stale
//! adapter while the process holds a device older than a display that arrived, and Desktop
//! Duplication then loses access at once. A later launch's display waits until they are gone
//! ([`super::ahead`]). The first capture that opens on the same GPU takes the
//! D3D11 device; the compute queue is the one every capture and encoder on a GPU shares, held here
//! until then. What nobody takes is let go when the stream's encoder exists or after [`EXPIRY`].

use anyhow::{Context, Result};
use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::LUID,
    Graphics::{
        Direct3D11::{ID3D11Device, ID3D11DeviceContext},
        Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4},
    },
};

/// How long prepared devices wait for their stream. A client has 30 s to connect after the launch
/// reply; preparation commands before it can take longer, and the stream then makes its own.
const EXPIRY: Duration = Duration::from_secs(45);
/// How long a capture waits for devices still being made, instead of making a second pair beside
/// them. Making them takes less, unless the driver hangs, which the capture's own try then shows.
const FINISH: Duration = Duration::from_millis(1500);

type Luid = (u32, i32);

pub(super) struct Devices {
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
    /// The GPU's shared queue, which lives as long as someone holds it: the capture and the
    /// encoders find this one ([`crate::compute::Compute::for_device_for_config`]).
    pub(super) queue: Option<Arc<crate::compute::Compute>>,
    /// What the conversion made ahead left on the device ([`warm_conversion`]).
    pub(super) shaders: Arc<crate::gpu_color::Shaders>,
    /// Until the stream holds the process's GPU scheduling class itself, or nobody came.
    _class: Option<crate::gpu_priority::Raised>,
    /// Last, so that it goes after them. A capture that takes the devices lets it go.
    _early: super::ahead::Early,
}
// SAFETY: D3D11 devices are free-threaded. The immediate context is used by one thread at a time:
// the one that made it until it is stored, then the one that takes it out of the slot.
unsafe impl Send for Devices {}

enum Slot<T> {
    Making,
    Made(T),
}
/// Devices for one GPU, made for the launch with this token.
struct Entry<T> {
    gpu: Luid,
    token: u64,
    slot: Slot<T>,
}
struct Contents<T> {
    /// The last token given out.
    issued: u64,
    /// Tokens up to this one are void: what they make was let go before it was there.
    void: u64,
    /// Token of a `"gpu-prepare"` thread currently resolving which GPU its display sits on,
    /// before [`Shelf::begin`] announces `Slot::Making`. While set and non-void, a fast
    /// stream (e.g. Native connecting 1 ms after display prep) waits for resolution instead
    /// of missing the prepared devices and opening a competing D3D11/D3D12 pair.
    resolving: Option<u64>,
    entry: Option<Entry<T>>,
}
/// The one pair of devices being made or waiting.
struct Shelf<T> {
    contents: Mutex<Contents<T>>,
    changed: Condvar,
}

impl<T> Shelf<T> {
    const fn new() -> Self {
        Self {
            contents: Mutex::new(Contents {
                issued: 0,
                void: 0,
                resolving: None,
                entry: None,
            }),
            changed: Condvar::new(),
        }
    }
    fn lock(&self) -> MutexGuard<'_, Contents<T>> {
        self.contents.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// A launch's place. Taken before its thread starts, so that a [`Self::clear`] meanwhile
    /// counts for it although it holds nothing yet.
    #[cfg(test)]
    fn ticket(&self) -> u64 {
        let mut contents = self.lock();
        contents.issued += 1;
        contents.issued
    }
    /// Like [`Self::ticket`], and marks the token as actively resolving its GPU until
    /// [`Self::begin`] or [`Self::cancel_resolving`] runs.
    fn reserve(&self) -> u64 {
        let mut contents = self.lock();
        contents.issued += 1;
        let token = contents.issued;
        contents.resolving = Some(token);
        token
    }
    /// Clears a pending GPU lookup when `prepare` could not resolve the GPU or failed to spawn,
    /// waking any capture waiting in [`Self::take`].
    fn cancel_resolving(&self, token: u64) {
        let mut contents = self.lock();
        if contents.resolving == Some(token) {
            contents.resolving = None;
            drop(contents);
            self.changed.notify_all();
        }
    }
    /// Capture taking its device is the usual handoff, not cancellation.
    /// It still needs this queue's shaders when the first image arrives.
    fn current(&self, token: u64) -> bool {
        let contents = self.lock();
        token == contents.issued && token > contents.void
    }
    /// Announces devices for `gpu`; those of an earlier launch are let go. `false` when a clear or
    /// a later launch came first, and nothing need be made.
    fn begin(&self, gpu: Luid, token: u64) -> bool {
        let mut contents = self.lock();
        let was_resolving = contents.resolving == Some(token);
        if was_resolving {
            contents.resolving = None;
        }
        let late = contents.entry.as_ref().is_some_and(|e| e.token > token);
        if token <= contents.void || late {
            drop(contents);
            if was_resolving {
                self.changed.notify_all();
            }
            return false;
        }
        let earlier = contents.entry.replace(Entry {
            gpu,
            token,
            slot: Slot::Making,
        });
        drop(contents);
        self.changed.notify_all();
        drop(earlier);
        true
    }
    /// Stores what `begin` announced, then waits here until it is taken, let go or `expiry` ends.
    /// Whatever is left is dropped on this thread, outside the lock.
    fn offer(&self, token: u64, made: Option<T>, expiry: Duration, ready: impl FnOnce()) {
        let ours =
            |contents: &Contents<T>| contents.entry.as_ref().is_some_and(|e| e.token == token);
        let mut contents = self.lock();
        let Some(gpu) = contents
            .entry
            .as_ref()
            .filter(|e| e.token == token)
            .map(|e| e.gpu)
        else {
            drop(contents);
            drop(made);
            return;
        };
        contents.entry = made.map(|made| Entry {
            gpu,
            token,
            slot: Slot::Made(made),
        });
        drop(contents);
        self.changed.notify_all();
        ready();
        let (mut contents, _) = self
            .changed
            .wait_timeout_while(self.lock(), expiry, |contents| ours(contents))
            .unwrap_or_else(PoisonError::into_inner);
        let left = if ours(&contents) {
            contents.entry.take()
        } else {
            None
        };
        drop(contents);
        drop(left);
    }
    /// The devices for `gpu`, waiting up to `finish` for those being resolved or made.
    fn take(&self, gpu: Luid, finish: Duration) -> Option<T> {
        let (mut contents, _) = self
            .changed
            .wait_timeout_while(self.lock(), finish, |contents| {
                contents.resolving.is_some_and(|t| t > contents.void)
                    || matches!(&contents.entry, Some(Entry { gpu: of, slot: Slot::Making, .. }) if *of == gpu)
            })
            .unwrap_or_else(PoisonError::into_inner);
        let taken = contents
            .entry
            .take_if(|entry| entry.gpu == gpu && matches!(entry.slot, Slot::Made(_)));
        drop(contents);
        self.changed.notify_all();
        match taken?.slot {
            Slot::Made(made) => Some(made),
            Slot::Making => None,
        }
    }
    /// Lets go of whatever nobody took, and of what earlier launches are still making.
    fn clear(&self) {
        let mut contents = self.lock();
        contents.void = contents.issued;
        contents.resolving = None;
        let left = contents.entry.take();
        drop(contents);
        self.changed.notify_all();
        drop(left);
    }
}

static SHELF: Shelf<Devices> = Shelf::new();

/// Lets a launch wait until the devices it started making are ready, or were not made after all.
pub struct Preparing(std::sync::mpsc::Receiver<()>);
impl Preparing {
    /// Waits up to `limit`, or until `stop` says that nobody needs them any more. `false` when
    /// they are still being made after `limit`.
    pub fn wait(&self, limit: Duration, stop: &dyn Fn() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if stop() {
                return true;
            }
            // The other end is dropped when the devices are ready.
            if self.0.recv_timeout(Duration::from_millis(50))
                == Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
            {
                return true;
            }
        }
        false
    }
}

/// Starts making the devices a stream of `output` with `config` will open, on a thread of their
/// own. `done` is told how long it took once they are ready. Call it once the display is in place.
/// With Desktop Duplication, which always captures on the display's own GPU, nothing is made.
/// `ten_bit`: the client asked for HDR, so its conversion writes 10-bit pictures.
pub fn prepare(
    output: &str,
    config: &butterpollo_config::config::Config,
    ten_bit: bool,
    can_warm: impl Fn() -> bool + Send + 'static,
    done: impl FnOnce(Instant, Duration) + Send + 'static,
) -> Preparing {
    let (making, ready) = std::sync::mpsc::channel::<()>();
    let preparing = Preparing(ready);
    if butterpollo_media_policy::encoder_gpu::display_bound(config.get("capture", "auto")) {
        return preparing;
    }
    let (output, config) = (output.to_owned(), config.clone());
    struct ResolveGuard(u64);
    impl Drop for ResolveGuard {
        fn drop(&mut self) {
            SHELF.cancel_resolving(self.0);
        }
    }
    let token = SHELF.reserve();
    let resolving = ResolveGuard(token);
    let spawned = std::thread::Builder::new()
        .name("gpu-prepare".into())
        .spawn(move || {
            let _resolving = resolving;
            let began = Instant::now();
            let luid = match super::stream_gpu(
                &output,
                config.get("adapter_name", ""),
                config.get("adapter_pnp_id", ""),
            ) {
                Ok((_, luid)) => luid,
                Err(error) => {
                    tracing::debug!(error = %format!("{error:#}"), "the stream's GPU is unknown; nothing is made ahead");
                    return;
                }
            };
            if !SHELF.begin(luid, token) {
                return;
            }
            drop(_resolving);
            let made = make(luid, &config, ten_bit);
            match &made {
                Ok(_) => done(began, began.elapsed()),
                Err(error) => {
                    tracing::debug!(error = %format!("{error:#}"), "GPU devices were not made ahead; the capture makes its own");
                }
            }
            drop(making);
            // Publish first. Capture can take the device even if the driver
            // is still translating bytecode. No device-opening code here.
            let queue = made.as_ref().ok().and_then(|devices| devices.queue.clone());
            SHELF.offer(token, made.ok(), EXPIRY, move || {
                let stop = || !SHELF.current(token) || !can_warm();
                if let Some(queue) = queue
                    && !stop()
                    && let Err(error) = queue.warm_yuv(&stop)
                {
                    tracing::debug!(%error, "the encoder will prepare its own colour conversion");
                }
            });
        });
    if let Err(error) = spawned {
        tracing::debug!(%error, "GPU devices are not made ahead: no thread");
    }
    preparing
}

/// Nothing prepared may stay: a display is about to be made (see the top of this file), the
/// launch failed, or the stream has its encoder or ended. What is still being made is let go too.
pub fn release() {
    SHELF.clear();
}

/// The devices prepared for the GPU of `adapter`, if some were made and still work.
pub(super) fn take(adapter: &IDXGIAdapter1) -> Option<Devices> {
    // SAFETY: `adapter` is a live DXGI adapter; GetDesc1 returns an owned struct.
    let luid = unsafe { adapter.GetDesc1() }.ok()?.AdapterLuid;
    let devices = SHELF.take((luid.LowPart, luid.HighPart), FINISH)?;
    // SAFETY: the device is live; the call only reads its state.
    unsafe { devices.device.GetDeviceRemovedReason() }.ok()?;
    Some(devices)
}

/// How long the conversion made ahead waits for the GPU once the driver has translated its shader.
const CONVERSION: Duration = Duration::from_secs(5);

/// Has Intel's driver translate the colour conversion's shaders now. On a UHD 620 that took over
/// ten seconds for the one shader that does everything, inside a stream's first picture, and
/// clients give up after ten (#257).
/// AMD's and NVIDIA's encoders convert on the D3D12 queue instead.
fn warm_conversion(
    adapter: &IDXGIAdapter1,
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    ten_bit: bool,
    tone_map: bool,
) -> Arc<crate::gpu_color::Shaders> {
    let shaders = Arc::<crate::gpu_color::Shaders>::default();
    // SAFETY: `adapter` is a live DXGI adapter; GetDesc1 returns an owned struct.
    let vendor = unsafe { adapter.GetDesc1() }.map_or(0, |desc| desc.VendorId);
    if butterpollo_media_policy::encoder_gpu::is_intel(vendor) {
        let gpu =
            super::Device::converting(device.clone(), context.clone(), vendor, shaders.clone());
        match crate::gpu_color::warm(&gpu, ten_bit, tone_map, CONVERSION) {
            Ok(took) => tracing::info!(
                shader_ms = took.shader.as_millis() as u64,
                dispatch_ms = took.dispatch.as_millis() as u64,
                finish_ms = took.finish.as_millis() as u64,
                driver = %crate::qsv::driver_version(device),
                shader_cache = %crate::gpu_color::shader_cache(device),
                "colour conversion made ready before the client connects"
            ),
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "the colour conversion could not be made ready ahead; the first picture waits for it");
            }
        }
    }
    shaders
}

fn make(luid: Luid, config: &butterpollo_config::config::Config, ten_bit: bool) -> Result<Devices> {
    let early = super::ahead::early();
    // SAFETY: the factory is a live COM object and the adapter it returns is owned.
    let adapter: IDXGIAdapter1 = unsafe {
        CreateDXGIFactory1::<IDXGIFactory4>()?.EnumAdapterByLuid(LUID {
            LowPart: luid.0,
            HighPart: luid.1,
        })
    }
    .context("the stream's GPU is not listed")?;
    // SAFETY: `adapter` is a live DXGI adapter; GetDesc1 returns an owned struct.
    let desc = unsafe { adapter.GetDesc1() }?;
    // Before the queue, as in a capture that makes its own devices: Windows is told how to schedule
    // this process before the queue every picture goes through exists.
    let class = crate::gpu_priority::raise_ahead(desc.VendorId, desc.AdapterLuid, config)
        .inspect_err(|error| tracing::debug!(%error, "GPU priority remains at the process default"))
        .ok();
    let (device, context) = super::device::create_d3d11(&adapter)?;
    let queue = crate::compute::Compute::for_device_for_config(&device, config)
        .inspect_err(
            |error| tracing::debug!(error = %format!("{error:#}"), "no compute queue ahead"),
        )
        .ok();
    let tone_map = config.hdr_sdr_tone_map();
    let shaders = warm_conversion(&adapter, &device, &context, ten_bit, tone_map);
    Ok(Devices {
        device,
        context,
        queue,
        shaders,
        _class: class,
        _early: early,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    const GPU: Luid = (7, 0);
    const STUCK: Duration = Duration::from_secs(30);

    struct Pair<'a>(&'a AtomicU32);
    impl Drop for Pair<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    #[test]
    fn a_capture_waits_for_devices_being_made_and_takes_them() {
        let dropped = AtomicU32::new(0);
        let shelf = Shelf::new();
        assert!(shelf.begin(GPU, shelf.ticket()));
        std::thread::scope(|scope| {
            let capture = scope.spawn(|| shelf.take(GPU, STUCK));
            shelf.offer(1, Some(Pair(&dropped)), STUCK, || {});
            let taken = capture.join().unwrap();
            assert!(taken.is_some());
            assert_eq!(dropped.load(Ordering::Acquire), 0);
        });
        assert!(shelf.take(GPU, Duration::ZERO).is_none(), "taken once");
    }

    #[test]
    fn a_capture_can_take_the_devices_during_shader_preparation() {
        let shelf = Shelf::new();
        let token = shelf.ticket();
        assert!(shelf.begin(GPU, token));
        shelf.offer(token, Some(7), STUCK, || {
            assert_eq!(shelf.take(GPU, Duration::ZERO), Some(7));
            assert!(shelf.current(token));
        });
        let newer = shelf.ticket();
        assert!(!shelf.current(token));
        shelf.clear();
        assert!(!shelf.current(newer));
        let stale = shelf.ticket();
        assert!(shelf.begin(GPU, stale));
        shelf.clear();
        shelf.offer(stale, Some(8), STUCK, || panic!("cancelled shader work"));
    }

    #[test]
    fn another_gpu_waits_for_nothing() {
        let shelf = Shelf::<()>::new();
        assert!(shelf.begin(GPU, shelf.ticket()));
        assert!(shelf.take((8, 0), STUCK).is_none());
    }

    #[test]
    fn devices_that_could_not_be_made_hold_up_no_capture() {
        let shelf = Shelf::<()>::new();
        assert!(shelf.begin(GPU, shelf.ticket()));
        std::thread::scope(|scope| {
            let capture = scope.spawn(|| shelf.take(GPU, STUCK));
            shelf.offer(1, None, STUCK, || {});
            assert!(capture.join().unwrap().is_none());
        });
    }

    #[test]
    fn devices_nobody_takes_are_let_go() {
        let dropped = AtomicU32::new(0);
        let shelf = Shelf::new();
        // The client never connected.
        let token = shelf.ticket();
        assert!(shelf.begin(GPU, token));
        shelf.offer(token, Some(Pair(&dropped)), Duration::ZERO, || {});
        assert_eq!(dropped.load(Ordering::Acquire), 1);
        // The stream ended, or has its encoder, while they were still being made.
        let token = shelf.ticket();
        assert!(shelf.begin(GPU, token));
        shelf.clear();
        shelf.offer(token, Some(Pair(&dropped)), STUCK, || {});
        assert_eq!(dropped.load(Ordering::Acquire), 2);
        // The next launch began before the last one's were done.
        let (earlier, later) = (shelf.ticket(), shelf.ticket());
        assert!(shelf.begin(GPU, earlier));
        assert!(shelf.begin(GPU, later));
        shelf.offer(earlier, Some(Pair(&dropped)), STUCK, || {});
        assert_eq!(dropped.load(Ordering::Acquire), 3);
        assert!(
            shelf
                .lock()
                .entry
                .as_ref()
                .is_some_and(|e| e.token == later)
        );
    }

    #[test]
    fn a_launch_waits_only_while_devices_are_being_made() {
        let (making, ready) = std::sync::mpsc::channel::<()>();
        let preparing = Preparing(ready);
        // Stopped by the client: no need to wait for a driver.
        let began = Instant::now();
        assert!(preparing.wait(STUCK, &|| true));
        // Too slow: the launch answers all the same.
        assert!(!preparing.wait(Duration::from_millis(60), &|| false));
        assert!(began.elapsed() >= Duration::from_millis(60));
        let (waiting, waits) = std::sync::mpsc::channel();
        let launch = std::thread::spawn(move || {
            // Asked once at the start, so the wait has begun.
            assert!(preparing.wait(STUCK, &|| waiting.send(()).is_err()));
            preparing
        });
        waits.recv().expect("the launch waits");
        assert!(!launch.is_finished());
        drop(making);
        let preparing = launch.join().expect("the launch went on");
        // Ready, or never made: at once from then on.
        assert!(preparing.wait(STUCK, &|| false));
        assert!(began.elapsed() < STUCK);
    }

    #[test]
    fn devices_made_ahead_raise_the_class_first_and_count_as_older_until_gone() -> Result<()> {
        let _alone = crate::gpu_priority::CLASS_TESTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // SAFETY: the factory is a live COM object; WARP's adapter and its description are owned.
        let luid = unsafe {
            CreateDXGIFactory1::<IDXGIFactory4>()?
                .EnumWarpAdapter::<IDXGIAdapter1>()?
                .GetDesc1()?
                .AdapterLuid
        };
        let gone = || super::super::ahead::wait_gone(Duration::ZERO, &|| false);
        let made = make(
            (luid.LowPart, luid.HighPart),
            &butterpollo_config::config::Config::default(),
            false,
        )?;
        assert!(gone().gave_up, "a new display waits for them");
        let queue = made.queue.as_ref().context("no compute queue on WARP")?;
        assert!(queue.raised, "the class comes before the queue");
        assert!(crate::gpu_priority::raised());
        drop(made);
        assert!(!crate::gpu_priority::raised(), "nobody streams");
        assert_eq!(gone().took, Duration::ZERO);
        assert!(!gone().gave_up);
        Ok(())
    }

    #[test]
    fn a_launch_let_go_before_its_thread_began_makes_nothing() {
        let shelf = Shelf::<()>::new();
        let (first, second) = (shelf.ticket(), shelf.ticket());
        // The display is made again while the launch's thread still looks for the GPU.
        shelf.clear();
        assert!(!shelf.begin(GPU, first));
        assert!(!shelf.begin(GPU, second));
        assert!(shelf.take(GPU, STUCK).is_none(), "and holds up no capture");
        // The next launch is not affected, and an older thread does not push it out.
        let (older, newer) = (shelf.ticket(), shelf.ticket());
        assert!(shelf.begin(GPU, newer));
        assert!(!shelf.begin(GPU, older));
    }

    #[test]
    fn a_capture_waits_for_a_launch_still_resolving_its_gpu_before_begin() {
        let dropped = AtomicU32::new(0);
        let shelf = Shelf::new();
        // Simulates `prepare()` reserving a slot before `"gpu-prepare"` finishes `stream_gpu()`,
        // while a fast stream (Native at +1 ms) already calls `take()`.
        let token = shelf.reserve();
        std::thread::scope(|scope| {
            let capture = scope.spawn(|| shelf.take(GPU, STUCK));
            std::thread::sleep(Duration::from_millis(15));
            assert!(shelf.begin(GPU, token));
            shelf.offer(token, Some(Pair(&dropped)), STUCK, || {});
            let taken = capture.join().unwrap();
            assert!(
                taken.is_some(),
                "capture must wait for gpu-prepare instead of racing to create a second device"
            );
            assert_eq!(dropped.load(Ordering::Acquire), 0);
        });
    }

    #[test]
    fn a_failed_gpu_lookup_or_other_gpu_wakes_capture_immediately() {
        let shelf = Shelf::<u32>::new();
        // Failed stream_gpu() drops its reservation and wakes take() with None.
        let token = shelf.reserve();
        std::thread::scope(|scope| {
            let capture = scope.spawn(|| shelf.take(GPU, STUCK));
            std::thread::sleep(Duration::from_millis(10));
            shelf.cancel_resolving(token);
            assert!(capture.join().unwrap().is_none());
        });
        // Resolving to a different GPU wakes capture immediately with None.
        let token = shelf.reserve();
        std::thread::scope(|scope| {
            let capture = scope.spawn(|| shelf.take(GPU, STUCK));
            std::thread::sleep(Duration::from_millis(10));
            assert!(shelf.begin((99, 0), token));
            assert!(capture.join().unwrap().is_none());
        });
    }
}
