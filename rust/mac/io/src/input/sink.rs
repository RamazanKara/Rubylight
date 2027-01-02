//! CoreGraphics event sink trait and live `CGEvent` posting implementation.

use anyhow::{Context, Result};
use objc2_core_foundation::{
    CFGetTypeID, CFNumber, CFNumberType, CFPreferencesCopyAppValue, CFRetained, CFString, CGPoint,
    ConcreteType, kCFPreferencesAnyApplication,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFilterMask, CGEventFlags, CGEventSource, CGEventSourceStateID,
    CGEventSuppressionState, CGEventTapLocation, CGEventType, CGMouseButton, CGScrollEventUnit,
};
use std::time::Duration;

/// Which mouse movement event type CoreGraphics expects for the currently held button state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MouseMoveKind {
    Moved,
    LeftDragged,
    RightDragged,
    OtherDragged,
}

impl MouseMoveKind {
    fn cg_type(self) -> CGEventType {
        match self {
            Self::Moved => CGEventType::MouseMoved,
            Self::LeftDragged => CGEventType::LeftMouseDragged,
            Self::RightDragged => CGEventType::RightMouseDragged,
            Self::OtherDragged => CGEventType::OtherMouseDragged,
        }
    }
}

/// One CoreGraphics event ready to be built and posted to `HIDEventTap`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PostedEvent {
    MouseMove {
        kind: MouseMoveKind,
        /// CoreGraphics mouse button index (`0` left, `1` right, `2` middle, `3` back, `4` forward).
        button: u32,
        /// Target pointer position in global CoreGraphics points.
        position: (f64, f64),
        /// Unclamped raw relative movement deltas for games that read delta fields.
        delta: (i32, i32),
        /// Click state matching the active drag press (0 when no button is held).
        click_state: i64,
        flags: u64,
    },
    MouseButton {
        button: u32,
        down: bool,
        position: (f64, f64),
        click_state: i64,
        event_number: i64,
        flags: u64,
    },
    Scroll {
        /// `true` for pixel-based continuous smooth scroll, `false` for discrete lines.
        continuous: bool,
        /// Axis 1 (vertical): positive scrolls up, negative scrolls down.
        vertical: i32,
        /// Axis 2 (horizontal): positive scrolls left, negative scrolls right (macOS convention).
        horizontal: i32,
        flags: u64,
    },
    Media {
        key: u16,
        down: bool,
    },
    Key {
        keycode: u16,
        down: bool,
        autorepeat: bool,
        flags: u64,
    },
    FlagsChanged {
        keycode: u16,
        down: bool,
        flags: u64,
    },
    Unicode {
        units: [u16; 2],
        len: u8,
        down: bool,
    },
}

impl PostedEvent {
    /// Lets go of something, which never acts on what another user has open.
    pub(crate) fn is_release(&self) -> bool {
        match self {
            Self::MouseButton { down, .. }
            | Self::Key { down, .. }
            | Self::Media { down, .. }
            | Self::FlagsChanged { down, .. }
            | Self::Unicode { down, .. } => !down,
            Self::MouseMove { .. } | Self::Scroll { .. } => false,
        }
    }
}

/// Low-level event sink abstracted behind a trait so tests inspect exact events without posting.
pub(crate) trait EventSink: Send {
    fn post(&mut self, event: &PostedEvent) -> Result<()>;
    fn cursor_location(&self) -> Option<(f64, f64)>;
    fn cursor_visible(&self) -> bool;
    fn person_at_the_mac(&self) -> bool;
    fn initial_caps_lock(&self) -> bool;
}

struct EventSource(CFRetained<CGEventSource>);

// SAFETY: `CGEventSource` has no main-thread requirement in CoreGraphics; all reads and writes
// through this wrapper are serialized by `Backend`'s mutex.
unsafe impl Send for EventSource {}

/// Live macOS event sink backed by `CGEventPost(kCGHIDEventTap, ...)`.
pub(crate) struct CgEventSink {
    source: EventSource,
}

impl CgEventSink {
    /// Creates a private `CGEventSource` without posting any event.
    pub(crate) fn open() -> Result<Self> {
        let source = CGEventSource::new(CGEventSourceStateID::Private)
            .context("CoreGraphics could not create a CGEventSource")?;
        // Do not suppress local hardware events after synthetic posts.
        CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
        let permit_all = CGEventFilterMask::PermitLocalMouseEvents
            | CGEventFilterMask::PermitLocalKeyboardEvents
            | CGEventFilterMask::PermitSystemDefinedEvents;
        CGEventSource::set_local_events_filter_during_suppression_state(
            Some(&source),
            permit_all,
            CGEventSuppressionState::EventSuppressionStateSuppressionInterval,
        );
        CGEventSource::set_local_events_filter_during_suppression_state(
            Some(&source),
            permit_all,
            CGEventSuppressionState::EventSuppressionStateRemoteMouseDrag,
        );
        Ok(Self {
            source: EventSource(source),
        })
    }

