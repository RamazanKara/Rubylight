//! Ignored hardware integration tests for live native virtual display recovery.

use super::super::*;
use crate::display::modes::timing_matches;
#[test]
#[ignore = "creates a virtual display and briefly switches it off"]
fn native_virtual_display_left_off_by_windows_is_switched_on_without_retiming_others() -> Result<()>
{
    let mut display = VirtualDisplay::create(
        &format!("activation-test-{}", std::process::id()),
        1280,
        720,
        60,
    )?;
    let owned = display
        .resolved_target
        .clone()
        .context("virtual display unresolved")?;
    let routes = display.routes()?;
    let ours = |m: &Monitor| routes.contains(&(m.adapter, m.target));
    // Device, width, height, refresh and desktop position.
    type Timing = (String, u32, u32, u32, i32, i32);
    let timings = || -> Result<Vec<Timing>> {
        monitors()?
            .iter()
            .filter(|m| !ours(m))
            .map(|m| {
                let mode = mode(&m.display_name)?;
                // SAFETY: mode() returns a display DEVMODEW with its display position union field initialized.
                let position = unsafe { mode.Anonymous1.Anonymous2.dmPosition };
                Ok((
                    m.device_id.clone(),
                    mode.dmPelsWidth,
                    mode.dmPelsHeight,
                    mode.dmDisplayFrequency,
                    position.x,
                    position.y,
                ))
            })
            .collect()
    };
    let before = timings()?;
    // What Windows does when a saved layout leaves the new display off.
    let active = Topology::query()?;
    let off: Vec<_> = active
        .paths
        .iter()
        .filter(|p| !routes.contains(&(p.targetInfo.adapterId, p.targetInfo.id)))
        .copied()
        .collect();
    // SAFETY: The retained paths and queried modes remain valid for this synchronous display configuration call.
    check(unsafe {
        SetDisplayConfig(
            Some(&off),
            Some(&active.modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG,
        )
    })?;
    anyhow::ensure!(
        !monitors()?.iter().any(ours),
        "virtual display stayed on after switching it off"
    );
    assert_eq!(timings()?, before, "switching it off retimed the others");
    let recovered = display.current_monitor()?;
    assert!(display.owns_monitor(&recovered));
    assert!(display.switched_on);
    assert_eq!(display.generation, 0);
    assert_eq!(timings()?, before);
    // Exercise the established stream's heartbeat separately from startup.
    // SAFETY: The same retained paths and queried modes remain valid here.
    check(unsafe {
        SetDisplayConfig(
            Some(&off),
            Some(&active.modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG,
        )
    })?;
    display.last_feed = Instant::now() - Duration::from_secs(2);
    display.feed()?;
    anyhow::ensure!(monitors()?.iter().any(ours), "virtual display stayed off");
    assert_eq!(display.generation, 1);
    assert!(display.owns_monitor(&owned));
    assert_eq!(timings()?, before);
    println!(
        "switched on {} beside {} displays",
        display.name,
        before.len()
    );
    Ok(())
}
/// A monitor that is off when a stream ends needs nothing of Rubylight's once it is on again:
/// Windows keeps the layout a person last had with it for just these displays, and what a
/// stream lays out while it is off is another entry. A virtual display stands in for it.
#[test]
#[ignore = "switches every monitor off for a moment, with a second virtual display as the main one"]
fn native_windows_gives_a_monitor_that_was_off_at_a_streams_end_its_place_and_mode_back()
-> Result<()> {
    use butterpollo_media_policy::{framegen::Rate, topology::Position};
    let pid = std::process::id();
    let _scales = crate::display_recovery::DpiBaseline::acquire();
    let sizes = [(1280, 720), (1600, 900)];
    let options = || VirtualOptions {
        screens: Some(sizes),
        ..Default::default()
    };
    let shown = || -> Result<Vec<_>> {
        let topology = Topology::query()?;
        let rotations = topology.rotations();
        let mut nodes: Vec<_> = topology
            .nodes()?
            .into_iter()
            .map(|n| {
                let rotation = rotations.get(&n.device_id).copied();
                let mode = (n.mode.width, n.mode.height, n.mode.refresh_hz.round());
                (n.device_id, n.primary, n.desired_position, mode, rotation)
            })
            .collect();
        nodes.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(nodes)
    };
    let (width, height) = sizes[0];
    let mut monitor = VirtualDisplay::create_options(
        &format!("monitor-test-{pid}"),
        width,
        height,
        60_000,
        options(),
    )?;
    // Not as Windows would lay it out itself: the main display, turned, in its other size.
    let own = monitor.current_monitor()?;
    Topology::set_mode_rate_exact(&own.display_name, sizes[1].0, sizes[1].1, Rate(60_000))?;
    crate::display::set_rotation(&own.device_id, 2)?;
    let mut topology = Topology::query()?;
    let places = topology
        .nodes()?
        .into_iter()
        .map(|n| {
            let Position { x, y } = n.desired_position;
            let x = x + i32::try_from(sizes[1].1).unwrap();
            let beside = if n.device_id == own.device_id {
                Position { x: 0, y: 0 }
            } else {
                Position { x, y }
            };
            (n.device_id, beside)
        })
        .collect();
    topology.set_positions(&places)?;
    Topology::save_current()?;
    let theirs = shown()?;
    println!("as the person has it: {theirs:?}");
    let before = Snapshot::capture()?;

    let mut stream = VirtualDisplay::create(&format!("stream-test-{pid}"), 1280, 800, 60)?;
    Topology::set_active(&[stream.current_monitor()?.device_id])?;
    Topology::save_current()?;
    let (driver, id, asks) = (
        monitor.driver.clone(),
        monitor.id,
        monitor.swap_chain.asks(),
    );
    let listed = monitor.created;
    drop(monitor);
    before.restore()?;
    drop(stream);
    std::thread::sleep(Duration::from_millis(1500));
    println!("without it: {:?}", shown()?);

    // On again: from here on only Windows lays anything out.
    let again = rubylight_vdd::add_request_with_options(id, listed, 1000, None, asks);
    driver.add_bytes(&again, options().other_screen(sizes[0]), &[])?;
    let on = Instant::now();
    let mut now = shown();
    while on.elapsed() < Duration::from_secs(6) && now.as_ref().ok() != Some(&theirs) {
        std::thread::sleep(Duration::from_millis(50));
        now = shown();
    }
    println!("on again after {:?}: {now:?}", on.elapsed());
    std::thread::sleep(Duration::from_secs(1));
    let settled = shown();
    // Windows remembers the turn for this display, and a stream would get it back turned.
    let upright = crate::display::set_rotation(&own.device_id, 1);
    let saved = Topology::save_current();
    DisplayProvider::remove(&*driver, id);
    assert_eq!(settled?, theirs);
    upright.and(saved)?;
    Ok(())
}
#[test]
#[ignore = "creates a virtual display on D3D12 and creates it again on D3D11"]
fn native_virtual_display_that_fails_on_d3d12_comes_back_on_d3d11() -> Result<()> {
    use butterpollo_media_policy::display_swap_chain::{Choice, Event, Trouble, Why};
    let id = format!("swap-chain-test-{}", std::process::id());
    let create = || {
        let mut options = VirtualOptions::default();
        options.swap_chain.choice = Choice::On;
        VirtualDisplay::create_options(&id, 1280, 720, 60_000, options)
    };
    let beat = |display: &mut VirtualDisplay| {
        display.last_feed = Instant::now() - Duration::from_secs(2);
        display.feed()
    };
    let mut display = create()?;
    anyhow::ensure!(
        display.driver.supports_d3d12_swap_chain(),
        "this PC has no D3D12 swap chain to test"
    );
    assert_eq!(display.swap_chain().why, Why::SetOn);
    // Its first picture comes, and the watch ends without a word.
    let deadline = Instant::now() + Duration::from_secs(8);
    while display.status()?.frames_acquired == 0 {
        anyhow::ensure!(Instant::now() < deadline, "no picture on D3D12");
        beat(&mut display)?;
        std::thread::sleep(Duration::from_millis(100));
    }
    beat(&mut display)?;
    assert_eq!((display.generation, display.swap_chain().d3d12), (0, true));

    report_swap_chain(display.registration, Event::CopyTimeout);
    let started = Instant::now();
    beat(&mut display)?;
    println!("created again after {:?}", started.elapsed());
    assert_eq!(display.generation, 1);
    assert_eq!(display.swap_chain().trouble(), Some(Trouble::CopyTimeout));
    assert!(display.active()?);
    let deadline = Instant::now() + Duration::from_secs(8);
    while display.status()?.frames_acquired == 0 {
        anyhow::ensure!(Instant::now() < deadline, "no picture on D3D11");
        std::thread::sleep(Duration::from_millis(100));
    }
    // It stays there: the next heartbeat leaves it alone, and so does the next stream.
    beat(&mut display)?;
    assert_eq!(display.generation, 1);
    drop(display);
    assert_eq!(create()?.swap_chain().trouble(), Some(Trouble::CopyTimeout));
    Ok(())
}
#[test]
#[ignore = "creates and expires owned 4K virtual displays and changes their mode and HDR"]
fn native_virtual_display_recovery_restores_the_requested_mode_and_mode_list() -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_ansi(false)
        .try_init();
    let before = Snapshot::capture()?;
    let result = (|| -> Result<()> {
        for rate in [116_000, 1_000_000] {
            let mut display = VirtualDisplay::create_rate(
                &format!("mode-recovery-test-{}-{rate}", std::process::id()),
                3840,
                2160,
                rate,
            )
            .with_context(|| format!("create 4K{}", rate / 1000))?;
            display
                .finish_hotplug("test startup")
                .with_context(|| format!("settle 4K{}", rate / 1000))?;
            let supported = supported_modes(&display.name);
            anyhow::ensure!(supported.contains(&(3840, 2160, rate / 1000)));
            anyhow::ensure!(supported.contains(&(1920, 1080, rate / 1000)));
            // The driver's EDID prefers 4K60; creation must set the
            // stream's rate rather than leave Windows' choice.
            let created = current_timing(&display.name)?;
            anyhow::ensure!(
                timing_matches((3840, 2160, rate), created),
                "created at {}",
                format_timing(created)
            );
            Topology::set_mode_rate(
                &display.name,
                2560,
                1440,
                butterpollo_media_policy::framegen::Rate(rate),
            )?;
            // A healthy heartbeat must allow a game's own mode change.
            display.last_feed = Instant::now() - Duration::from_secs(2);
            display.feed()?;
            anyhow::ensure!(mode(&display.name)?.dmPelsWidth == 2560);
            anyhow::ensure!(display.generation == 0);

            // What a driver restart does: the monitor departs under a live stream.
            display.driver.remove(display.id)?;
            let deadline = Instant::now() + Duration::from_secs(20);
            while display.generation == 0 {
                let recovered = display.feed();
                if Instant::now() >= deadline {
                    recovered?;
                    bail!("owned virtual display did not recover");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let owned = display.hotplug_monitor()?.clone();
            let routes = display.routes()?;
            set_hdr(&owned, true)?;
            display
                .finish_hotplug("test recovery after HDR")
                .with_context(|| format!("finish recovered 4K{}", rate / 1000))?;
            let actual = current_timing(&display.name)?;
            anyhow::ensure!(
                timing_matches((3840, 2160, rate), actual),
                "recovered at {}",
                format_timing(actual)
            );
            let recovered = supported_modes(&display.name);
            anyhow::ensure!(
                supported.iter().all(|mode| recovered.contains(mode)),
                "recovery restricted the mode list"
            );
            println!(
                "recovered {} at 3840x2160@{} with {} modes after a 2560x1440 recall",
                display.name,
                rate / 1000,
                recovered.len()
            );
            drop(display);
            let deadline = Instant::now() + Duration::from_secs(10);
            while Topology::query_all()?.paths.iter().any(|path| {
                routes.contains(&(path.targetInfo.adapterId, path.targetInfo.id))
                    && path.targetInfo.targetAvailable.as_bool()
            }) {
                anyhow::ensure!(Instant::now() < deadline, "owned display did not depart");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        Ok(())
    })();
    before.restore()?;
    result?;
    anyhow::ensure!(
        serde_json::to_value(Snapshot::capture()?)? == serde_json::to_value(before)?,
        "the pre-test layout was not restored"
    );
    Ok(())
}
/// One turn of the stream's display must not come back with the next stream, and a turn during a
/// stream stays.
#[test]
#[ignore = "creates a virtual display twice and turns it"]
fn native_virtual_display_that_windows_brings_back_turned_stands_upright() -> Result<()> {
    let id = format!("turned-test-{}", std::process::id());
    let _scales = crate::display_recovery::DpiBaseline::acquire();
    let create = || VirtualDisplay::create(&id, 1280, 720, 60);
    let shown = |display: &VirtualDisplay| -> Result<_> {
        let own = &display.hotplug_monitor()?.device_id;
        let (width, height, _) = current_timing(&display.name)?;
        Ok((crate::display::rotation(own)?, width, height))
    };
    let others = |own: &str| -> Result<Vec<_>> {
        let topology = Topology::query()?;
        let rotations = topology.rotations();
        Ok(topology
            .nodes()?
            .into_iter()
            .filter(|n| n.device_id != own)
            .map(|n| {
                let rotation = rotations.get(&n.device_id).copied();
                let mode = (n.mode.width, n.mode.height, n.mode.refresh_hz);
                (n.device_id, rotation, n.desired_position, mode)
            })
            .collect())
    };
    let mut display = create()?;
    display.finish_hotplug("first stream")?;
    let own = display.current_monitor()?.device_id;
    // By hand, during the stream.
    crate::display::set_rotation(&own, 2)?;
    Topology::save_current()?;
    // Before a heartbeat has seen it.
    display.apply_mode("stream request");
    let fresh = shown(&display);
    display.last_feed = Instant::now() - Duration::from_secs(2);
    display.feed()?;
    display.apply_mode_after_layout("after a layout");
    let by_hand = shown(&display);
    drop(display);
    std::thread::sleep(Duration::from_millis(1500));

    let mut display = create()?;
    let arrived = shown(&display);
    let before = others(&own);
    display.finish_hotplug("next stream")?;
    let next = shown(&display);
    let after = others(&own);
    println!("by hand {by_hand:?}, arrived {arrived:?}, then {next:?}");
    // Whatever came out, Windows is not to keep the turn.
    let upright = crate::display::set_rotation(&own, 1);
    let saved = Topology::save_current();
    drop(display);
    upright.and(saved)?;
    assert_eq!(fresh?.0, 2, "a refresh change undid the player's turn");
    assert_eq!(by_hand?, (2, 720, 1280));
    assert_eq!(arrived?.0, 2, "Windows did not bring the turn back");
    assert_eq!(next?, (1, 1280, 720));
    assert_eq!(after?, before?, "the other displays changed");
    Ok(())
}
