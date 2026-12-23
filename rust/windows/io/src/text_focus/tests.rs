//! Tests for the UI Automation focus watcher lifecycle and element IDs.
use super::{
    element::runtime_id,
    watcher::{STILL, TRIES, Window, passing},
    *,
};
use butterpollo_input_policy::text_input;
use std::sync::Mutex;
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{
            Accessibility::{CUIAutomation, IUIAutomation},
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetWindowRect, MoveWindow, WS_CHILD,
                WS_EX_NOACTIVATE, WS_POPUP, WS_VISIBLE,
            },
        },
    },
    core::{HRESULT, w},
};

type Bounds = Option<[i32; 4]>;
/// What [`watching`] notes when the report says that no text field has the focus.
const NO_FIELD: Bounds = Some([0; 4]);

/// The tests count threads and stuck watchers, which are process-wide.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed(error: anyhow::Error) {
    panic!("UI Automation did not start: {error:#}");
}

fn on(max_text: usize, touch: bool) -> Watch {
    Watch::On { max_text, touch }
}

fn wait_until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(done(), "timed out");
}

#[test]
fn a_quit_behind_a_focus_wake_ends_the_batch() {
    // A private queue needs neither a window nor UI Automation. Read one
    // batch at a time so a lost quit fails here instead of hanging the test.
    std::thread::spawn(|| {
        let control = Control::default();
        // SAFETY: Create this thread's queue and post only plain values to it.
        let enqueue = unsafe {
            let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
            let thread = GetCurrentThreadId();
            move |msg| PostThreadMessageW(thread, msg, WPARAM(0), LPARAM(0)).unwrap()
        };
        enqueue(WAKE_FOCUS);
        enqueue(WAKE_TEXT);
        enqueue(WAKE_SET);
        let wakes = next_wakes(&control).unwrap();
        assert!(wakes.focus && wakes.text && wakes.set);

        enqueue(WAKE_FOCUS);
        // A nested message loop can reissue a quit with PostQuitMessage.
        // This generated quit bypasses PeekMessageW's wake filter.
        // SAFETY: PostQuitMessage applies only to this private thread.
        unsafe { windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0) };
        assert!(next_wakes(&control).is_none());

        // A nested pump already took the quit. Give a broken implementation
        // a wake so this assertion also fails without blocking.
        control.state().stop = true;
        enqueue(WAKE_SET);
        assert!(next_wakes(&control).is_none());
    })
    .join()
    .unwrap();
}

#[test]
fn the_watcher_starts_reports_the_focus_and_stops() {
    let _serial = serial();
    let reports = Arc::new(Mutex::new(0));
    let counted = reports.clone();
    let watch = FocusWatch::start(64, move |_| *counted.lock().unwrap() += 1, failed)
        .expect("the watcher starts");
    // The focus at start is reported right after the thread is up.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while *reports.lock().unwrap() == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(*reports.lock().unwrap() >= 1);
    // A watcher that did not stop would hang the test.
    watch.stop_and_wait();
}

#[test]
fn a_watcher_stopped_right_after_start_ends() {
    let _serial = serial();
    // Stopped before, while and after the thread gets its message queue.
    for _ in 0..20 {
        let watch = FocusWatch::start(0, |_| {}, failed).expect("the watcher starts");
        let started = std::time::Instant::now();
        watch.stop_and_wait();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
    assert_eq!(*LINGERING.lock().unwrap(), 0);
}

/// The client's toggles pause and resume one thread; a paused watcher reports nothing.
#[test]
fn toggling_the_watch_keeps_one_thread() {
    let _serial = serial();
    let reports = Arc::new(Mutex::new(0));
    let counted = reports.clone();
    let spawned = SPAWNED.load(Ordering::SeqCst);
    let watch = FocusWatch::start(0, move |_| *counted.lock().unwrap() += 1, failed)
        .expect("the watcher starts");
    wait_until(|| *reports.lock().unwrap() >= 1);
    let thread = watch.control.state().thread;
    for round in 0..20 {
        watch.set(Watch::Off);
        watch.set(on(round % 2 * 64, false));
    }
    watch.set(Watch::Off);
    let paused = *reports.lock().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        *reports.lock().unwrap(),
        paused,
        "a paused watcher reported"
    );
    watch.set(on(64, false));
    wait_until(|| *reports.lock().unwrap() > paused);
    assert_eq!(watch.control.state().thread, thread);
    assert_eq!(SPAWNED.load(Ordering::SeqCst), spawned + 1);
    watch.stop_and_wait();
}

