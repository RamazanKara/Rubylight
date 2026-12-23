//! UI Automation event handler and focus/text watcher state machine.
use super::{
    Listening, Place, WAKE_FOCUS, WAKE_TEXT,
    element::{bounding_rect, bounding_rect_now, describe, off_screen, read_text, runtime_id},
    page::Pages,
    post,
};
use anyhow::{Context, Result};
use butterpollo_input_policy::text_input::{self, Field, Focused, Watch};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::RECT,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Accessibility::{
            CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement,
            IUIAutomationEventHandler, IUIAutomationEventHandler_Impl,
            IUIAutomationFocusChangedEventHandler, IUIAutomationFocusChangedEventHandler_Impl,
            TreeScope_Element, UIA_AriaRolePropertyId, UIA_AutomationIdPropertyId,
            UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId,
            UIA_EVENT_ID, UIA_IsEnabledPropertyId, UIA_IsPasswordPropertyId,
            UIA_LocalizedControlTypePropertyId, UIA_NamePropertyId, UIA_ProcessIdPropertyId,
            UIA_RuntimeIdPropertyId, UIA_Text_TextChangedEventId,
            UIA_Text_TextSelectionChangedEventId, UIA_TextPatternId, UIA_ValueIsReadOnlyPropertyId,
            UIA_ValuePatternId,
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, KillTimer, SetTimer},
    },
    core::{HRESULT, Ref, implement},
};

/// Reports the focus and says what is known of the field's place. Without the flag, a field
/// whose place is [`Place::Unknown`] is held back.
pub(super) type Report<'a> = dyn Fn(Option<Focused>, bool) -> Place + 'a;

/// A menu that slides in may give its field the focus before that has a place on the screen. The
/// watcher looks this often where it is, and after [`TRIES`] reports it without a place: some
/// programs never say where theirs is.
const SOON: Duration = Duration::from_millis(50);
pub(super) const TRIES: u8 = 6;
/// How often it looks after that whether the window was dragged: no focus event tells. Only
/// the window: a field that grows or scrolls as it is typed in would make a client lose the
/// line it keeps in view.
const LATER: Duration = Duration::from_millis(250);
/// The field of a dragged window is reported once that has been still this long. Longer than
/// a press may open a client's keyboard (Android: a second), so a drag does not look like a
/// tap on the field.
pub(super) const STILL: Duration = Duration::from_millis(1100);

/// The window in front and where it is (`[l, t, r, b]`), or `None` without one.
pub(super) type Window = Option<(isize, [i32; 4])>;

pub(super) fn window_in_front() -> Window {
    let mut rect = RECT::default();
    // SAFETY: both only read; `rect` is a live local and a window that is gone fails.
    unsafe {
        let window = GetForegroundWindow();
        GetWindowRect(window, &mut rect).ok()?;
        Some((
            window.0 as isize,
            [rect.left, rect.top, rect.right, rect.bottom],
        ))
    }
}

/// The text events followed in a field whose text is read.
const TEXT_EVENTS: [UIA_EVENT_ID; 2] = [
    UIA_Text_TextChangedEventId,
    UIA_Text_TextSelectionChangedEventId,
];

/// Wakes the watcher thread from UI Automation's.
#[implement(IUIAutomationFocusChangedEventHandler, IUIAutomationEventHandler)]
struct Wake(u32);

impl IUIAutomationFocusChangedEventHandler_Impl for Wake_Impl {
    fn HandleFocusChangedEvent(
        &self,
        _sender: Ref<IUIAutomationElement>,
    ) -> windows::core::Result<()> {
        post(self.0, WAKE_FOCUS);
        Ok(())
    }
}

impl IUIAutomationEventHandler_Impl for Wake_Impl {
    fn HandleAutomationEvent(
        &self,
        _sender: Ref<IUIAutomationElement>,
        _event: UIA_EVENT_ID,
    ) -> windows::core::Result<()> {
        post(self.0, WAKE_TEXT);
        Ok(())
    }
}

