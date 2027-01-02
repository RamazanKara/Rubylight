//! Only cover physical screens outside the stream and outside mirror sets. Screens that an
//! exclusive stream turned black already count as covered.
//! Only a disposable process owns the windows. Its private stdin closes if the host dies.

use crate::{
    display,
    helper::{self, Helper},
};
use anyhow::{Context, Result, ensure};
use butterpollo_config::config::PrivacyCurtainMode;
use butterpollo_session::privacy_curtain::Coverage;

use std::{
    collections::BTreeMap,
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct PosterBitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

pub struct CurtainSpec {
    pub mode: PrivacyCurtainMode,
    pub captured_output: Option<String>,
    pub poster: Option<PosterBitmap>,
}

pub struct CurtainHandle {
    coverage: Coverage,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for CurtainHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Layout {
    total: u32,
    /// Black without a panel.
    dark: u32,
    panels: Vec<u32>,
}
impl Layout {
    fn covered(&self) -> u32 {
        self.dark + self.panels.len() as u32
    }

    /// What the host saw, for the helper to compare.
    fn numbers(&self) -> Vec<u32> {
        [&[self.total, self.dark], &*self.panels].concat()
    }
}

fn targets(captured: &[u32], displays: &[(u32, bool, bool)]) -> Result<Layout> {
    ensure!(
        !captured.is_empty()
            && captured
                .iter()
                .all(|id| displays.iter().any(|(screen, ..)| id == screen)),
        "Stream display disconnected"
    );
    let mut total = 0;
    let mut panels = Vec::new();
    for &(id, virtual_screen, coverable) in displays {
        if !virtual_screen {
            total += 1;
            if coverable && !captured.contains(&id) {
                panels.push(id);
            }
        }
    }
    panels.sort_unstable();
    Ok(Layout {
        total,
        dark: 0,
        panels,
    })
}

// The host owns the virtual displays. Its per-process registry is empty in
// the panel helper, so Topology::query_all would omit the captured display.
fn online_layout(
    captured: &[u32],
    online: impl Iterator<Item = (u32, u32, bool)>,
) -> Result<Layout> {
    let displays = online
        .map(|(id, vendor, coverable)| (id, vendor == display::VIRTUAL_VENDOR, coverable))
        .collect::<Vec<_>>();
    targets(captured, &displays)
}

fn screens(captured: &[u32]) -> Result<Layout> {
    use objc2_core_graphics::{CGDisplayIsInMirrorSet, CGDisplayVendorNumber};
    let online = crate::cg::display_ids(true)?;
    let layout = online_layout(
        captured,
        online.iter().map(|&id| {
            (
                id,
                CGDisplayVendorNumber(id),
                crate::cg::display_active(id) && !CGDisplayIsInMirrorSet(id),
            )
        }),
    )?;
    let dark = |id: &&u32| {
        CGDisplayVendorNumber(**id) != display::VIRTUAL_VENDOR && crate::cg::dark_mirror(**id)
    };
    Ok(Layout {
        dark: online.iter().filter(dark).count() as u32,
        ..layout
    })
}

impl CurtainHandle {
    pub fn coverage(&self) -> Coverage {
        let mut sample = self.coverage;
        if self.needs_retry() {
            sample.covered = 0;
        }
        sample
    }
    pub fn needs_retry(&self) -> bool {
        self.worker
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }
    pub fn dismiss_signal(&self) -> Option<impl Fn() + Send + 'static> {
        let stop = self.stop.clone();
        Some(move || stop.store(true, Ordering::Release))
    }
    pub fn show(spec: CurtainSpec, on_emergency: impl Fn() + Send + 'static) -> Result<Self> {
        ensure!(
            spec.mode == PrivacyCurtainMode::Blank,
            "Choose Black screen for the Mac privacy curtain"
        );
        let output = spec.captured_output.context("No stream display")?;
        let monitors = display::monitors()?;
        let mut ids = output
            .lines()
            .map(|name| {
                monitors
                    .iter()
                    .find(|m| m.matches(name.trim()))
                    .map(display::Monitor::core_graphics_id)
                    .context("Stream display disconnected")
            })
            .collect::<Result<Vec<_>>>()?;
        let layout = screens(&ids)?;
        let coverage = Coverage {
            covered: layout.covered(),
            total: layout.total,
        };
        // Check the same panel set in the helper before reporting coverage. Even
        // a host with no targets listens for a new screen until the stream ends.
        ids.push(0);
        ids.extend(layout.numbers());
        let helper = Helper::of_host(
            "--cover-mac-screens",
            &ids,
            Instant::now() + Duration::from_secs(3),
        )?;
        Self::watch(coverage, helper, on_emergency)
    }
    fn watch(
        coverage: Coverage,
        mut helper: Helper,
        on_emergency: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let worker = thread::Builder::new()
            .name("privacy curtain".into())
            .spawn(move || {
                while !done.load(Ordering::Acquire) {
                    if helper.ended() {
                        if helper.exited_with(CLICKED) {
                            on_emergency();
                        }
                        break;
                    }
                    thread::park_timeout(Duration::from_millis(100));
                }
            })?;
        Ok(Self {
            coverage,
            stop,
            worker: Some(worker),
        })
    }
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

const CLICKED: i32 = 42;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    bounds: objc2_foundation::NSRect,
    scale: f64,
}

// AppKit can replace the NSScreen object for the same display ID. Keep only
// value snapshots, in the same point coordinates we use to place the panels.
fn frames(ids: &[u32]) -> Result<BTreeMap<u32, Frame>> {
    use objc2::{
        class, msg_send,
        rc::{Retained, autoreleasepool},
        runtime::AnyObject,
    };
    use objc2_foundation::{NSArray, ns_string};
    autoreleasepool(|_| {
        let mut current = BTreeMap::new();
        // SAFETY: Called on the helper's main thread. The array owns the screens
        // until their display IDs, frames and backing scales have been copied.
        unsafe {
            let available: Retained<NSArray<AnyObject>> = msg_send![class!(NSScreen), screens];
            for screen in available.iter() {
                let desc: Retained<AnyObject> = msg_send![&*screen, deviceDescription];
                let number: Retained<AnyObject> =
                    msg_send![&*desc,objectForKey:ns_string!("NSScreenNumber")];
                let id: u32 = msg_send![&*number, unsignedIntValue];
                if ids.contains(&id) {
                    current.insert(
                        id,
                        Frame {
                            bounds: msg_send![&*screen, frame],
                            scale: msg_send![&*screen, backingScaleFactor],
                        },
                    );
                }
            }
        }
        ensure!(current.len() == ids.len(), "Local display layout changed");
        Ok(current)
    })
}

/// Runs on the main thread of the display helper. A click on a black panel
/// dismisses all of them. Never change display settings or take keyboard focus.
pub fn cover_screens(args: &[u32]) -> Result<()> {
    use objc2::{
        class, msg_send,
        rc::{Retained, autoreleasepool},
        runtime::AnyObject,
    };
    use objc2_foundation::{NSDate, NSRect, ns_string};
    // An independent exit path even when WindowServer stops answering.
    thread::spawn(|| {
        let _ = std::io::stdin().read(&mut [0]);
        std::process::exit(0)
    });
    let split = args
        .iter()
        .position(|id| *id == 0)
        .context("Missing curtain layout")?;
    let captured = &args[..split];
    let local = screens(captured)?;
    ensure!(
        args[split + 1..] == local.numbers(),
        "Local display layout changed"
    );
    // SAFETY: All AppKit messages run on this process's main thread. The panels
    // are retained until the helper exits.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let _: bool = msg_send![&*app,setActivationPolicy:2isize];
        let _: () = msg_send![&*app, finishLaunching];
        let initial = frames(&local.panels)?;
        let mut panels = Vec::new();
        for frame in initial.values() {
            let bounds = frame.bounds;
            let panel: objc2::rc::Allocated<AnyObject> = msg_send![class!(NSPanel), alloc];
            let panel: Retained<AnyObject> = msg_send![panel,initWithContentRect:bounds,styleMask:128usize,backing:2usize,defer:false];
            let black: Retained<AnyObject> = msg_send![class!(NSColor), blackColor];
            let _: () = msg_send![&*panel,setBackgroundColor:&*black];
            let _: () = msg_send![&*panel,setHidesOnDeactivate:false];
            let _: () = msg_send![&*panel,setLevel:1000isize];
            let _: () = msg_send![&*panel,setCollectionBehavior:(1usize|16|64|256)];
            let _: () = msg_send![&*panel, orderFrontRegardless];
            let _: () = msg_send![&*panel, display];
            let visible: bool = msg_send![&*panel, isVisible];
            ensure!(visible, "A local screen could not be covered");
            let actual: NSRect = msg_send![&*panel, frame];
            ensure!(actual == bounds, "A panel did not cover the whole screen");
            panels.push((panel, bounds));
        }
        helper::answer(Ok(()))?;
        let mut next = Instant::now();
        loop {
            let clicked = autoreleasepool(|_| {
                let until = NSDate::dateWithTimeIntervalSinceNow(0.1);
                let event: Option<Retained<AnyObject>> = msg_send![&*app,nextEventMatchingMask:usize::MAX,untilDate:&*until,inMode:ns_string!("kCFRunLoopDefaultMode"),dequeue:true];
                if let Some(event) = event {
                    let kind: usize = msg_send![&*event, type];
                    if matches!(kind, 1 | 3) {
                        return true;
                    }
                    let _: () = msg_send![&*app,sendEvent:&*event];
                }
                false
            });
            if clicked {
                std::process::exit(CLICKED);
            }
            if Instant::now() >= next {
                if screens(captured)? != local || frames(&local.panels)? != initial {
                    return Ok(());
                }
                for (panel, bounds) in &panels {
                    let actual: NSRect = msg_send![&**panel, frame];
                    let visible: bool = msg_send![&**panel, isVisible];
                    if !visible || actual != *bounds {
                        return Ok(());
                    }
                }
                next = Instant::now() + Duration::from_secs(1);
            }
        }
    }
}

