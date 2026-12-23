//! Tests for an HDR change on a display Windows would rather duplicate.

use super::super::own_desktop::on_own_desktop;
use super::super::*;

/// Windows, as a laptop's behaves: an HDR change applies the saved layout again, and a
/// duplicated display takes no HDR.
#[derive(Default)]
struct Windows {
    saved_duplicated: bool,
    /// It takes the layout, but not as the saved one.
    saves_nothing: bool,
    duplicated: bool,
    hdr: bool,
    asked: u32,
    separated: u32,
}
fn change_hdr(windows: Windows) -> (Result<()>, Windows) {
    let windows = std::cell::RefCell::new(windows);
    let result = on_own_desktop(
        |_: &mut ()| {
            let mut windows = windows.borrow_mut();
            windows.asked += 1;
            windows.duplicated = windows.saved_duplicated;
            windows.hdr = !windows.duplicated;
            anyhow::ensure!(windows.hdr, "os error 50");
            Ok(())
        },
        || Ok(windows.borrow().duplicated),
        |_: &mut ()| {
            let mut windows = windows.borrow_mut();
            windows.separated += 1;
            windows.duplicated = false;
            windows.saved_duplicated &= windows.saves_nothing;
            Ok(())
        },
        &mut (),
    );
    (result, windows.into_inner())
}
#[test]
fn hdr_that_works_at_once_is_asked_for_once_and_moves_nothing() {
    let (result, windows) = change_hdr(Windows::default());
    result.unwrap();
    assert!(windows.hdr);
    assert_eq!((windows.asked, windows.separated), (1, 0));
}
#[test]
fn hdr_is_asked_for_again_once_the_display_has_its_own_desktop_back() {
    let (result, windows) = change_hdr(Windows {
        saved_duplicated: true,
        ..Default::default()
    });
    result.unwrap();
    assert!(windows.hdr && !windows.duplicated);
    assert_eq!((windows.asked, windows.separated), (2, 1));
}
#[test]
fn a_display_windows_keeps_duplicating_gets_its_own_desktop_and_no_hdr() {
    let (result, windows) = change_hdr(Windows {
        saved_duplicated: true,
        saves_nothing: true,
        ..Default::default()
    });
    assert!(result.unwrap_err().to_string().contains("duplicates"));
    assert!(!windows.hdr && !windows.duplicated);
    assert_eq!((windows.asked, windows.separated), (2, 2));
}
/// Switching HDR off "works" on a duplicated display, but the stream's mode would then change
/// the laptop's panel.
#[test]
fn a_change_that_left_the_display_duplicated_is_never_reported_as_made() {
    let duplicated = std::cell::Cell::new(false);
    let mut separated = 0;
    let result = on_own_desktop(
        |_: &mut ()| {
            duplicated.set(true);
            Ok(())
        },
        || Ok(duplicated.get()),
        |_| {
            separated += 1;
            duplicated.set(false);
            Ok(())
        },
        &mut (),
    );
    assert!(result.is_err());
    assert!(!duplicated.get());
    assert_eq!(separated, 2);
}
#[test]
fn a_refusal_on_its_own_desktop_and_an_unreadable_layout_are_passed_on_as_they_are() {
    for duplicated in [Ok(false), Err(())] {
        let result = on_own_desktop(
            |_: &mut ()| anyhow::bail!("the driver refuses HDR"),
            || duplicated.map_err(|()| anyhow::anyhow!("no layout")),
            |_| panic!("nothing to move"),
            &mut (),
        );
        assert_eq!(result.unwrap_err().to_string(), "the driver refuses HDR");
    }
}
#[test]
fn a_display_that_cannot_leave_the_panel_is_an_error() {
    let result = on_own_desktop(
        |_: &mut ()| Ok(()),
        || Ok(true),
        |_| anyhow::bail!(still_duplicated("no route to switch on")),
        &mut (),
    );
    assert!(result.unwrap_err().to_string().contains("stays duplicated"));
}