pub(super) struct Watcher {
    thread: u32,
    /// While the watch is on for a touch device ([`Watcher::for_touch`]).
    listening: Option<Listening>,
    automation: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    focus_handler: IUIAutomationFocusChangedEventHandler,
    text_handler: IUIAutomationEventHandler,
    max_text: usize,
    /// The focused text field and its cached desktop bounding rectangle (`[l, t, r, b]`).
    pub(super) field: Option<(IUIAutomationElement, Field, Option<[i32; 4]>)>,
    /// The focused text field's id ([`Focused::element`]), from its runtime id each time the
    /// focus moves to another one.
    element: u32,
    /// The field whose text events are followed.
    followed: Option<IUIAutomationElement>,
    /// Whether the focus handler is registered: while the watch is on.
    pub(super) registered: bool,
    /// How often a field held back was looked at, `None` once it is reported.
    pub(super) held: Option<u8>,
    /// The focused field is not on the screen, and the client was told that there is none.
    hidden: bool,
    pub(super) off_screen: fn(&IUIAutomationElement) -> bool,
    /// The window in front as the field's place was read.
    window: Window,
    /// Another one, or the same elsewhere, and since when it has been there.
    moved: Option<(Window, Instant)>,
    /// The timer that wakes the watcher to [`Self::look`], and how often.
    timer: Option<(usize, Duration)>,
    pages: Pages,
}

impl Watcher {
    pub(super) unsafe fn new(thread: u32) -> Result<Self> {
        // SAFETY: the caller initialized COM on this thread.
        unsafe {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                    .context("UI Automation is not available")?;
            let cache = automation.CreateCacheRequest()?;
            for property in [
                UIA_ControlTypePropertyId,
                UIA_IsEnabledPropertyId,
                UIA_IsPasswordPropertyId,
                UIA_ValueIsReadOnlyPropertyId,
                UIA_AriaRolePropertyId,
                UIA_NamePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_ClassNamePropertyId,
                UIA_LocalizedControlTypePropertyId,
                UIA_RuntimeIdPropertyId,
                UIA_ProcessIdPropertyId,
                UIA_BoundingRectanglePropertyId,
            ] {
                cache.AddProperty(property)?;
            }
            cache.AddPattern(UIA_ValuePatternId)?;
            cache.AddPattern(UIA_TextPatternId)?;
            let wake = Wake(thread);
            let focus_handler: IUIAutomationFocusChangedEventHandler = wake.into();
            let text_handler: IUIAutomationEventHandler =
                windows::core::Interface::cast(&focus_handler)?;
            Ok(Self {
                thread,
                listening: None,
                automation,
                cache,
                focus_handler,
                text_handler,
                max_text: 0,
                field: None,
                element: 0,
                followed: None,
                registered: false,
                held: None,
                hidden: false,
                off_screen,
                window: None,
                moved: None,
                timer: None,
                pages: Pages::default(),
            })
        }
    }

    /// Pauses for [`Watch::Off`]: no handlers and no field, so the next `On` reads the id of
    /// the field it finds again. `On` follows the focus again and reports it.
    pub(super) unsafe fn apply(&mut self, watch: Watch, report: &Report<'_>) -> Result<()> {
        // SAFETY: on the watcher's thread, with COM initialized.
        unsafe {
            match watch {
                Watch::Off => {
                    self.follow(None);
                    if self.registered {
                        self.registered = false;
                        let _ = self
                            .automation
                            .RemoveFocusChangedEventHandler(&self.focus_handler);
                    }
                    self.field = None;
                    self.hidden = false;
                    self.look_every(None);
                }
                Watch::On { max_text } => {
                    self.max_text = max_text;
                    if !self.registered {
                        self.automation
                            .AddFocusChangedEventHandler(&self.cache, &self.focus_handler)
                            .context("UI Automation does not report focus changes")?;
                        self.registered = true;
                    }
                    self.focus_moved(report);
                }
            }
            Ok(())
        }
    }

