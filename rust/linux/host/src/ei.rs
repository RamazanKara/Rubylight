//! Mouse and keyboard for the app's gamescope, through libei.

use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{CString, c_char, c_int, c_void},
    os::{
        fd::{AsRawFd, RawFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
    ptr::{NonNull, null, null_mut},
};

const DISCONNECT: c_int = 2;
const SEAT_ADDED: c_int = 3;
const DEVICE_ADDED: c_int = 5;
const DEVICE_REMOVED: c_int = 6;
const DEVICE_PAUSED: c_int = 7;
const DEVICE_RESUMED: c_int = 8;

/// What a device can do; the values are libei's.
#[derive(Clone, Copy)]
#[repr(i32)]
enum Can {
    Point = 1,
    PointAt = 2,
    Type = 4,
    Scroll = 16,
    Press = 32,
}

// Signatures from libei 1.6.0's `libei.h`.
#[link(name = "ei")]
unsafe extern "C" {
    fn ei_new_sender(user_data: *mut c_void) -> *mut c_void;
    fn ei_configure_name(ei: *mut c_void, name: *const c_char);
    fn ei_setup_backend_socket(ei: *mut c_void, path: *const c_char) -> c_int;
    fn ei_get_fd(ei: *mut c_void) -> c_int;
    fn ei_dispatch(ei: *mut c_void);
    fn ei_now(ei: *mut c_void) -> u64;
    fn ei_disconnect(ei: *mut c_void);
    fn ei_unref(ei: *mut c_void) -> *mut c_void;
    fn ei_get_event(ei: *mut c_void) -> *mut c_void;
    fn ei_event_unref(event: *mut c_void) -> *mut c_void;
    fn ei_event_get_type(event: *mut c_void) -> c_int;
    fn ei_event_get_seat(event: *mut c_void) -> *mut c_void;
    fn ei_event_get_device(event: *mut c_void) -> *mut c_void;
    fn ei_seat_bind_capabilities(seat: *mut c_void, ...);
    fn ei_device_ref(device: *mut c_void) -> *mut c_void;
    fn ei_device_unref(device: *mut c_void) -> *mut c_void;
    fn ei_device_has_capability(device: *mut c_void, capability: c_int) -> bool;
    fn ei_device_start_emulating(device: *mut c_void, sequence: u32);
    fn ei_device_frame(device: *mut c_void, time: u64);
    fn ei_device_pointer_motion(device: *mut c_void, x: f64, y: f64);
    fn ei_device_pointer_motion_absolute(device: *mut c_void, x: f64, y: f64);
    fn ei_device_button_button(device: *mut c_void, button: u32, down: bool);
    fn ei_device_scroll_discrete(device: *mut c_void, x: i32, y: i32);
    fn ei_device_keyboard_key(device: *mut c_void, key: u32, down: bool);
}

struct Device {
    /// Holds a reference of its own.
    device: NonNull<c_void>,
    ready: bool,
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: gives back the reference taken in `update`.
        unsafe { ei_device_unref(self.device.as_ptr()) };
    }
}

/// A connection to gamescope's input socket.
pub(crate) struct Ei {
    // Before `ei`, to be let go first.
    devices: Vec<Device>,
    ei: Connection,
    sequence: u32,
}

struct Connection(NonNull<c_void>);

// SAFETY: libei keeps no state per thread; a context only must not be used by two at once, which
// the exclusive references below rule out.
unsafe impl Send for Ei {}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: the context is valid and not used after this.
        unsafe {
            ei_disconnect(self.0.as_ptr());
            ei_unref(self.0.as_ptr());
        }
    }
}

impl AsRawFd for Ei {
    fn as_raw_fd(&self) -> RawFd {
        // SAFETY: the context is valid.
        unsafe { ei_get_fd(self.ei.0.as_ptr()) }
    }
}

impl Ei {
    pub(crate) fn connect(socket: &Path) -> Result<Self> {
        let path = CString::new(socket.as_os_str().as_bytes())?;
        // SAFETY: no user data; the result is checked.
        let ei = NonNull::new(unsafe { ei_new_sender(null_mut()) }).context("libei")?;
        let ei = Connection(ei);
        // SAFETY: the context is valid and libei copies both strings.
        let result = unsafe {
            ei_configure_name(ei.0.as_ptr(), c"Rubylight".as_ptr());
            ei_setup_backend_socket(ei.0.as_ptr(), path.as_ptr())
        };
        ensure!(
            result == 0,
            "could not reach the app's input at {}: {}",
            socket.display(),
            std::io::Error::from_raw_os_error(-result)
        );
        Ok(Self {
            devices: Vec::new(),
            ei,
            sequence: 0,
        })
    }

