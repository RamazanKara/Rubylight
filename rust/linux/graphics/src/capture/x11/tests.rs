//! One isolated Xvfb round trip. Never point the fixture at a user's display.
use super::*;
use desktop::windows::{x11_focused, x11_window, x11_windows};
use x11rb::{
    protocol::xproto::{AtomEnum, ConfigureWindowAux, CreateWindowAux, InputFocus, WindowClass},
    wrapper::ConnectionExt as _,
};

fn picture(capture: &mut Capture) -> Frame {
    capture
        .next(Some(Instant::now() + Duration::from_secs(2)))
        .unwrap()
        .expect("no X11 picture")
}

/// The fixture's screen, for one test at a time.
fn server() -> Result<std::sync::MutexGuard<'static, ()>> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    assert_eq!(
        std::env::var("DISPLAY")?,
        std::env::var("RUBYLIGHT_TEST_XVFB")?
    );
    Ok(ONE.lock().unwrap_or_else(|failed| failed.into_inner()))
}

#[test]
fn only_what_reaches_the_monitor_changes_its_picture() {
    let at = |x, width| Rectangle {
        x,
        y: 100,
        width,
        height: 200,
    };
    let mut target = Target {
        window: 1,
        drawable: 1,
        fixed_position: None,
        rect: at(1920, 2560),
        part: true,
        fourcc: 0,
    };
    for (changed, seen) in [
        (at(0, 1920), false),
        (at(-5, 1926), true),
        (at(4479, 1), true),
        (at(4480, 1920), false),
        // A box around both neighbours.
        (at(0, 6400), true),
    ] {
        assert_eq!(target.shows(changed), seen, "{changed:?}");
        let above = Rectangle { y: -100, ..changed };
        assert!(!target.shows(above));
    }
    target.part = false;
    assert!(target.shows(at(0, 1)));
}

#[test]
#[ignore = "set RUBYLIGHT_TEST_XVFB to the disposable Xvfb DISPLAY"]
fn another_monitors_changes_cost_no_pictures() -> Result<()> {
    let _server = server()?;
    let (c, root) = root_connection()?;
    let half = c.get_geometry(root)?.reply()?.width / 2;
    let create = |x: u16| -> Result<u32> {
        let w = c.generate_id()?;
        let look = CreateWindowAux::new()
            .background_pixel(0)
            .override_redirect(1);
        let class = WindowClass::INPUT_OUTPUT;
        c.create_window(0, w, root, x as i16, 0, 100, 100, 0, class, 0, &look)?;
        c.map_window(w)?.check()?;
        Ok(w)
    };
    let (seen, other) = (create(0)?, create(half + 20)?);
    let draw = |w, y, color| -> Result<()> {
        let look = ChangeWindowAttributesAux::new().background_pixel(color);
        c.change_window_attributes(w, &look)?;
        Ok(c.clear_area(false, w, 0, y, 100, 10)?.check()?)
    };
    // The screen's left half, as if a second monitor were beside it.
    let mut capture = Capture::open("", None, false, 60000)?;
    capture.connection.damage_destroy(capture.damage)?;
    capture.target.rect.width = half;
    capture.target.part = true;
    capture.damage = capture.target.watch(&capture.connection)?;
    picture(&mut capture);
    let mut next = |wait| {
        let until = Instant::now() + Duration::from_millis(wait);
        capture.next(Some(until)).unwrap()
    };
    while next(100).is_some() {}
    for round in 1..4u8 {
        for y in 0..5 {
            draw(other, y * 10, u32::from(round))?;
            assert!(next(20).is_none(), "round {round}, line {y}");
        }
        draw(seen, 0, u32::from(round))?;
        let shown = next(2000).expect("a change on the monitor itself is missed");
        assert_eq!(shown.width(), u32::from(half));
        assert_eq!(shown.bytes().unwrap()[0], round);
    }
    Ok(())
}