/// The id the client gets is the same for one element read twice, and another for another.
#[test]
fn element_ids_come_from_the_runtime_id() {
    std::thread::spawn(|| {
        // SAFETY: COM is initialized on this thread and every object is dropped before
        // CoUninitialize.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            {
                let automation: IUIAutomation =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
                let root = automation.GetRootElement().unwrap();
                let again = automation.GetRootElement().unwrap();
                let id = runtime_id(&root).expect("the desktop has a runtime id");
                assert!(!id.is_empty());
                assert_eq!(runtime_id(&again), Some(id.clone()));
                let child = automation
                    .CreateTreeWalker(&automation.CreateTrueCondition().unwrap())
                    .unwrap()
                    .GetFirstChildElement(&root);
                if let Ok(child) = child
                    && let Some(child) = runtime_id(&child)
                {
                    assert_ne!(text_input::element_id(&child), text_input::element_id(&id));
                }
            }
            CoUninitialize();
        }
    })
    .join()
    .unwrap();
}

/// A busy app or an element that went away keeps the last report; access denied and
/// anything else is a focus UI Automation cannot read, no text field.
#[test]
fn only_passing_errors_keep_the_last_report() {
    for code in [0x8004_0201_u32, 0x8013_1505, 0x8001_0001, 0x8001_010A] {
        assert!(passing(HRESULT(code as i32)), "{code:#x}");
    }
    for code in [0x8007_0005_u32, 0x8000_4005, 0x8000_4002] {
        assert!(!passing(HRESULT(code as i32)), "{code:#x}");
    }
}

/// A watcher stuck in UI Automation holds up the next one, which fails instead of
/// adding a thread.
#[test]
fn a_watcher_after_a_stuck_one_fails() {
    let _serial = serial();
    *LINGERING.lock().unwrap() += 1;
    let error = Arc::new(Mutex::new(None));
    let noted = error.clone();
    let watch = FocusWatch::start(
        0,
        |_| panic!("reported behind a stuck watcher"),
        move |error| *noted.lock().unwrap() = Some(format!("{error:#}")),
    )
    .expect("the thread starts");
    wait_until(|| error.lock().unwrap().is_some());
    *LINGERING.lock().unwrap() -= 1;
    assert!(
        error
            .lock()
            .unwrap()
            .as_deref()
            .unwrap()
            .contains("still stuck"),
        "{:?}",
        error.lock().unwrap()
    );
    watch.stop_and_wait();
    assert_eq!(*LINGERING.lock().unwrap(), 0);
}

/// A window with an edit box in it, on its own thread so UI Automation can ask it.
struct EditWindow {
    window: isize,
    edit: isize,
    thread: u32,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl EditWindow {
    fn new(edit_width: i32) -> Self {
        let (send, made) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            // SAFETY: both windows live on this thread, which pumps their messages until the
            // quit and destroys them; the classes are Windows' own.
            unsafe {
                let make = |class, style, parent, [x, y, w, h]: [i32; 4]| {
                    CreateWindowExW(
                        WS_EX_NOACTIVATE,
                        class,
                        w!("Rubylight text focus test"),
                        style,
                        x,
                        y,
                        w,
                        h,
                        parent,
                        None,
                        None,
                        None,
                    )
                    .unwrap()
                };
                let window = make(
                    w!("STATIC"),
                    WS_POPUP | WS_VISIBLE,
                    None,
                    [100, 100, 400, 200],
                );
                let edit = make(
                    w!("EDIT"),
                    WS_CHILD | WS_VISIBLE,
                    Some(window),
                    [10, 20, edit_width, 30],
                );
                send.send((window.0 as isize, edit.0 as isize, GetCurrentThreadId()))
                    .unwrap();
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    DispatchMessageW(&message);
                }
                let _ = DestroyWindow(window);
            }
        });
        let (window, edit, thread) = made.recv().unwrap();
        Self {
            window,
            edit,
            thread,
            worker: Some(worker),
        }
    }

    fn place(window: isize, [x, y, w, h]: [i32; 4]) {
        // SAFETY: a window of this test; the call waits for its thread, which pumps.
        unsafe { MoveWindow(HWND(window as _), x, y, w, h, true).unwrap() };
    }

    fn at(&self) -> Window {
        let mut rect = RECT::default();
        // SAFETY: a window of this test and a live local.
        unsafe { GetWindowRect(HWND(self.window as _), &mut rect).unwrap() };
        Some((self.window, [rect.left, rect.top, rect.right, rect.bottom]))
    }
}