    /// Builds a `CGEvent` in memory without posting it to the system.
    pub(crate) fn build_cg_event(&self, event: &PostedEvent) -> Result<CFRetained<CGEvent>> {
        let source = Some(&*self.source.0);
        match *event {
            PostedEvent::MouseMove {
                kind,
                button,
                position,
                delta,
                click_state,
                flags,
            } => {
                let point = CGPoint::new(position.0, position.1);
                let cg =
                    CGEvent::new_mouse_event(source, kind.cg_type(), point, CGMouseButton(button))
                        .context("CoreGraphics could not create mouse movement event")?;
                if kind == MouseMoveKind::OtherDragged {
                    CGEvent::set_integer_value_field(
                        Some(&cg),
                        CGEventField::MouseEventButtonNumber,
                        i64::from(button),
                    );
                }
                if click_state > 0 {
                    CGEvent::set_integer_value_field(
                        Some(&cg),
                        CGEventField::MouseEventClickState,
                        click_state,
                    );
                }
                if delta.0 != 0 || delta.1 != 0 {
                    CGEvent::set_integer_value_field(
                        Some(&cg),
                        CGEventField::MouseEventDeltaX,
                        i64::from(delta.0),
                    );
                    CGEvent::set_integer_value_field(
                        Some(&cg),
                        CGEventField::MouseEventDeltaY,
                        i64::from(delta.1),
                    );
                    CGEvent::set_double_value_field(
                        Some(&cg),
                        CGEventField::EventUnacceleratedPointerMovementX,
                        f64::from(delta.0),
                    );
                    CGEvent::set_double_value_field(
                        Some(&cg),
                        CGEventField::EventUnacceleratedPointerMovementY,
                        f64::from(delta.1),
                    );
                }
                CGEvent::set_flags(Some(&cg), CGEventFlags::from_bits_retain(flags));
                Ok(cg)
            }
            PostedEvent::MouseButton {
                button,
                down,
                position,
                click_state,
                event_number,
                flags,
            } => {
                let event_type = match (button, down) {
                    (0, true) => CGEventType::LeftMouseDown,
                    (0, false) => CGEventType::LeftMouseUp,
                    (1, true) => CGEventType::RightMouseDown,
                    (1, false) => CGEventType::RightMouseUp,
                    (_, true) => CGEventType::OtherMouseDown,
                    (_, false) => CGEventType::OtherMouseUp,
                };
                let point = CGPoint::new(position.0, position.1);
                let cg = CGEvent::new_mouse_event(source, event_type, point, CGMouseButton(button))
                    .context("CoreGraphics could not create mouse button event")?;
                if button >= 2 {
                    CGEvent::set_integer_value_field(
                        Some(&cg),
                        CGEventField::MouseEventButtonNumber,
                        i64::from(button),
                    );
                }
                CGEvent::set_integer_value_field(
                    Some(&cg),
                    CGEventField::MouseEventClickState,
                    click_state,
                );
                CGEvent::set_integer_value_field(
                    Some(&cg),
                    CGEventField::MouseEventNumber,
                    event_number,
                );
                CGEvent::set_flags(Some(&cg), CGEventFlags::from_bits_retain(flags));
                Ok(cg)
            }
            PostedEvent::Scroll {
                continuous,
                vertical,
                horizontal,
                flags,
            } => {
                let units = if continuous {
                    CGScrollEventUnit::Pixel
                } else {
                    CGScrollEventUnit::Line
                };
                let wheel_count = if horizontal != 0 { 2 } else { 1 };
                let cg = CGEvent::new_scroll_wheel_event2(
                    source,
                    units,
                    wheel_count,
                    vertical,
                    horizontal,
                    0,
                )
                .context("CoreGraphics could not create scroll wheel event")?;
                CGEvent::set_flags(Some(&cg), CGEventFlags::from_bits_retain(flags));
                Ok(cg)
            }
            PostedEvent::Media { key, down } => media_event(key, down),
            PostedEvent::Key {
                keycode,
                down,
                autorepeat,
                flags,
            } => {
                let cg = CGEvent::new_keyboard_event(source, keycode, down)
                    .context("CoreGraphics could not create keyboard event")?;
                if autorepeat {
                    CGEvent::set_integer_value_field(
                        Some(&cg),
                        CGEventField::KeyboardEventAutorepeat,
                        1,
                    );
                }
                CGEvent::set_flags(Some(&cg), CGEventFlags::from_bits_retain(flags));
                Ok(cg)
            }
            PostedEvent::FlagsChanged { keycode, flags, .. } => {
                // `new_keyboard_event` populates `kCGKeyboardEventKeycode`; changing the type
                // to `FlagsChanged` delivers a modifier-only transition with that keycode.
                let cg = CGEvent::new_keyboard_event(source, keycode, true)
                    .context("CoreGraphics could not create modifier flags event")?;
                CGEvent::set_type(Some(&cg), CGEventType::FlagsChanged);
                CGEvent::set_flags(Some(&cg), CGEventFlags::from_bits_retain(flags));
                Ok(cg)
            }
            PostedEvent::Unicode { units, len, down } => {
                let cg = CGEvent::new_keyboard_event(source, 0, down)
                    .context("CoreGraphics could not create unicode keyboard event")?;
                let slice = &units[..usize::from(len)];
                // SAFETY: `slice` points to `slice.len()` valid UTF-16 code units for this call.
                unsafe {
                    CGEvent::keyboard_set_unicode_string(
                        Some(&cg),
                        slice.len() as _,
                        slice.as_ptr(),
                    );
                }
                CGEvent::set_flags(Some(&cg), CGEventFlags::empty());
                Ok(cg)
            }
        }
    }
}

