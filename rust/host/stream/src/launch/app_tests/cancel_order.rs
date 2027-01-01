//! Stock Cancel follows a device's most recent surviving launch, even across publication.

use super::{admit_coop, coop_fixture, running_app};
use crate::{
    nucleus::{Admission, Game},
    quit::{self, QuitOutcome, Ticket, starts::Kind},
    state::Shared,
    workstation::games::fake::Pad,
};
use butterpollo_session::session::Role;
use std::sync::Arc;

fn receipt(h: &Shared, device: &str) -> Ticket {
    h.starts.latest(device).expect("a start at receipt")
}

pub(super) fn record_desktop(h: &Shared, owner: &str) {
    let generation = super::super::remote_game(h).unwrap().generation;
    let turn = h.transition().unwrap();
    let started = h.launch_started(owner);
    assert!(
        started
            .opening
            .as_ref()
            .unwrap()
            .publish(Kind::Desktop, &generation)
    );
    drop(started);
    drop(turn);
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
    let owner = if held { "another" } else { device };
    running_app(&f, owner);
    record_desktop(h, owner);
    let initial = super::super::remote_game(h).unwrap().generation;
    if held || matches!(start, Start::Return) {
        let seat = admit_coop(h, &client, "before", &coop).unwrap();
        h.nucleus.leave(seat, "before");
        // Nucleus can run only one session. Its previous co-op seat is
        // still remembered while the next background game starts.
        if matches!(start, Start::Background) {
            assert!(h.nucleus.end(seat.session));
        }
    }
    let mut launch = f.launch(client.clone(), Role::Stream);
    if matches!(start, Start::Second) {
        launch.client = client.clone().second_screen();
    }
    let turn = h.transition().unwrap();
    let started = h.launch_started(&launch.client.uuid);
    let opening = started.opening.as_ref().unwrap();
    opening.identify(&launch.id);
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
            assert!(
                h.background_games
                    .set(pad as Arc<dyn crate::workstation::games::BackgroundGames>)
                    .is_ok()
            );
            launch.isolated = true;
        }
        Start::Replace => running_app(&f, device),
        Start::Second | Start::Resume => {}
    }
    assert!(opening.complete(h, &launch, None));
    let stream = f.stream(launch);
    drop(started);
    drop(turn);
    let target = early.unwrap_or_else(|| receipt(h, device));
    assert_eq!(quit::cancel_start(h, device, target), QuitOutcome::Done);
    assert!(stream.stopping(), "{start:?} still running");
    let desktop = super::super::remote_game(h).map(|g| g.generation);
    if matches!(start, Start::Resume | Start::Replace) {
        assert!(desktop.is_none());
    } else {
        assert_eq!(desktop, Some(initial), "{start:?} closed the desktop");
    }
    if held && !matches!(start, Start::Background) {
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
fn remembered_coop_then_background() {
    exercise(Start::Background, false, true);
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
    let opening = started.opening.as_ref().unwrap();
    opening.identify(&launch.id);
    launch.nucleus = Some(admit_coop(h, &client, &launch.id, &coop).unwrap());
    assert!(opening.complete(h, &launch, None));
    let stream = f.stream(launch);
    drop(started);
    drop(turn);
    assert_eq!(quit::cancel_start(h, device, before), QuitOutcome::Changed);
    assert!(!stream.stopping());
}

#[test]
fn desktop_cancel_preserves_other_devices_and_the_older_second_screen() {
    let (f, mut client, _) = coop_fixture();
    let h = &f.host;
    let device = client.uuid.clone();
    running_app(&f, &device);
    let secondary = f.session(client.clone().second_screen(), Role::Stream);
    let main = f.session(client.clone(), Role::Stream);
    client.uuid = "other".into();
    let other = f.session(client, Role::Stream);
    record_desktop(h, &device);
    assert_eq!(
        quit::cancel_start(h, &device, receipt(h, &device)),
        QuitOutcome::Done
    );
    assert!(main.stopping());
    assert!(!secondary.stopping() && !other.stopping());
    assert!(super::super::remote_game(h).is_none());
}

#[test]
fn cancel_after_admission_prevents_publication_and_releases_only_that_seat() {
    let (f, client, coop) = coop_fixture();
    let h = &f.host;
    let mut other = client.clone();
    other.uuid = "other".into();
    let previous = admit_coop(h, &other, "other-player", &coop).unwrap();
    let _turn = h.transition().unwrap();
    let started = h.launch_started(&client.uuid);
    let opening = started.opening.as_ref().unwrap();
    let mut launch = f.launch(client.clone(), Role::Stream);
    opening.identify(&launch.id);
    let seat = admit_coop(h, &client, &launch.id, &coop).unwrap();
    launch.nucleus = Some(seat);
    launch.held = Some(Arc::new(crate::nucleus::Held::new(
        h,
        seat,
        &launch.id,
        Some(opening),
    )));
    assert_eq!(
        quit::cancel_start(h, &client.uuid, receipt(h, &client.uuid)),
        QuitOutcome::Done
    );
    assert!(!opening.complete(h, &launch, None));
    drop(started);
    drop(launch);
    assert!(h.starts.latest(&client.uuid).is_none());
    let session = h.nucleus.instance(previous.session).unwrap();
    assert_eq!(session.session(|s| s.slot_of(&client.uuid)), None);
    assert_eq!(
        session.session(|s| s.slot_of(&other.uuid)),
        Some(previous.slot)
    );
}