    /// Whether `element`, an edit, is the text box of a number box: its parent is a spinner.
    /// A parent that cannot be read counts as none, so the field stays plain text.
    unsafe fn in_spinner(&self, element: &IUIAutomationElement) -> bool {
        // SAFETY: on the watcher's thread, with COM initialized; `element` is from it.
        unsafe {
            match self
                .automation
                .ControlViewWalker()
                .and_then(|walker| walker.GetParentElement(element))
            {
                Ok(parent) => parent
                    .CurrentControlType()
                    .is_ok_and(|kind| kind.0 == text_input::control_type::SPINNER),
                Err(error) => {
                    tracing::debug!(%error, "the parent of the focused edit could not be read");
                    false
                }
            }
        }
    }

    /// Whether the device wants to hear of fields for the finger on them. A desktop's Nightjar
    /// follows the focus too, but must not cost its PC's browsers anything (Rubylight#338).
    pub(super) fn for_touch(&mut self, touch: bool) {
        if !touch || !self.registered {
            self.listening = None;
        } else if self.listening.is_none() {
            self.listening = Some(Listening::new(self.thread));
        }
    }

    /// Has the browser in front tell of the focus in its pages, see [`Pages::ask`].
    pub(super) unsafe fn ask_pages(&mut self, window: Window) {
        if let Some((window, _)) = window.filter(|_| self.listening.is_some()) {
            // SAFETY: on the watcher's thread, with COM initialized.
            unsafe { self.pages.ask(&self.automation, window) };
        }
    }

    /// Reads the newest focus and reports it.
    pub(super) unsafe fn focus_moved(&mut self, report: &Report<'_>) {
        // SAFETY: on the watcher's thread, with COM initialized.
        unsafe {
            let window = window_in_front();
            let focused = match self.automation.GetFocusedElementBuildCache(&self.cache) {
                Ok(element) => {
                    let mut described = describe(&element);
                    if described.control_type == text_input::control_type::EDIT {
                        described.in_spinner = self.in_spinner(&element);
                    }
                    let own = element
                        .CachedProcessId()
                        .is_ok_and(|process| u32::try_from(process) == Ok(std::process::id()));
                    if text_input::passes_over(&described, own) {
                        tracing::debug!(
                            control_type = described.control_type,
                            class = %described.class_name,
                            own,
                            "a focus event that leaves the focus where it was"
                        );
                        return;
                    }
                    Some((element, described))
                }
                // The app is busy or the element went away as it was read: the next focus
                // event says where the focus went, and a lower and raise now would flap.
                Err(error) if passing(error.code()) => {
                    tracing::debug!(%error, "the focus could not be read for now");
                    return;
                }
                // The focus may be nowhere, or in an app that UI Automation cannot reach (a
                // secure desktop, or an elevated app under a host that is not): no text field.
                Err(error) => {
                    if self.field.is_some() {
                        tracing::info!(%error, "the focus left the text field for one UI Automation cannot read");
                    }
                    None
                }
            };
            if self.field.is_some()
                && let Some((element, described)) = &focused
                && text_input::classify(described).is_none()
            {
                // Says what took the focus when the keyboard lowers without the user.
                tracing::info!(
                    control_type = described.control_type,
                    class = %described.class_name,
                    process = element.CachedProcessId().unwrap_or_default(),
                    "the focus left the text field"
                );
            }
            let field = focused.and_then(|(element, described)| {
                let field = text_input::classify(&described)?;
                let bounds = bounding_rect(&element);
                Some((element, field, bounds))
            });
            let read = field
                .as_ref()
                .filter(|(_, field, _)| self.max_text > 0 && !field.sensitive)
                .map(|(element, _, _)| element.clone());
            self.follow(read);
            // Focus events also come for the element that has it; only another one counts.
            let same = match (&self.field, &field) {
                (Some((before, _, _)), Some((element, _, _))) => self
                    .automation
                    .CompareElements(before, element)
                    .is_ok_and(|same| same.as_bool()),
                _ => false,
            };
            if let Some((element, _, _)) = &field
                && !same
            {
                self.element = match runtime_id(element) {
                    Some(runtime_id) => text_input::element_id(&runtime_id),
                    None => {
                        // Still another element: the client hears the move, but cannot tell
                        // this field from one it closed the keyboard on before.
                        tracing::debug!("the focused field has no UI Automation runtime id");
                        self.element.wrapping_add(1).max(1)
                    }
                };
            }
            self.field = field;
            if !same {
                self.held = Some(0);
            }
            self.window = window;
            self.moved = None;
            self.report(report);
        }
    }

