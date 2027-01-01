//! macOS places new displays. A stream can temporarily be the main display, or the only one.

mod primary;

use primary::Primary;
pub(crate) use primary::virtual_changed;
pub use primary::{hold_main_display, part_from_display};

use crate::display::{Monitor, Snapshot, Topology};
use anyhow::Result;
use butterpollo_media_policy::{display_policy::Arrangement, topology::Node};
use std::{collections::BTreeSet, path::Path, sync::Mutex};

/// Whether the active displays are the ones `applied` has on, each in its place.
pub fn matches(nodes: &[Node], applied: &[Node]) -> bool {
    let on = |all: &[Node]| -> BTreeSet<_> {
        all.iter()
            .filter(|node| node.active)
            .map(|n| {
                (
                    n.device_id.clone(),
                    n.desired_position.x,
                    n.desired_position.y,
                )
            })
            .collect()
    };
    on(nodes) == on(applied)
}

/// Whether the displays still have the layout a stream applied.
pub fn unchanged(applied: &[Node]) -> Result<bool> {
    let connected = Topology::query_all()?.nodes()?;
    let mut expected = applied.to_vec();
    expected.retain(|node| connected.iter().any(|n| n.device_id == node.device_id));
    Ok(matches(&connected, &expected))
}

pub fn has_active_lease() -> bool {
    primary::held()
}

pub struct Lease {
    asked: Arrangement,
    /// None for a layout that leaves the main display alone, while another stream's display is the
    /// main one, and while the stream is paused.
    primary: Mutex<Option<Primary>>,
}

impl Lease {
    /// Whether the stream asked to be on the only display, which it is not always. How long it may
    /// keep its display goes by this.
    pub fn exclusive(&self) -> bool {
        self.asked == Arrangement::Exclusive
    }

    /// What the stream's display is now: with two displays, the first stream's comes first.
    pub fn arrangement(&self) -> Arrangement {
        match crate::lock(&self.primary).as_ref().map(Primary::only) {
            Some(true) => Arrangement::Exclusive,
            Some(false) => Arrangement::Primary,
            None => Arrangement::Extended,
        }
    }

    /// Read by the display heartbeat without waiting for the layout helper.
    pub fn kept_on(&self) -> bool {
        crate::lock(&self.primary)
            .as_ref()
            .is_some_and(|p| p.kept_on.load(std::sync::atomic::Ordering::Acquire))
    }

    pub fn makes_primary(&self) -> bool {
        self.arrangement().makes_stream_main()
    }

    pub fn repair_failure(&self) -> Option<&str> {
        None
    }

    pub fn acquire(
        output: &str,
        arrangement: Arrangement,
        _retained: &[String],
        _virtual_target: bool,
        original: Option<Snapshot>,
        _device: &str,
    ) -> Result<Self> {
        let main = original
            .and_then(|before| before.nodes.into_iter().find(|node| node.primary))
            .and_then(|node| crate::display::find_monitor(&node.device_id).ok())
            .map_or(0, |monitor| monitor.core_graphics_id());
        // macOS shows the lock screen's password field and new windows only on the main display.
        if arrangement != Arrangement::Exclusive {
            primary::part_from(output, main)?;
        }
        let primary = if arrangement.keeps_primary() {
            None
        } else {
            Primary::acquire(output, arrangement == Arrangement::Exclusive, main)?
        };
        Ok(Self {
            asked: arrangement,
            primary: Mutex::new(primary),
        })
    }

    pub fn end(self, remains: impl Send + 'static) {
        let primary = crate::lock(&self.primary).take();
        if let Some(primary) = primary {
            primary.end(remains);
        }
    }

    /// Gives the other displays back while nobody watches the stream on the only one. Whether they
    /// were away.
    pub fn pause(&self) -> bool {
        let held = crate::lock(&self.primary).take_if(|_| self.exclusive());
        held.is_some()
    }

    /// The stream is back on `output`, and that is the only display again unless another stream's
    /// display is the main one.
    pub fn resume(&self, output: &str) -> Result<()> {
        let mut primary = crate::lock(&self.primary);
        if self.exclusive() && primary.is_none() {
            *primary = Primary::acquire(output, true, 0)?;
        }
        Ok(())
    }

    pub fn follow_wake(&self) -> Result<bool> {
        Ok(false)
    }

    pub fn after_cut_watch(&self) -> bool {
        false
    }

    pub fn switched_back_on(&self) -> Result<(Vec<String>, bool)> {
        Ok((Vec::new(), false))
    }

    pub fn reapply(&self, _output: &str, _retained: &[String]) -> Result<()> {
        if let Some(primary) = crate::lock(&self.primary).as_ref() {
            primary.reapply()?;
        }
        Ok(())
    }

    pub fn matches_current(
        &self,
        _current: &[Node],
        monitors: &[Monitor],
        output: &str,
        _retained: &[String],
    ) -> bool {
        let arrangement = self.arrangement();
        let only = arrangement == Arrangement::Exclusive;
        monitors
            .iter()
            .any(|m| m.matches(output) && (!arrangement.makes_stream_main() || m.primary))
            && (!only
                || monitors
                    .iter()
                    .all(|m| m.is_rubylight() || m.matches(output)))
    }

    pub fn reapply_after_departure(
        &self,
        _output: &str,
        _retained: &[String],
    ) -> Result<Option<String>> {
        Ok(None)
    }
}

pub struct Activation(std::convert::Infallible);

impl Activation {
    pub fn switches_on(_output: &str) -> bool {
        false
    }

    pub fn acquire(_output: &str) -> Result<Option<Self>> {
        Ok(None)
    }
}

pub fn retain(_output: &str, _on: bool) -> Result<()> {
    Ok(())
}

pub fn undo_recall_for_remote_monitor(_before: &Snapshot, _output: &str) -> Result<()> {
    Ok(())
}

pub fn initialize_remembered(_directory: &Path) {}

pub fn departures() -> u64 {
    0
}

pub fn wake_layouts() -> u64 {
    0
}

pub fn minimized_before_departure() -> Option<BTreeSet<isize>> {
    None
}

pub struct WakeWatchOff(());

pub fn hold_off_wake_watch() -> WakeWatchOff {
    WakeWatchOff(())
}

impl Drop for WakeWatchOff {
    fn drop(&mut self) {}
}

pub fn close_wake_watch() {}

pub fn wake_watch_settling() -> bool {
    false
}

pub fn display_resized() -> Result<()> {
    Ok(())
}