#[test]
fn captured_physical_screens_count_but_are_never_covered() {
    let screens = [
        (1, false, true),
        (2, true, true),
        (3, false, true),
        (4, true, true),
    ];
    assert_eq!(
        targets(&[2, 4], &screens).unwrap(),
        Layout {
            total: 2,
            dark: 0,
            panels: vec![1, 3]
        }
    );
    assert_eq!(
        targets(&[1, 2], &screens).unwrap(),
        Layout {
            total: 2,
            dark: 0,
            panels: vec![3]
        }
    );
    assert_eq!(
        targets(&[1, 3], &screens).unwrap(),
        Layout {
            total: 2,
            dark: 0,
            panels: vec![]
        }
    );
    assert_eq!(targets(&[2], &[(2, true, true)]).unwrap().total, 0);
    assert_eq!(
        targets(&[2], &[(2, true, true), (1, false, false)]).unwrap(),
        Layout {
            total: 1,
            dark: 0,
            panels: vec![]
        }
    );
    let exclusive = Layout {
        total: 2,
        dark: 1,
        panels: vec![3],
    };
    assert_eq!(exclusive.covered(), 2);
    // A black display that lights up before the panels are there is not covered.
    let lit = Layout {
        total: 2,
        dark: 0,
        panels: vec![3],
    };
    assert_ne!(exclusive.numbers(), lit.numbers());
    assert!(targets(&[5], &screens).is_err());
    assert!(targets(&[], &screens).is_err());
}

