//! The host's virtual sink on a PipeWire of the test's own: no device, no desktop sound.
//! Skips, saying so, where PipeWire or WirePlumber is not installed.
#![cfg(target_os = "linux")]
mod pipewire;
use rubylight_linux_io::{audio::Loopback, audio_route::Route};
use std::time::{Duration, Instant};

#[test]
fn the_hosts_sink_delivers_one_packet_per_cycle() {
    let directory = tempfile::tempdir().unwrap();
    // SAFETY: the only test of this process, before it makes a thread that reads them.
    let Some(_server) = (unsafe { pipewire::serve(directory.path()) }) else {
        return;
    };
    let config = butterpollo_config::config::Config::parse("").unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    // The session manager publishes the default devices a moment after it starts.
    let (desktop, mut capture) = loop {
        let opened = Route::acquire(&config, directory.path(), false, 2).and_then(|route| {
            Loopback::new_sink_traced(2, &route.sink, true).map(|capture| (route, capture))
        });
        match opened {
            Ok(opened) => break opened,
            Err(error) if Instant::now() > until => panic!("{error:#}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let mut trace = butterpollo_media_policy::audio_cadence::Trace::new();
    let mut packet = Vec::new();
    let mut packets = 0;
    let until = Instant::now() + Duration::from_secs(10);
    while packets < 100 && Instant::now() < until {
        capture.wait(Duration::from_millis(50));
        while capture.read_into(240, &mut packet).unwrap() {
            packets += 1;
        }
        capture.drain_trace(&mut trace);
    }
    assert!(packets >= 100, "only {packets} packets of silence arrived");
    // The first cycles may still run at the pace the graph had before.
    let late: Vec<_> = trace.captured.iter().skip(10).map(|c| c.frames).collect();
    assert!(late.iter().all(|frames| *frames == 240), "{late:?}");

    // A private game must keep its own monitor across a reconnect. Never open
    // the desktop sink by mistake, even if a stale route asks for it.
    let reservation = rubylight_linux_io::process::gamescope::reserve(1).unwrap();
    let game = |local| Route::gamescope(&config, directory.path(), local, &reservation).unwrap();
    let first = game(Some(false));
    let name = first.capture_sink(&config).unwrap();
    assert_ne!(name, desktop.sink);
    assert!(first.open_capture(2, 48_000, &desktop.sink, false).is_err());
    drop(first);
    let resumed = game(Some(true));
    assert_eq!(game(None).capture_sink(&config).unwrap(), name);
    assert_eq!(resumed.warning(true), None);
    assert_eq!(resumed.set_channels(6).unwrap(), 8);
    assert_eq!(resumed.capture_sink(&config).unwrap(), name);
    let mut private = resumed.open_capture(6, 48_000, &name, false).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while !private.read_into(240, &mut packet).unwrap() {
        assert!(
            Instant::now() < until,
            "the private sink delivered no packets"
        );
        private.wait(Duration::from_millis(50));
    }
    assert_eq!(packet.len(), 240 * 6);
    assert!(
        rubylight_linux_io::audio_route::endpoints()
            .unwrap()
            .iter()
            .any(|e| e.id == desktop.sink && e.default)
    );
}
