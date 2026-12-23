//! A virtual display stays on a desktop of its own while its HDR changes.
//!
//! To change HDR, Windows applies the layout it saved for the connected displays again. On a
//! laptop its own choice for a new display is to duplicate the panel, and a duplicated display
//! has no HDR: the request never takes effect and cannot be taken back either
//! (ERROR_NOT_SUPPORTED). The layout is saved when the display is moved off the panel
//! ([`Recall::Save`]); this handles the PC on which Windows goes back all the same, and the
//! display that joins another stream's layout, which is not saved.
use super::*;

/// How long Windows has to show the display on its own desktop.
const SEPARATE: Duration = Duration::from_secs(2);

impl VirtualDisplay {
    /// Ask Windows for this display's HDR state. An error leaves the display on its own desktop,
    /// or is about that ([`Self::ensure_own_desktop`]).
    pub(in crate::display) fn set_hdr(&mut self, monitor: &Monitor, enabled: bool) -> Result<()> {
        let mut monitor = monitor.clone();
        let display = std::cell::RefCell::new(self);
        on_own_desktop(
            |wanted: &mut Monitor| {
                set_hdr_while(wanted, enabled, || {
                    !display.borrow().duplicated().unwrap_or(false)
                })
            },
            || display.borrow().duplicated(),
            |wanted: &mut Monitor| {
                let mut display = display.borrow_mut();
                display.ensure_own_desktop()?;
                *wanted = display.current_monitor()?;
                Ok(())
            },
            &mut monitor,
        )
    }
    /// Move the display off a physical display's desktop, if Windows has it duplicated there:
    /// the stream's mode would change the physical display.
    pub(in crate::display) fn ensure_own_desktop(&mut self) -> Result<()> {
        if !self.duplicated()? {
            return Ok(());
        }
        let deadline = Instant::now() + SEPARATE;
        let routes = self.routes()?;
        let mut activation = match activate_target(&routes, Recall::on_arrival()) {
            Ok(Some(_)) => String::from("Windows accepted the layout"),
            Ok(None) => String::from("no route to switch on"),
            Err(error) => format!("{error:#}"),
        };
        while self.duplicated().unwrap_or_else(|error| {
            activation = format!("{error:#}");
            true
        }) {
            anyhow::ensure!(Instant::now() < deadline, still_duplicated(&activation));
            std::thread::sleep(Duration::from_millis(10));
        }
        self.renew()?;
        self.refresh_name()
    }
    fn duplicated(&self) -> Result<bool> {
        let monitors = basic_monitors()?;
        let path = &self.hotplug_monitor()?.monitor_device_path;
        Ok(monitors
            .iter()
            .find(|m| m.monitor_device_path.eq_ignore_ascii_case(path))
            .is_some_and(|m| cloned_with_physical(&monitors, m)))
    }
}

/// Run `change`, and once more if Windows had the display duplicated afterwards. Never reports a
/// change that left the display duplicated as made.
pub(super) fn on_own_desktop<T>(
    mut change: impl FnMut(&mut T) -> Result<()>,
    mut duplicated: impl FnMut() -> Result<bool>,
    mut separate: impl FnMut(&mut T) -> Result<()>,
    display: &mut T,
) -> Result<()> {
    for again in [true, false] {
        let result = change(display);
        // A layout that can't be read right now says nothing about the display.
        if !duplicated().unwrap_or(false) {
            return result;
        }
        tracing::warn!(
            again,
            error = result.err().map(|error| format!("{error:#}")),
            "Windows duplicated a physical display on the virtual display while its HDR changed; giving it its own desktop back"
        );
        separate(display)?;
    }
    bail!("Windows duplicates a physical display on the virtual display whenever its HDR changes")
}