#[test]
fn only_a_deliberate_click_dismisses_the_curtain() {
    for (script, click) in [
        ("echo done; exit 42", true),
        ("echo done; exit 0", false),
        ("echo done; exit 1", false),
        ("echo done; kill -KILL $$", false),
    ] {
        let budget = Duration::from_secs(5);
        let helper = helper::script(script, budget).unwrap();
        let dismissed = Arc::new(AtomicBool::new(false));
        let flag = dismissed.clone();
        let handle = CurtainHandle::watch(
            Coverage {
                covered: 1,
                total: 2,
            },
            helper,
            move || flag.store(true, Ordering::Release),
        )
        .unwrap();
        let deadline = Instant::now() + budget;
        while !handle.needs_retry() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            handle.coverage(),
            Coverage {
                covered: 0,
                total: 2
            }
        );
        assert_eq!(dismissed.load(Ordering::Acquire), click);
    }
}

#[test]
fn same_display_id_still_needs_new_panels_after_move_resize_or_scale_change() {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let snapshot = |x, y, w, h, scale| {
        BTreeMap::from([(
            7u32,
            Frame {
                bounds: NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)),
                scale,
            },
        )])
    };
    let first = snapshot(0., 0., 1440., 900., 2.);
    assert_eq!(first, snapshot(0., 0., 1440., 900., 2.));
    assert_ne!(first, snapshot(-1440., 0., 1440., 900., 2.));
    assert_ne!(first, snapshot(0., 80., 1440., 900., 2.));
    assert_ne!(first, snapshot(0., 0., 1680., 1050., 2.));
    assert_ne!(first, snapshot(0., 0., 1440., 900., 1.));
}