impl Drop for EditWindow {
    fn drop(&mut self) {
        post(self.thread, WM_QUIT);
        let _ = self.worker.take().unwrap().join();
    }
}

/// Runs `check` with a watcher whose focused field is the edit box, and a report that knows a
/// place once the field has bounds, as the host's does.
fn watching(edit: isize, check: impl FnOnce(&mut Watcher, &Report<'_>, &dyn Fn() -> Vec<Bounds>)) {
    // SAFETY: COM is initialized on this thread and every object is dropped before
    // CoUninitialize; `edit` is a window of the test.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
            let element = automation.ElementFromHandle(HWND(edit as _)).unwrap();
            let field = text_input::classify(&text_input::FocusedElement {
                control_type: text_input::control_type::EDIT,
                enabled: true,
                ..Default::default()
            })
            .unwrap();
            let told = std::cell::RefCell::new(Vec::new());
            let report = |focused: Option<Focused>, placeless: bool| {
                let Some(focused) = focused else {
                    told.borrow_mut().push(NO_FIELD);
                    return Place::Unwanted;
                };
                let bounds = focused.bounds;
                if bounds.is_some() || placeless {
                    told.borrow_mut().push(bounds);
                }
                match bounds {
                    Some(_) => Place::Known,
                    None => Place::Unknown,
                }
            };
            let mut watcher = Watcher::new(GetCurrentThreadId()).unwrap();
            watcher.field = Some((element, field, None));
            watcher.held = Some(0);
            watcher.off_screen = |_| false;
            check(&mut watcher, &report, &|| told.take());
            watcher.stop();
        }
        CoUninitialize();
    }
}

/// Start's search box has the focus while only Start shows, and Windows calls it off the screen
/// (Rubylight#338): a tap is on no field until the box shows.
#[test]
fn a_field_off_the_screen_is_none_until_it_shows() {
    let window = EditWindow::new(0);
    watching(window.edit, |watcher, report, told| {
        // SAFETY: on the watcher's own thread, with COM initialized.
        unsafe {
            watcher.off_screen = |_| true;
            for _ in 0..3 * TRIES {
                watcher.look(window.at(), report);
            }
            assert_eq!(told(), [NO_FIELD]);
            watcher.off_screen = |_| false;
            EditWindow::place(window.edit, [10, 90, 200, 30]);
            watcher.look(window.at(), report);
            EditWindow::place(window.edit, [10, 20, 200, 30]);
            watcher.look(window.at(), report);
            assert_eq!(told(), [], "reported while it moved");
            watcher.look(window.at(), report);
            let shown = told();
            assert!(matches!(shown[..], [Some(_)]) && shown != [NO_FIELD]);
        }
    });
}