    /// Handles what gamescope said. Fails once it is gone.
    pub(crate) fn update(&mut self) -> Result<()> {
        let ei = self.ei.0.as_ptr();
        // SAFETY: the context is valid.
        unsafe { ei_dispatch(ei) };
        // SAFETY: as above; every event is released below.
        while let Some(event) = NonNull::new(unsafe { ei_get_event(ei) }) {
            // SAFETY: the event is valid until it is released.
            let kind = unsafe { ei_event_get_type(event.as_ptr()) };
            let gone = kind == DISCONNECT;
            if !gone {
                // SAFETY: as above.
                unsafe { self.handle(kind, event) };
            }
            // SAFETY: the event is not used after this.
            unsafe { ei_event_unref(event.as_ptr()) };
            if gone {
                bail!("the app has ended");
            }
        }
        Ok(())
    }

    /// # Safety
    /// `event` must be a valid event of this context, of type `kind`.
    unsafe fn handle(&mut self, kind: c_int, event: NonNull<c_void>) {
        if kind == SEAT_ADDED {
            // SAFETY: these events have a seat, and the list ends with a null pointer.
            unsafe {
                ei_seat_bind_capabilities(
                    ei_event_get_seat(event.as_ptr()),
                    Can::Point as c_int,
                    Can::PointAt as c_int,
                    Can::Type as c_int,
                    Can::Scroll as c_int,
                    Can::Press as c_int,
                    null::<c_void>(),
                );
            }
            return;
        }
        // SAFETY: returns null for an event without a device.
        let Some(device) = NonNull::new(unsafe { ei_event_get_device(event.as_ptr()) }) else {
            return;
        };
        match kind {
            DEVICE_ADDED => {
                // SAFETY: the device is valid; the reference is given back by `Device`.
                unsafe { ei_device_ref(device.as_ptr()) };
                self.devices.push(Device {
                    device,
                    ready: false,
                });
            }
            DEVICE_REMOVED => self.devices.retain(|known| known.device != device),
            DEVICE_PAUSED | DEVICE_RESUMED => {
                let ready = kind == DEVICE_RESUMED;
                if ready {
                    self.sequence = self.sequence.wrapping_add(1);
                    // SAFETY: the device is valid and has just been resumed.
                    unsafe { ei_device_start_emulating(device.as_ptr(), self.sequence) };
                }
                for known in &mut self.devices {
                    if known.device == device {
                        known.ready = ready;
                    }
                }
            }
            _ => {}
        }
    }

    /// Does `act` on a device that can; nothing while there is none.
    fn with(&mut self, can: Can, act: impl FnOnce(*mut c_void)) {
        let device = self.devices.iter().find(|known| {
            // SAFETY: the device is valid while it is in the list.
            known.ready && unsafe { ei_device_has_capability(known.device.as_ptr(), can as c_int) }
        });
        if let Some(known) = device {
            act(known.device.as_ptr());
            // SAFETY: as above.
            unsafe { ei_device_frame(known.device.as_ptr(), ei_now(self.ei.0.as_ptr())) };
        }
    }

    pub(crate) fn point(&mut self, x: f64, y: f64) {
        // SAFETY: `with` passes a valid device with this ability. The same holds below.
        self.with(Can::Point, |device| unsafe {
            ei_device_pointer_motion(device, x, y);
        });
    }

    pub(crate) fn point_at(&mut self, x: f64, y: f64) {
        // SAFETY: see `point`.
        self.with(Can::PointAt, |device| unsafe {
            ei_device_pointer_motion_absolute(device, x, y);
        });
    }

    /// `x` goes right and `y` down; 120 is one click of the wheel.
    pub(crate) fn scroll(&mut self, x: i32, y: i32) {
        // SAFETY: see `point`.
        self.with(Can::Scroll, |device| unsafe {
            ei_device_scroll_discrete(device, x, y);
        });
    }

    pub(crate) fn button(&mut self, button: u16, down: bool) {
        // SAFETY: see `point`.
        self.with(Can::Press, |device| unsafe {
            ei_device_button_button(device, button.into(), down);
        });
    }

    pub(crate) fn key(&mut self, key: u16, down: bool) {
        // SAFETY: see `point`.
        self.with(Can::Type, |device| unsafe {
            ei_device_keyboard_key(device, key.into(), down);
        });
    }
}
