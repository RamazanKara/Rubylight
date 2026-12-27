//! The audio devices a user chose, on a PipeWire of the test's own: while they are away, while the
//! desktop plays on another one, and with their channels in an order of their own.
//! Skips, saying so, where PipeWire or WirePlumber is not installed.
#![cfg(target_os = "linux")]
mod pipewire;
use butterpollo_config::config::Config;
use pipewire::{choose, chosen, play, plug_in, unplug, wait_for};
use rubylight_linux_io::{
    audio::Loopback,
    audio_route::{MicrophoneRoute, PendingRestoreWatch, Route, endpoints},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const DESK: &str = "test-desk";
const HEADSET: &str = "test-headset";
const RECEIVER: &str = "test-receiver";

fn config(text: &str) -> Config {
    Config::parse(text).unwrap()
}
fn is_default(name: &str) -> Option<()> {
    let all = endpoints().ok()?;
    all.iter().any(|e| e.default && e.id == name).then_some(())
}
fn present(name: &str) -> bool {
    endpoints().unwrap().iter().any(|e| e.id == name)
}
/// Each channel's level over a tenth of a second, once something is heard.
fn heard(capture: &mut Loopback, channels: usize) -> Vec<f32> {
    let mut packet = Vec::new();
    wait_for("sound", || {
        capture.wait(Duration::from_millis(20));
        while capture.read_into(4_800, &mut packet).unwrap() {
            // A whole packet of it, not the moment it starts.
            if packet[..channels].iter().any(|v| v.abs() > 0.01) {
                return Some(());
            }
        }
        None
    });
    let last = packet.len() - channels;
    packet[last..].to_vec()
}

#[test]
fn a_chosen_device_is_waited_for_and_never_replaced() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    // SAFETY: the only test of this process, before it makes a thread that reads them.
    let Some(mut server) = (unsafe { pipewire::serve(directory) }) else {
        return;
    };
    wait_for("the session manager", || endpoints().ok());
    plug_in(DESK, "FL,FR");
    wait_for("the first default", || is_default(DESK));
    choose(DESK);
    wait_for("the choice", || chosen(DESK).then_some(()));
    let desk = play(directory, DESK, "FL,FR", &[0.5, 0.5]);

    away_at_the_start(directory);
    captured_on_its_own(directory);
    drop(desk);
    the_default_is_followed_only_when_asked(directory);
    other_channel_orders(directory);
    the_choice_survives_the_session_manager(directory, &mut server);
}

fn away_at_the_start(directory: &Path) {
    for (setting, host_audio) in [("audio_sink", true), ("virtual_sink", false)] {
        let config = config(&format!("{setting} = {HEADSET}\n"));
        let acquire = || Route::acquire(&config, directory, host_audio, 2);
        let refused = acquire().err().expect("another device was taken");
        assert!(refused.to_string().contains(HEADSET), "{refused:#}");
        assert!(is_default(DESK).is_some());

        plug_in(HEADSET, "FL,FR");
        wait_for("the headset", || present(HEADSET).then_some(()));
        let route = acquire().unwrap();
        assert_eq!(route.capture_sink(&config).unwrap(), HEADSET);
        // Programs play there for the stream, and where they did before once it ends.
        wait_for("the stream's default", || is_default(HEADSET));
        drop(route);
        wait_for("the user's default", || is_default(DESK));
        unplug(HEADSET);
        wait_for("no headset", || (!present(HEADSET)).then_some(()));
    }
}

fn captured_on_its_own(directory: &Path) {
    let config = config(&format!(
        "audio_sink = {HEADSET}\naudio_sink_capture_only = true\n"
    ));
    for host_audio in [false, true] {
        plug_in(HEADSET, "FL,FR");
        wait_for("the headset", || present(HEADSET).then_some(()));
        let route = Route::acquire(&config, directory, host_audio, 2).unwrap();
        assert!(route.matches_request(&config, host_audio));
        assert!(Route::acquire(&Config::default(), directory, true, 2).is_err());
        assert_eq!(route.capture_sink(&config).unwrap(), HEADSET);
        assert_eq!(route.warning(host_audio), None);
        assert!(is_default(DESK).is_some());
        assert!(!present("rubylight-speakers"));

        // The desk plays on. Unplugged, the headset is gone from the capture too, and the session
        // manager must not put the desk in its place.
        let mut capture = Loopback::new_sink(2, HEADSET).unwrap();
        unplug(HEADSET);
        let until = Instant::now() + Duration::from_secs(3);
        let mut packet = Vec::new();
        let ended = loop {
            capture.wait(Duration::from_millis(20));
            match capture.read_into(240, &mut packet) {
                Ok(true) => assert!(packet.iter().all(|v| *v == 0.), "the desk is captured"),
                Ok(false) => (),
                Err(error) => break error,
            }
            assert!(Instant::now() < until, "the capture goes on");
        };
        assert!(ended.to_string().contains("went away"), "{ended:#}");
        assert!(route.capture_sink(&config).is_err());
        assert!(Loopback::new_sink(2, HEADSET).is_err());

        plug_in(HEADSET, "FL,FR");
        wait_for("the headset again", || route.capture_sink(&config).ok());
        let sound = play(directory, HEADSET, "FL,FR", &[0.25, 0.25]);
        let mut capture = Loopback::new_sink(2, HEADSET).unwrap();
        let level = heard(&mut capture, 2)[0];
        assert!((level - 0.25).abs() < 0.01, "{level}");
        drop((sound, capture, route));
        unplug(HEADSET);
        wait_for("no headset", || (!present(HEADSET)).then_some(()));
    }
}