/// A menu may give its field the focus before that has a place on the screen: the field is
/// reported once it stands still, with its place.
#[test]
fn a_field_that_slides_in_is_reported_with_its_place() {
    let window = EditWindow::new(0);
    watching(window.edit, |watcher, report, told| {
        // SAFETY: on the watcher's own thread, with COM initialized.
        unsafe {
            watcher.look(window.at(), report);
            assert_eq!(told(), [], "reported before it had a place");
            EditWindow::place(window.edit, [10, 90, 200, 30]);
            watcher.look(window.at(), report);
            EditWindow::place(window.edit, [10, 20, 200, 30]);
            watcher.look(window.at(), report);
            assert_eq!(told(), [], "reported while it moved");
            watcher.look(window.at(), report);
            assert!(matches!(told()[..], [Some(_)]));
        }
    });
}

/// Some programs never say where their field is: the keyboard still opens for it.
#[test]
fn a_field_without_a_place_is_reported_after_a_moment() {
    let window = EditWindow::new(0);
    watching(window.edit, |watcher, report, told| {
        // SAFETY: on the watcher's own thread, with COM initialized.
        unsafe {
            for _ in 1..TRIES {
                watcher.look(window.at(), report);
                assert_eq!(told(), []);
            }
            watcher.look(window.at(), report);
            assert_eq!(told(), [None]);
        }
    });
}

/// The Run window dragged off the keyboard (Rubylight#338): its field is reported again once
/// the window stands still, and one that only grows is not.
#[test]
fn a_field_is_reported_again_after_its_window_was_dragged() {
    let window = EditWindow::new(200);
    watching(window.edit, |watcher, report, told| {
        // SAFETY: on the watcher's own thread, with COM initialized.
        unsafe {
            watcher.look(window.at(), report);
            watcher.look(window.at(), report);
            let first = told();
            assert!(matches!(first[..], [Some(_)]));
            EditWindow::place(window.edit, [10, 20, 200, 60]);
            watcher.look(window.at(), report);
            EditWindow::place(window.window, [300, 400, 400, 200]);
            watcher.look(window.at(), report);
            std::thread::sleep(STILL / 2);
            watcher.look(window.at(), report);
            assert_eq!(
                told(),
                [],
                "reported a field that grew, or before the drag ended"
            );
            std::thread::sleep(STILL / 2 + Duration::from_millis(50));
            watcher.look(window.at(), report);
            let dragged = told();
            assert!(matches!(dragged[..], [Some(_)]) && dragged != first);
            watcher.look(window.at(), report);
            assert_eq!(told(), []);
        }
    });
}

/// A tap on the field right after its window was dragged (Rubylight#338): the device forgets the
/// tap after half a second, so the new place can't wait until the window has stood still.
#[test]
fn a_tap_on_a_field_that_moved_tells_its_place_at_once() {
    let window = EditWindow::new(200);
    watching(window.edit, |watcher, report, told| {
        // SAFETY: on the watcher's own thread, with COM initialized.
        unsafe {
            watcher.look(window.at(), report);
            watcher.look(window.at(), report);
            let first = told();
            assert!(matches!(first[..], [Some(_)]));
            let inside = |field: &[Bounds]| {
                let [left, top, right, bottom] = field[0].unwrap();
                [(left + right) / 2, (top + bottom) / 2]
            };
            watcher.tapped(inside(&first), window.at(), report);
            assert_eq!(told(), [], "the device knows this place");
            EditWindow::place(window.window, [300, 400, 400, 200]);
            watcher.look(window.at(), report);
            watcher.tapped(inside(&first), window.at(), report);
            assert_eq!(told(), [], "a tap where the field was, and none on it");
            let [x, y] = inside(&first);
            watcher.tapped([x + 200, y + 300], window.at(), report);
            let dragged = told();
            assert!(matches!(dragged[..], [Some(_)]) && dragged != first);
            // Once: not again when the window has stood still.
            watcher.look(window.at(), report);
            std::thread::sleep(STILL + Duration::from_millis(50));
            watcher.look(window.at(), report);
            assert_eq!(told(), []);
        }
    });
}