#[test]
fn helper_recognizes_the_hosts_virtual_screen_without_a_local_lease() {
    let online = [
        (12, display::VIRTUAL_VENDOR, true),
        (17, 0x610, true),
        (24, 0x610, false),
    ];
    assert_eq!(
        online_layout(&[12], online.into_iter()).unwrap(),
        Layout {
            total: 2,
            dark: 0,
            panels: vec![17]
        }
    );
    assert!(online_layout(&[12], online.into_iter().skip(1)).is_err());
}

#[test]
fn plugging_in_a_monitor_changes_layout_and_dropping_or_parent_death_ends_helper() {
    // 1. Plugging in a new physical monitor changes the layout numbers the helper polls, so the
    //    helper exits cleanly (status 0) and the host re-raises panels for the new layout.
    let before = online_layout(
        &[12],
        [(12, display::VIRTUAL_VENDOR, true), (17, 0x610, true)].into_iter(),
    )
    .unwrap();
    let after = online_layout(
        &[12],
        [
            (12, display::VIRTUAL_VENDOR, true),
            (17, 0x610, true),
            (29, 0x610, true),
        ]
        .into_iter(),
    )
    .unwrap();
    assert_ne!(before.numbers(), after.numbers());
    assert_eq!(after.panels, vec![17, 29]);

    // 2. Ending the stream drops CurtainHandle, killing and reaping the helper so panels vanish.
    let budget = Duration::from_secs(5);
    let helper = helper::script("echo done; exec cat", budget).unwrap();
    let pid = helper.pid().unwrap();
    let dismissed = Arc::new(AtomicBool::new(false));
    let flag = dismissed.clone();
    let handle = CurtainHandle::watch(
        Coverage {
            covered: 1,
            total: 1,
        },
        helper,
        move || flag.store(true, Ordering::Release),
    )
    .unwrap();
    assert!(!handle.needs_retry());
    drop(handle);
    // SAFETY: signal 0 checks process existence without delivering a signal.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert!(!dismissed.load(Ordering::Acquire));

    // 3. When the host dies (closing stdin as on SIGKILL), the helper's stdin watcher exits 0
    //    so macOS destroys its panels and restores the real picture immediately.
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "echo done; cat >/dev/null; exit 0"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = [0u8; 16];
    let n = child.stdout.take().unwrap().read(&mut out).unwrap();
    assert!(std::str::from_utf8(&out[..n]).unwrap().contains("done"));
    assert!(child.try_wait().unwrap().is_none());
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
}