impl EventSink for CgEventSink {
    fn post(&mut self, event: &PostedEvent) -> Result<()> {
        if !event.is_release() {
            let moved_on = match event {
                PostedEvent::MouseMove { .. } => crate::process::console_moved_on(),
                _ => crate::process::console_moved_on_fresh(),
            };
            anyhow::ensure!(!moved_on, "another user is using this Mac");
        }
        let cg = self.build_cg_event(event)?;
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&cg));
        butterpollo_input_policy::local_use::sent();
        Ok(())
    }

    fn cursor_location(&self) -> Option<(f64, f64)> {
        let event = CGEvent::new(None)?;
        let point = CGEvent::location(Some(&event));
        (point.x.is_finite() && point.y.is_finite()).then_some((point.x, point.y))
    }

    fn person_at_the_mac(&self) -> bool {
        crate::wake::person_at_the_mac()
    }

    fn cursor_visible(&self) -> bool {
        #[allow(deprecated)]
        objc2_core_graphics::CGCursorIsVisible()
    }

    fn initial_caps_lock(&self) -> bool {
        CGEventSource::flags_state(CGEventSourceStateID::CombinedSessionState)
            .contains(CGEventFlags::MaskAlphaShift)
    }
}

const DEFAULT_DOUBLE_CLICK_INTERVAL: Duration = Duration::from_millis(500);

/// Reads macOS's double-click threshold (`com.apple.mouse.doubleClickThreshold`) from the global
/// preferences domain, falling back to 500 ms when unset or unreadable.
pub(crate) fn system_double_click_interval() -> Duration {
    let key = CFString::from_static_str("com.apple.mouse.doubleClickThreshold");
    // SAFETY: `kCFPreferencesAnyApplication` is a CoreFoundation static CFString constant.
    let domain = unsafe { kCFPreferencesAnyApplication };
    let Some(value) = CFPreferencesCopyAppValue(&key, domain) else {
        return DEFAULT_DOUBLE_CLICK_INTERVAL;
    };
    let mut seconds = 0.0f64;
    if CFGetTypeID(Some(&value)) == CFNumber::type_id() {
        let number: &CFNumber = {
            let ptr: *const _ = &*value;
            // SAFETY: type id check above guarantees `value` is a `CFNumber`.
            unsafe { &*ptr.cast::<CFNumber>() }
        };
        // SAFETY: `seconds` is a live `f64` matching `CFNumberType::Float64Type`.
        let ok = unsafe {
            number.value(
                CFNumberType::Float64Type,
                (&raw mut seconds).cast::<core::ffi::c_void>(),
            )
        };
        if ok && (0.05..=5.0).contains(&seconds) {
            return Duration::from_secs_f64(seconds);
        }
    }
    DEFAULT_DOUBLE_CLICK_INTERVAL
}

/// AppKit encodes transport keys in NX_SYSDEFINED events, subtype NX_SUBTYPE_AUX_CONTROL_BUTTONS.
fn media_event(key: u16, down: bool) -> Result<CFRetained<CGEvent>> {
    use objc2::{class, msg_send, rc::autoreleasepool, runtime::AnyObject};
    let flags: usize = if down { 0xa00 } else { 0xb00 };
    autoreleasepool(|_| {
        // SAFETY: NSEvent's factory accepts NSPoint, NSUInteger flags, NSTimeInterval,
        // NSInteger window number and data, a nullable context and a short subtype.
        // Retain the borrowed CGEvent before the autorelease pool drains.
        unsafe {
            let event: *mut AnyObject = msg_send![class!(NSEvent),
                otherEventWithType:14usize, location:CGPoint::new(0.0,0.0),
                modifierFlags:flags, timestamp:0.0f64, windowNumber:0isize,
                context:std::ptr::null_mut::<AnyObject>(), subtype:8i16,
                data1:(((key as isize)<<16)|flags as isize), data2:-1isize
            ];
            let event = event
                .as_ref()
                .context("AppKit could not create media event")?;
            let cg: *mut CGEvent = msg_send![event, CGEvent];
            Ok(CFRetained::retain(
                std::ptr::NonNull::new(cg).context("missing media CGEvent")?,
            ))
        }
    })
}