/// Taps reach a watcher only while a touch device wants its fields: not one that is off, and not
/// a desktop's, whose request can take the place of a phone's on the same watcher.
#[test]
fn taps_go_to_the_watchers_of_touch_devices() {
    let _serial = serial();
    let start = |touch| {
        FocusWatch::start_with_prepare(0, touch, |_| Place::Unwanted, |_| {}, failed).unwrap()
    };
    let watch = start(true);
    wait_until(|| listening().len() == 1);
    tapped([-5, 7]);
    watch.set(Watch::Off);
    wait_until(|| listening().is_empty());
    watch.set(on(0, true));
    wait_until(|| listening().len() == 1);
    watch.set(on(0, false));
    wait_until(|| listening().is_empty());
    let phone = start(true);
    wait_until(|| listening().len() == 1);
    watch.set(on(0, true));
    wait_until(|| listening().len() == 2);
    phone.stop_and_wait();
    assert_eq!(listening().len(), 1, "the other device's watcher stays");
    watch.stop_and_wait();
    assert!(listening().is_empty());
}

/// Has the watcher do what it was woken for, with `front` in front, until a tap was among it.
fn serve_a_tap(watcher: &mut Watcher, front: Window, control: &Control, report: &Report<'_>) {
    loop {
        let wakes = next_wakes(control).unwrap();
        let tap = wakes.tap.is_some();
        // SAFETY: on the watcher's own thread, with COM initialized.
        unsafe { serve(watcher, wakes, &|| front, control, report, &failed) };
        if tap {
            return;
        }
    }
}

/// From the injector's word of a tap to the device's news, through the watcher's own queue.
#[test]
fn a_tap_wakes_the_watcher_and_tells_the_new_place() {
    let _serial = serial();
    let window = EditWindow::new(200);
    watching(window.edit, |watcher, report, told| {
        // SAFETY: on the watcher's own thread, with COM initialized.
        unsafe {
            watcher.look(window.at(), report);
            watcher.look(window.at(), report);
        }
        let first = told()[0].unwrap();
        EditWindow::place(window.window, [300, 400, 400, 200]);
        watcher.listening = Some(Listening::new(watcher.thread));
        tapped([first[0] + 210, first[1] + 310]);
        serve_a_tap(watcher, window.at(), &Control::default(), report);
        let moved = [
            first[0] + 200,
            first[1] + 300,
            first[2] + 200,
            first[3] + 300,
        ];
        assert_eq!(told(), [Some(moved)]);
    });
}

unsafe extern "system" fn page_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    // SAFETY: passes the message on as it came.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(window, message, wparam, lparam)
    }
}

/// A page of Chromium's kind in `top`, on a thread of its own: [`WM_APP`] gives it a document,
/// the message after that has it hang until `free` ends or is told.
struct TestPage {
    thread: u32,
    window: isize,
    made: std::sync::mpsc::Receiver<(u32, isize)>,
    free: std::sync::mpsc::Sender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl TestPage {
    const DOCUMENT: u32 = WM_APP;
    const HANG: u32 = WM_APP + 1;

    fn new(top: isize) -> Self {
        use windows::Win32::UI::WindowsAndMessaging::{RegisterClassW, WNDCLASSW};
        let (send, made) = std::sync::mpsc::channel();
        let (free, freed) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            // SAFETY: the page lives on this thread, which pumps its messages until the quit and
            // destroys it; its class is these tests' own.
            unsafe {
                let class = w!("Chrome_RenderWidgetHostHWND");
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(page_proc),
                    lpszClassName: class,
                    ..Default::default()
                });
                let make = |class, parent: isize| {
                    CreateWindowExW(
                        WS_EX_NOACTIVATE,
                        class,
                        w!("page"),
                        WS_CHILD | WS_VISIBLE,
                        0,
                        60,
                        200,
                        40,
                        Some(HWND(parent as _)),
                        None,
                        None,
                        None,
                    )
                    .unwrap()
                };
                let page = make(class, top);
                send.send((GetCurrentThreadId(), page.0 as isize)).unwrap();
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    if message.message == Self::DOCUMENT {
                        make(w!("EDIT"), page.0 as isize);
                        send.send((0, 0)).unwrap();
                    } else if message.message == Self::HANG {
                        send.send((0, 0)).unwrap();
                        // Never for good, should the watcher wait without a limit.
                        let _ = freed.recv_timeout(Duration::from_secs(12));
                    }
                    DispatchMessageW(&message);
                }
                let _ = DestroyWindow(page);
            }
        });
        let (thread, window) = made.recv().unwrap();
        Self {
            thread,
            window,
            made,
            free,
            worker: Some(worker),
        }
    }

    fn tell(&self, message: u32) {
        post(self.thread, message);
        self.made.recv().unwrap();
    }
}

