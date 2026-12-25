//! The host's virtual sinks on a PipeWire of the test's own: no device, no desktop sound.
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
    let game = |local, channels| {
        Route::gamescope(&config, directory.path(), local, channels, &reservation).unwrap()
    };
    let first = game(Some(false), 2);
    let name = first.capture_sink(&config).unwrap();
    assert_ne!(name, desktop.sink);
    assert!(first.open_capture(2, 48_000, &desktop.sink, false).is_err());
    drop(first);
    let resumed = game(Some(true), 6);
    assert_eq!(game(None, 8).capture_sink(&config).unwrap(), name);
    assert_eq!(resumed.warning(true), None);
    // It keeps the layout of the client that started the game.
    assert_eq!(resumed.set_channels(6).unwrap(), 2);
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
    drop((private, resumed, reservation));

    let file = directory.path().join("game.wav");
    std::fs::write(&file, stereo_game()).unwrap();
    for (starts, layout) in [(2, 2), (6, 6), (8, 8), (12, 8)] {
        let reservation = rubylight_linux_io::process::gamescope::reserve(1).unwrap();
        let game = |local, channels| {
            Route::gamescope(&config, directory.path(), local, channels, &reservation).unwrap()
        };
        let owner = game(Some(true), starts);
        let name = owner.capture_sink(&config).unwrap();
        let Some(_player) = play(directory.path(), &name, &file) else {
            return;
        };
        for client in [2, 6, 8] {
            // A guest or a resume, with the layout of its own.
            let route = game(None, client);
            let mut stream = route.open_capture(client, 48_000, &name, false).unwrap();
            assert_eq!(stream.source().0, layout, "started with {starts}");
            hears_the_game(&mut stream, client, &format!("{starts} to {client}"));
        }
        // The owner also plays the game on the PC, here on the desktop's virtual output.
        assert_eq!(owner.warning(true), None);
        hears_the_game(&mut capture, 2, &format!("{starts} on the PC"));
    }
}

/// The game's level on each side, in dB below full scale.
const PLAYED: [f64; 2] = [6., 12.];

/// Ten seconds of a stereo game as a WAV file: 440 Hz on the left, 550 Hz on the right.
fn stereo_game() -> Vec<u8> {
    let samples = (0..480_000).flat_map(|at| {
        [(440., PLAYED[0]), (550., PLAYED[1])].map(|(hz, below)| {
            let phase = std::f64::consts::TAU * hz * f64::from(at) / 48_000.;
            // The level is an RMS, and a sine's peak is 3 dB above it.
            let peak = 10f64.powf(-below / 20.) * std::f64::consts::SQRT_2;
            (phase.sin() * peak * 32767.) as i16
        })
    });
    let data: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
    let mut file = b"RIFF".to_vec();
    file.extend((36 + data.len() as u32).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    file.extend(48_000u32.to_le_bytes());
    file.extend((48_000u32 * 4).to_le_bytes());
    file.extend(b"\x04\0\x10\0data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    file
}

/// Plays `file` on the test's own PipeWire until the value drops.
fn play(directory: &Path, sink: &str, file: &Path) -> Option<Server> {
    let player = Command::new("pw-cat")
        .args(["--playback", "--target", sink])
        // Only the fronts play, whatever this PipeWire would make of stereo.
        .args(["--properties", "{ channelmix.upmix = false }"])
        .arg(file)
        .env("XDG_RUNTIME_DIR", directory)
        .env("PIPEWIRE_RUNTIME_DIR", directory)
        .env_remove("PIPEWIRE_REMOTE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match player {
        Ok(player) => Some(Server(vec![player])),
        Err(error) => {
            eprintln!("levels not measured: pw-cat: {error}");
            None
        }
    }
}

/// Both sides arrive at the level they are played at, in the client's front channels.
fn hears_the_game(capture: &mut Loopback, channels: usize, name: &str) {
    let mut packet = Vec::new();
    let mut level = [f64::NEG_INFINITY; 2];
    let until = Instant::now() + Duration::from_secs(4);
    while Instant::now() < until {
        // 200 ms at a time: the first ones may hold silence or the player's start.
        let (mut packets, mut power) = (0, [0f64; 2]);
        while packets < 40 && Instant::now() < until {
            capture.wait(Duration::from_millis(50));
            while capture.read_into(240, &mut packet).unwrap() {
                for frame in packet.chunks_exact(channels) {
                    for (power, sample) in power.iter_mut().zip(frame) {
                        *power += f64::from(*sample).powi(2);
                    }
                }
                packets += 1;
            }
        }
        level = power.map(|sum| 10. * (sum / f64::from(packets * 240)).log10());
        if level
            .iter()
            .zip(PLAYED)
            .all(|(got, below)| (got + below).abs() < 0.1)
        {
            println!("{name}: {level:.2?} dB");
            return;
        }
    }
    panic!("{name}: {level:.2?} dB, played at -{PLAYED:?}");
}