    /// Looks where the field is now, for one held back or once its window was dragged.
    pub(super) unsafe fn look(&mut self, window: Window, report: &Report<'_>) {
        // SAFETY: on the watcher's thread, with COM initialized.
        unsafe {
            let Some((element, _, told)) = &mut self.field else {
                self.look_every(None);
                return;
            };
            if let Some(looks) = &mut self.held {
                *looks = looks.saturating_add(1);
                self.window = window;
                let at = bounding_rect_now(element);
                // Still sliding in: where it is now says nothing.
                let still = *told == at;
                *told = at;
                if at.is_some() && std::mem::take(&mut self.hidden) {
                    *looks = 0;
                    self.look_every(Some(SOON));
                    return;
                }
                if still || *looks >= TRIES {
                    self.report(report);
                }
                return;
            }
            if window == self.window {
                self.moved = None;
                return;
            }
            match self.moved {
                Some((place, since)) if place == window => {
                    if since.elapsed() < STILL {
                        return;
                    }
                }
                _ => {
                    self.moved = Some((window, Instant::now()));
                    return;
                }
            }
            let at = bounding_rect_now(element);
            self.moved_to(at, window, report);
        }
    }

    /// A device tapped at `point`. When the focused field is there by now, its new place goes out
    /// at once: the device keeps the tap for half a second, and the place it knows is the one
    /// before the window was dragged or the page scrolled (Rubylight#338). A tap anywhere else
    /// changes nothing, so that a field which only moved never opens a keyboard.
    pub(super) unsafe fn tapped(&mut self, point: [i32; 2], window: Window, report: &Report<'_>) {
        // SAFETY: on the watcher's thread, with COM initialized.
        unsafe {
            let Some((element, _, _)) = self.field.as_ref().filter(|_| self.held.is_none()) else {
                return;
            };
            let at = bounding_rect_now(element);
            if at.is_some_and(|at| text_input::holds(at, point)) {
                self.moved_to(at, window, report);
            }
        }
    }

    /// Reports the field at its new place, with `window` in front.
    unsafe fn moved_to(&mut self, at: Option<[i32; 4]>, window: Window, report: &Report<'_>) {
        self.window = window;
        self.moved = None;
        let Some((_, _, told)) = &mut self.field else {
            return;
        };
        // Off the screen it keeps its last place: without one, any tap seems to be on it.
        if at.is_none() || at == *told {
            return;
        }
        let before = std::mem::replace(told, at);
        // SAFETY: on the watcher's thread, with COM initialized.
        if unsafe { self.tell(report, false) } == Place::Unknown
            && let Some((_, _, told)) = &mut self.field
        {
            *told = before;
        }
    }

    /// Wakes the watcher to [`Self::look`] this often, or no more.
    unsafe fn look_every(&mut self, every: Option<Duration>) {
        // SAFETY: a timer of this thread without a window or a callback; it only posts to the
        // thread's queue, and its id is used until it is killed once.
        unsafe {
            if self.timer.map(|(_, every)| every) == every {
                return;
            }
            if let Some((id, _)) = self.timer.take() {
                let _ = KillTimer(None, id);
            }
            if let Some(every) = every {
                match SetTimer(None, 0, every.as_millis() as u32, None) {
                    0 => tracing::debug!("no timer to follow where the focused field is"),
                    id => self.timer = Some((id, every)),
                }
            }
        }
    }

    /// Reports the followed field again with its new text.
    pub(super) unsafe fn text_changed(&mut self, report: &Report<'_>) {
        // SAFETY: on the watcher's thread, with COM initialized.
        unsafe {
            if self.followed.is_some() {
                self.report(report);
            }
        }
    }