impl Drop for TestPage {
    fn drop(&mut self) {
        let _ = self.free.send(());
        post(self.thread, WM_QUIT);
        let _ = self.worker.take().unwrap().join();
    }
}

/// How long the watcher took for what `wakes` says with `front` in front.
fn asking(
    watcher: &mut Watcher,
    wakes: Wakes,
    front: isize,
    control: &Control,
    report: &Report<'_>,
) -> Duration {
    let began = Instant::now();
    let front = Some((front, [0; 4]));
    // SAFETY: on the watcher's own thread, with COM initialized.
    unsafe { serve(watcher, wakes, &|| front, control, report, &failed) };
    began.elapsed()
}

fn a_tap_elsewhere() -> Wakes {
    Wakes {
        tap: Some([-30_000; 2]),
        ..Default::default()
    }
}

/// Chrome tells of the text fields in its pages only once a page was asked (Rubylight#338). Each
/// page is asked once, one that has no document yet again, other windows never, and none while no
/// touch device wants the fields.
#[test]
fn a_browsers_page_is_asked_once_it_has_a_document() {
    let _serial = serial();
    let window = EditWindow::new(200);
    let top = window.window;
    let (page, later) = (TestPage::new(top), TestPage::new(top));
    page.tell(TestPage::DOCUMENT);
    watching(window.edit, |watcher, report, _| {
        let control = Control::default();
        // The pages that answered, by the watcher's own list: what reaches the window can come
        // from any program that follows the focus, another test's watcher among them.
        let mut asked = |watch: Option<Watch>, front| {
            let wakes = match watch {
                Some(watch) => {
                    control.state().watch = watch;
                    Wakes {
                        set: true,
                        ..Default::default()
                    }
                }
                None => a_tap_elsewhere(),
            };
            asking(watcher, wakes, front, &control, report);
            let answered = watcher.pages.asked.iter();
            answered.map(|&(page, _)| page).collect::<Vec<_>>()
        };
        let none: [isize; 0] = [];
        assert_eq!(asked(Some(Watch::Off), top), none, "the watch is off");
        assert_eq!(asked(Some(on(0, false)), top), none, "a desktop's Nightjar");
        assert_eq!(asked(None, top), none, "nor at a tap");
        assert_eq!(asked(Some(on(0, true)), window.edit), none, "no page in it");
        let first = [page.window];
        assert_eq!(asked(Some(on(0, true)), top), first, "it has a document");
        later.tell(TestPage::DOCUMENT);
        let both = [page.window, later.window];
        assert_eq!(asked(None, top), both, "and the other has one now");
        assert_eq!(asked(Some(on(0, true)), top), both, "one asked twice");
    });
}

/// A browser that hangs holds the watcher up once and not for long, and is left alone then: the
/// next focus waits behind the question.
#[test]
fn a_page_that_hangs_is_left_alone() {
    let _serial = serial();
    let window = EditWindow::new(200);
    let page = TestPage::new(window.window);
    page.tell(TestPage::DOCUMENT);
    watching(window.edit, |watcher, report, _| {
        let control = Control::default();
        watcher.listening = Some(Listening::new(watcher.thread));
        page.tell(TestPage::HANG);
        let first = asking(watcher, a_tap_elsewhere(), window.window, &control, report);
        assert!(first > Duration::from_secs(1), "it did not hang: {first:?}");
        assert!(first < Duration::from_secs(5), "no limit: {first:?}");
        let second = asking(watcher, a_tap_elsewhere(), window.window, &control, report);
        assert!(second < Duration::from_millis(500), "again: {second:?}");
    });
}
