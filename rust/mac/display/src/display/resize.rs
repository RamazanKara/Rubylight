//! A foldable may switch the timing of its own, unshared virtual display.

use super::{
    Guard, find_monitor, monitors,
    virtual_display::{Reservation, platform::density},
};
use anyhow::{Result, ensure};
use butterpollo_media_policy::{
    screen_change::{
        Reason, Size,
        desktop::{self, Desktop, Shown},
    },
    topology::Position,
};

#[derive(Clone, Copy, Default, Debug)]
pub struct ScaleRule {
    pub configured: i64,
    pub wanted: Option<u32>,
}

pub struct SizeChange {
    reservation: Reservation,
    device_id: String,
}

impl Guard {
    pub fn lists_both(&self, sizes: [Size; 2]) -> bool {
        !self.attached_existing()
            && self
                .virtual_display
                .as_ref()
                .is_some_and(|display| display.lists(sizes))
    }

    /// The display itself remembers whether it is to have two pixels a point, so the `ScaleRule`
    /// adds nothing here.
    pub fn reserve_size(&self, sizes: [Size; 2], _: ScaleRule) -> Result<SizeChange, Reason> {
        if !self.lists_both(sizes) {
            return Err(Reason::Ineligible);
        }
        let display = self.virtual_display.as_ref().ok_or(Reason::Ineligible)?;
        let reservation = display
            .reserve(sizes)
            .map_err(|_| Reason::Busy)?
            .ok_or(Reason::Busy)?;
        Ok(SizeChange {
            device_id: display.device_id(),
            reservation,
        })
    }
}

impl SizeChange {
    pub fn asked_to_end(&self) -> bool {
        self.reservation
            .view()
            .is_none_or(|view| !view.resizing || view.users != 1)
    }

    pub fn keep(self, _size: Size) {
        // The owner records the timing once applySettings is observed.
    }

    /// Pixels per point the display gets at `size`.
    fn density(&self, (width, height): Size) -> u32 {
        let dense = self.reservation.view().is_some_and(|view| view.look.dense);
        density((width, height, 0), dense)
    }
}

fn placed(monitor: &super::Monitor) -> desktop::Placed {
    let (x, y) = monitor.position();
    desktop::Placed {
        id: monitor.device_id.clone(),
        position: Position { x, y },
        size: monitor.logical_size(),
        refresh: (monitor.refresh_mhz(), 1000),
        primary: monitor.primary,
    }
}

impl Desktop for SizeChange {
    fn look(&mut self) -> Result<Shown> {
        let monitor = find_monitor(&self.device_id)?;
        let mut others: Vec<_> = monitors()?
            .iter()
            .filter(|m| m.device_id != self.device_id)
            .map(placed)
            .collect();
        others.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Ok(Shown {
            // The size is asked for in pixels; the others lie around it in points (`room`).
            display: desktop::Placed {
                size: monitor.pixel_size(),
                ..placed(&monitor)
            },
            active: monitor.pixel_size(),
            hdr: false,
            scale: Some(monitor.scale_percent()),
            others,
        })
    }

    fn lists(&mut self, size: Size, refresh: (u32, u32)) -> Result<bool> {
        Ok(self.reservation.view().is_some_and(|view| {
            view.screens.is_some_and(|screens| screens.contains(&size))
                && desktop::millihertz(refresh) == view.mode.2
        }))
    }

    fn check(&mut self, from: &Shown, size: Size) -> Result<()> {
        ensure!(
            !self.asked_to_end() && self.lists(size, from.display.refresh)?,
            "the virtual display cannot take this size"
        );
        Ok(())
    }

    fn note_intent(&mut self, _: &Shown, _: Size) -> Result<()> {
        // WindowServer discards this owned display when its owner exits and the output is awake.
        Ok(())
    }

    fn note_result(&mut self, _: &Shown, _: Size) -> Result<()> {
        Ok(())
    }

    fn set(&mut self, _from: &Shown, size: Size) -> Result<()> {
        self.reservation.reshape(size)
    }

    fn scale_at(&mut self, size: Size, _before: Option<u32>) -> Option<u32> {
        Some(100 * self.density(size))
    }

    fn set_scale(&mut self, percent: u32) -> Result<()> {
        // `set` changes both at once.
        anyhow::bail!("macOS shows another scale than {percent}%")
    }

    fn room(&mut self, size: Size) -> Size {
        let density = self.density(size);
        (size.0 / density, size.1 / density)
    }
}

/// A foldable opens and closes at two pixels a point, also with a cover too small for that.
#[test]
#[ignore = "requires permission to wake the Mac's output and change its live display topology"]
#[allow(clippy::print_stdout)]
fn live_screen_change_two_pixels_a_point() -> Result<()> {
    use super::{VirtualOptions, find_monitor, monitors, shutdown_virtual_displays};
    use butterpollo_media_policy::framegen::Rate;
    use desktop::{Prepared, apply, prepare, restore};

    let awake = crate::awake::Hold::new()?;
    monitors()?;
    let inner = (2448, 1848);
    let rule = ScaleRule {
        configured: 200,
        wanted: None,
    };
    let checked = [((1972, 1248), 200), ((1120, 704), 100)]
        .into_iter()
        .try_for_each(|(cover, small)| {
            let options = VirtualOptions {
                dense: true,
                screens: Some([cover, inner]),
                ..VirtualOptions::default()
            };
            // Opened first: a display that starts small may land left of another, which keeps its size.
            let (w, h) = inner;
            let rate = Rate(60_000);
            let guard = Guard::new_virtual_options(
                "",
                true,
                &format!("rubylight-live-foldable-{}", cover.0),
                w,
                h,
                rate,
                None,
                None,
                None,
                &options,
            )?;
            let id = guard.virtual_display.as_ref().unwrap().device_id();
            let shows = |size: Size, scale: u32| {
                let monitor = find_monitor(&id)?;
                let got = (monitor.pixel_size(), monitor.scale_percent());
                println!("{got:?} at {:?}", monitor.position());
                ensure!(
                    got == (size, scale),
                    "{got:?} instead of {size:?} at {scale}%"
                );
                Ok(())
            };
            shows(inner, 200)?;
            for (size, scale, back) in [
                (cover, small, false),
                (inner, 200, false),
                (cover, small, true),
            ] {
                let reason = |reason| anyhow::anyhow!("{size:?}: {reason:?}");
                let mut change = guard.reserve_size([cover, inner], rule).map_err(reason)?;
                let Prepared::Ready(step) = prepare(&mut change, size).map_err(reason)? else {
                    anyhow::bail!("{size:?} is there already");
                };
                apply(&mut change, &step).map_err(reason)?;
                shows(size, scale)?;
                if back {
                    restore(&mut change, &step).map_err(reason)?;
                    shows(inner, 200)?;
                }
            }
            Ok(())
        });
    let removed = shutdown_virtual_displays();
    drop(awake);
    checked?;
    ensure!(removed, "the display was not removed");
    Ok(())
}