    /// Reports the focus, or holds a new field back while its place may still come.
    unsafe fn report(&mut self, report: &Report<'_>) {
        // SAFETY: on the watcher's thread, with COM initialized.
        unsafe {
            // Start's search box has the focus while only Start shows, so that typing searches
            // (Rubylight#338). Nobody tapped it: without a place, any tap would seem to be on it.
            if let Some((element, _, None)) = &self.field
                && (self.off_screen)(element)
            {
                if !std::mem::replace(&mut self.hidden, true) {
                    report(None, true);
                }
                self.held.get_or_insert(0);
                // Often: the tap that shows it opens the keyboard only for half a second.
                self.look_every(Some(SOON));
                return;
            }
            self.hidden = false;
            let placeless = self.held.is_none_or(|looks| looks >= TRIES);
            let place = self.tell(report, placeless);
            if placeless || place != Place::Unknown {
                self.held = None;
            }
            self.look_every(match (place, self.held) {
                (Place::Unwanted, _) => None,
                (_, Some(_)) => Some(SOON),
                (_, None) => Some(LATER),
            });
            // Without a timer nothing would look again.
            if self.timer.is_none() && self.held.take().is_some() {
                self.tell(report, true);
            }
        }
    }

    unsafe fn tell(&self, report: &Report<'_>, placeless: bool) -> Place {
        // SAFETY: on the watcher's thread, with COM initialized.
        unsafe {
            let focused = self.field.as_ref().map(|(element, field, bounds)| Focused {
                field: *field,
                element: self.element,
                surrounding: (self.max_text > 0 && !field.sensitive)
                    .then(|| read_text(element, self.max_text))
                    .flatten(),
                bounds: *bounds,
                rect: None,
            });
            report(focused, placeless)
        }
    }

    /// Follows the text events of `element` only, or of none.
    unsafe fn follow(&mut self, element: Option<IUIAutomationElement>) {
        // SAFETY: on the watcher's thread, with COM initialized.
        unsafe {
            let same = match (&self.followed, &element) {
                (Some(followed), Some(element)) => self
                    .automation
                    .CompareElements(followed, element)
                    .is_ok_and(|same| same.as_bool()),
                (None, None) => true,
                _ => false,
            };
            if same {
                return;
            }
            if let Some(followed) = self.followed.take() {
                for event in TEXT_EVENTS {
                    let _ = self.automation.RemoveAutomationEventHandler(
                        event,
                        &followed,
                        &self.text_handler,
                    );
                }
            }
            if let Some(element) = element {
                for event in TEXT_EVENTS {
                    if let Err(error) = self.automation.AddAutomationEventHandler(
                        event,
                        &element,
                        TreeScope_Element,
                        None,
                        &self.text_handler,
                    ) {
                        // The field's text still goes out with each focus change.
                        tracing::debug!(%error, "the focused field does not report text changes");
                    }
                }
                self.followed = Some(element);
            }
        }
    }

    pub(super) unsafe fn stop(&mut self) {
        // SAFETY: on the watcher's thread, with COM initialized.
        unsafe {
            self.listening = None;
            self.follow(None);
            self.look_every(None);
            let _ = self
                .automation
                .RemoveFocusChangedEventHandler(&self.focus_handler);
            let _ = self.automation.RemoveAllEventHandlers();
        }
    }
}

/// Whether UI Automation failed to read the focus only for now: the app took too long or
/// refused the call while busy, or the element went away as it was read.
pub(super) fn passing(error: HRESULT) -> bool {
    const UIA_E_ELEMENTNOTAVAILABLE: HRESULT = HRESULT(0x8004_0201_u32 as i32);
    const UIA_E_TIMEOUT: HRESULT = HRESULT(0x8013_1505_u32 as i32);
    const RPC_E_CALL_REJECTED: HRESULT = HRESULT(0x8001_0001_u32 as i32);
    const RPC_E_SERVERCALL_RETRYLATER: HRESULT = HRESULT(0x8001_010A_u32 as i32);
    [
        UIA_E_ELEMENTNOTAVAILABLE,
        UIA_E_TIMEOUT,
        RPC_E_CALL_REJECTED,
        RPC_E_SERVERCALL_RETRYLATER,
    ]
    .contains(&error)
}