fn the_default_is_followed_only_when_asked(directory: &Path) {
    plug_in(HEADSET, "FL,FR");
    wait_for("the headset", || present(HEADSET).then_some(()));
    let (follow, stay) = (config(""), config("auto_capture_sink = false\n"));
    let route = Route::acquire(&stay, directory, true, 2).unwrap();
    assert_eq!(route.capture_sink(&stay).unwrap(), DESK);
    choose(HEADSET);
    wait_for("the new default", || is_default(HEADSET));
    assert_eq!(route.capture_sink(&stay).unwrap(), DESK);
    assert_eq!(route.capture_sink(&follow).unwrap(), HEADSET);
    unplug(DESK);
    wait_for("the original device to leave", || {
        (!present(DESK)).then_some(())
    });
    assert!(route.capture_sink(&stay).is_err());
    assert_eq!(route.capture_sink(&follow).unwrap(), HEADSET);
    drop(route);
    plug_in(DESK, "FL,FR");
    wait_for("the original device again", || present(DESK).then_some(()));
    choose(DESK);
    wait_for("the old default", || is_default(DESK));
    unplug(HEADSET);
}

/// ALSA's 5.1 has the rear pair before the center. Each speaker keeps its sound all the same.
fn other_channel_orders(directory: &Path) {
    for (order, levels) in [
        ("FL,FR,RL,RR,FC,LFE", &[0.1, 0.2, 0.5, 0.6, 0.3, 0.4][..]),
        (
            "FL,FR,RL,RR,FC,LFE,SL,SR",
            &[0.1, 0.2, 0.5, 0.6, 0.3, 0.4, 0.7, 0.8],
        ),
    ] {
        plug_in(RECEIVER, order);
        wait_for("the receiver", || present(RECEIVER).then_some(()));
        let _sound = play(directory, RECEIVER, order, levels);
        let channels = levels.len();
        let mut capture = Loopback::new_sink(channels, RECEIVER).unwrap();
        let got = heard(&mut capture, channels);
        for (at, level) in got.iter().enumerate() {
            let expected = 0.1 * (at + 1) as f32;
            assert!((level - expected).abs() < 0.01, "{order}: {got:?}");
        }
        drop(capture);
        unplug(RECEIVER);
        wait_for("no receiver", || (!present(RECEIVER)).then_some(()));
    }
}

fn the_choice_survives_the_session_manager(directory: &Path, server: &mut pipewire::Server) {
    let config = config("");
    // Without a recording device the new session manager may never publish a
    // source default. Recovery must wait for one before touching its journal.
    pipewire::ask(
        "pw-cli",
        &[
            "create-node",
            "adapter",
            "{ factory.name=support.null-audio-sink node.name=test-mic media.class=Audio/Source/Virtual object.linger=true audio.position=[MONO] }",
        ],
    );
    wait_for("the recording device", || {
        pipewire::ask("pw-metadata", &["0", "default.audio.source"])
            .contains("test-mic")
            .then_some(())
    });
    let journals = ["audio-recovery.json", "microphone-recovery.json"];
    let saved = || journals.map(|name| directory.join(name).exists());
    let route = Route::acquire(&config, directory, false, 2).unwrap();
    let microphone = MicrophoneRoute::acquire(directory).unwrap();
    wait_for("the stream's default", || is_default(&route.sink));
    server.stop("wireplumber");
    wait_for("no defaults", || {
        endpoints()
            .unwrap()
            .iter()
            .all(|e| !e.default)
            .then_some(())
    });
    drop((route, microphone));
    assert_eq!(saved(), [true, true]);
    // Nothing could say what to put back after a stream that starts now.
    assert!(MicrophoneRoute::acquire(directory).is_err());

    let _watch = PendingRestoreWatch::start(directory.into());
    server.start("wireplumber");
    wait_for("the restored devices", || {
        (saved() == [false, false]).then_some(())
    });
    assert!(chosen(DESK));
    wait_for("the user's default", || is_default(DESK));
}
