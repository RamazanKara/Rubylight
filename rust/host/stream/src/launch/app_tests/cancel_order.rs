//! Stock Cancel follows a device's most recent surviving launch, even across publication.

use super::{admit_coop, coop_fixture, running_app};
use crate::{
    nucleus::{Admission, Game},
    quit::{QuitOutcome, QuitTarget, quit_running},
    state::{Launch, Shared, test_support::Fixture},
    workstation::games::fake::Pad,
};
use butterpollo_session::session::Role;
use std::sync::Arc;

fn receipt(h: &Shared, _device: &str) -> Option<QuitTarget> {
    QuitTarget::capture(h)
}

fn publish(f: &Fixture, launch: Launch) -> Arc<crate::state::Session> {
    f.stream(launch)
}

#[derive(Clone, Copy, Debug)]
enum Start {
    Coop,
    Return,
    Background,
    Isolated,
    Second,
    Resume,
    Replace,
}

fn exercise(start: Start, queued: bool, held: bool) {
    let (f, mut client, coop) = coop_fixture();
    let h = &f.host;
    client.uuid = "device".into();
    let device = &client.uuid;
    running_app(&f, if held { "another" } else { device });
    let initial = super::super::remote_game(h).unwrap().generation;
    if held || matches!(start, Start::Return) {
        let seat = admit_coop(h, &client, "before", &coop).unwrap();
        h.nucleus.leave(seat, "before");
    }
    let mut launch = f.launch(client.clone(), Role::Stream);
    if matches!(start, Start::Second) {
        launch.client = client.clone().second_screen();
    }
    let turn = h.transition().unwrap();
    let started = if matches!(start, Start::Return) {
        h.track_launch(device)
    } else {
        h.launch_started(&launch.client.uuid)
    };
    let early = queued.then(|| receipt(h, device));
    match start {
        Start::Coop | Start::Return => {
            launch.nucleus = Some(admit_coop(h, &client, &launch.id, &coop).unwrap());
        }
        Start::Background => {
            let mut config = (*h.config_snapshot()).clone();
            config
                .values
                .insert("background_mode".into(), "coop_helper".into());
            launch.background = Some(true);
            launch.nucleus = Some(
                h.nucleus
                    .admit(Admission {
                        client: &client,
                        launch: &launch.id,
                        game: Game::Background(&coop.app),
                        size: (1920, 1080),
                        config: &config,
                        warnings: Default::default(),
                        release_parked: &|| Ok(()),
                        instances: None,
                    })
                    .unwrap(),
            );
        }
        Start::Isolated => {
            let pad = Arc::new(Pad::plugged());
            pad.bind(&launch.id);
            assert!(h.background_games.set(pad).is_ok());
            launch.isolated = true;
        }
        Start::Replace => running_app(&f, device),
        Start::Second | Start::Resume => {}
    }
    let stream = publish(&f, launch);
    drop(started);
    drop(turn);
    let target = early.unwrap_or_else(|| receipt(h, device));
    assert_eq!(quit_running(h, device, target), QuitOutcome::Done);
    assert!(stream.stopping(), "{start:?} still running");
    let desktop = super::super::remote_game(h).map(|g| g.generation);
    if matches!(start, Start::Resume | Start::Replace) {
        assert!(desktop.is_none());
    } else {
        assert_eq!(desktop, Some(initial), "{start:?} closed the desktop");
    }
    if held {
        assert!(h.nucleus.player_launches().iter().any(|p| p.id == "before"));
    }
}

#[test]
fn desktop_then_coop() {
    exercise(Start::Coop, false, false);
}
#[test]
fn desktop_then_background() {
    exercise(Start::Background, false, false);
}
#[test]
fn desktop_then_isolated() {
    exercise(Start::Isolated, false, false);
}
#[test]
fn held_then_isolated() {
    exercise(Start::Isolated, false, true);
}
#[test]
fn queued_coop_resume() {
    exercise(Start::Return, true, false);
}
#[test]
fn queued_coop() {
    exercise(Start::Coop, true, false);
}
#[test]
fn queued_second_screen() {
    exercise(Start::Second, true, false);
}
#[test]
fn queued_plain_resume() {
    exercise(Start::Resume, true, false);
}
#[test]
fn queued_plain_replacement() {
    exercise(Start::Replace, true, false);
}

#[test]
fn newer_start_supersedes_a_queued_cancel() {
    let (f, client, coop) = coop_fixture();
    let h = &f.host;
    let device = &client.uuid;
    let before = {
        let _turn = h.transition().unwrap();
        let _started = h.launch_started(device);
        receipt(h, device)
    };
    let turn = h.transition().unwrap();
    let started = h.launch_started(device);
    let mut launch = f.launch(client.clone(), Role::Stream);
    launch.nucleus = Some(admit_coop(h, &client, &launch.id, &coop).unwrap());
    let stream = publish(&f, launch);
    drop(started);
    drop(turn);
    assert_eq!(quit_running(h, device, before), QuitOutcome::Changed);
    assert!(!stream.stopping());
}