#[test]
#[ignore = "set RUBYLIGHT_TEST_XVFB to the disposable Xvfb DISPLAY"]
fn only_the_verified_window_and_its_cursor() -> Result<()> {
    let _server = server()?;
    let (c, root) = root_connection()?;
    let create = |color| -> Result<u32> {
        let w = c.generate_id()?;
        c.create_window(
            0,
            w,
            root,
            50,
            40,
            120,
            80,
            2,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().background_pixel(color),
        )?;
        c.map_window(w)?.check()?;
        Ok(w)
    };
    let w = create(0x112233)?;
    let id = u64::from(w);
    c.set_input_focus(InputFocus::NONE, w, x11rb::CURRENT_TIME)?
        .check()?;
    assert_eq!(x11_focused(), Some(id));
    let pid = std::process::id();
    let forged = pid + 1;
    let key = c.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
    c.change_property32(
        x11rb::protocol::xproto::PropMode::REPLACE,
        w,
        key,
        AtomEnum::CARDINAL,
        &[forged],
    )?
    .check()?;
    assert_eq!(
        x11_windows().iter().find(|win| win.id == id).unwrap().pid,
        pid
    );
    assert!(x11_window(id, forged).is_none());
    assert_eq!(x11_window(id, pid).unwrap().rect.left, 52);
    assert!(Capture::open("", Some((id, forged)), false, 60000).is_err());
    assert!(Capture::open("missing-output", None, false, 60000).is_err());

    let cover = create(0x223344)?;
    let mut capture = Capture::open("", Some((id, pid)), false, 60000)?;
    let held = picture(&mut capture);
    assert_eq!((held.width(), held.height(), held.stride()), (120, 80, 480));
    assert_eq!(&held.bytes().unwrap()[..3], &[0x33, 0x22, 0x11]);
    c.change_window_attributes(
        w,
        &ChangeWindowAttributesAux::new().background_pixel(0x556677),
    )?;
    c.clear_area(false, w, 0, 0, 0, 0)?.check()?;
    let covered = picture(&mut capture);
    assert_eq!(&covered.bytes().unwrap()[..3], &[0x77, 0x66, 0x55]);
    assert_eq!(&held.bytes().unwrap()[..3], &[0x33, 0x22, 0x11]);
    assert!(
        capture
            .next(Some(Instant::now() + Duration::from_millis(40)))?
            .is_none()
    );

    let mut desktop = Capture::open("", None, false, 60000)?;
    let screen = picture(&mut desktop);
    let g = c.get_geometry(root)?.reply()?;
    assert_eq!(
        (screen.width(), screen.height()),
        (g.width.into(), g.height.into())
    );
    let at = (screen.stride() * 60 + 70 * 4) as usize;
    assert_eq!(&screen.bytes().unwrap()[at..at + 3], &[0x44, 0x33, 0x22]);

    c.warp_pointer(x11rb::NONE, w, 0, 0, 0, 0, 60, 40)?
        .check()?;
    let mut cursor = Capture::open("", Some((id, pid)), true, 60000)?;
    assert!(picture(&mut cursor).bytes() == covered.bytes());
    c.destroy_window(cover)?.check()?;
    let visible = picture(&mut cursor);
    assert!(visible.bytes() != covered.bytes());
    c.warp_pointer(x11rb::NONE, w, 0, 0, 0, 0, 0, 0)?.check()?;
    assert!(picture(&mut cursor).bytes() != visible.bytes());
    c.configure_window(w, &ConfigureWindowAux::new().width(150))?
        .check()?;
    assert!(matches!(cursor.next(None), Err(Error::Changed)));
    let mut resized = Capture::open("", Some((id, pid)), false, 60000)?;
    assert_eq!(picture(&mut resized).width(), 150);
    c.destroy_window(w)?.check()?;
    assert!(matches!(resized.next(None), Err(Error::OutputGone)));
    assert!(x11_window(id, pid).is_none());
    Ok(())
}
