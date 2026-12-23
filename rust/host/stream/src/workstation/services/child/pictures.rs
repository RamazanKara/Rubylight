//! Which windows have a picture, and so which dialogs the device got to see.

use super::super::super::CapturePin;
use std::{
    collections::BTreeMap,
    rc::{Rc, Weak},
};

/// How often a dialog without a picture of its own ends that of the window behind it. One that
/// is only just opening is there by then. One that can't be shown must not end it for good: the
/// device waits longer after each try, so three of them kept the program away for seven seconds.
const TRIES: u8 = 2;

#[derive(Default)]
pub(in crate::workstation) struct Pictures {
    windows: BTreeMap<u64, Weak<CapturePin>>,
    asked: Asked,
}

impl Pictures {
    pub fn insert(&mut self, target: &Rc<CapturePin>) {
        self.windows.retain(|_, pin| pin.strong_count() != 0);
        self.windows.insert(target.id(), Rc::downgrade(target));
    }

    pub fn get(&self, id: u64) -> Option<Rc<CapturePin>> {
        self.windows.get(&id).and_then(Weak::upgrade)
    }

    pub fn clear(&mut self) {
        self.windows.clear();
    }

    /// The device has the list with this window. If a dialog that isn't on that list is over
    /// it, the picture ends, so that the device asks again.
    pub fn listed(&mut self, target: &CapturePin) {
        let CapturePin::Window(_, window) = target else {
            return;
        };
        window.follow_dialogs(|open| {
            let shown = self.windows.values().filter_map(Weak::upgrade).any(
                |pin| matches!(&*pin, CapturePin::Window(_, other) if Some(other.handle()) == open),
            );
            self.asked.known(window.handle(), open, shown)
        });
    }
}

/// For each window, the dialog over it that has no picture and how often that ended its own.
#[derive(Default)]
struct Asked(BTreeMap<usize, (usize, u8)>);

impl Asked {
    fn known(&mut self, window: usize, open: Option<usize>, shown: bool) -> Option<usize> {
        let Some(dialog) = open.filter(|_| !shown) else {
            self.0.remove(&window);
            return open;
        };
        let (last, times) = self.0.entry(window).or_default();
        if *last != dialog {
            (*last, *times) = (dialog, 0);
        }
        if *times == TRIES {
            return open;
        }
        *times += 1;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_dialog_with_a_picture_is_known_and_one_without_ends_only_a_few() {
        let (window, dialog, question) = (0x1000, Some(0x1100), Some(0x1200));
        let mut asked = Asked::default();
        assert_eq!(asked.known(window, None, false), None);
        assert_eq!(asked.known(window, dialog, true), dialog);

        // It opened after the list was made: the next list has it.
        assert_eq!(asked.known(window, dialog, false), None);
        assert_eq!(asked.known(window, dialog, true), dialog);

        // It can't be shown. Another window and another dialog count for themselves.
        assert_eq!(asked.known(window, dialog, false), None);
        assert_eq!(asked.known(window, dialog, false), None);
        assert_eq!(asked.known(window, dialog, false), dialog);
        assert_eq!(asked.known(window, dialog, false), dialog);
        assert_eq!(asked.known(0x2000, dialog, false), None);
        assert_eq!(asked.known(window, question, false), None);

        // Without a dialog it starts afresh.
        assert_eq!(asked.known(window, None, false), None);
        assert_eq!(asked.known(window, question, false), None);
    }
}
