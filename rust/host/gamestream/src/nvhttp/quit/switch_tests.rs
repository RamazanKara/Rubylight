//! Moonlight's quits while Pause and play changes the game.

use crate::nvhttp::router;
use butterpollo_session::state::App;
use butterpollo_stream::{
    process::RunningApp,
    quick_suspend::{
        resume_for,
        switch::{
            Switch,
            test_support::{initially_paused, journal_exists},
        },
    },
    state::{AppStop, test_support::Fixture},
};

#[tokio::test]
async fn targeted_quit_acknowledges_only_the_second_game_and_rejects_both_stale_confirmations() {
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::Request,
    };
    use butterpollo_stream::session_actions;
    use rubylight_native_api::session::GameTarget;
    use tower::ServiceExt;

    let f = Fixture::new();
    let mut client = f.client(u32::MAX);
    client
        .extra
        .insert("host_control".into(), serde_json::Value::Bool(true));
    let h = &f.host;
    let original = initially_paused(&f);
    h.current_app.lock().unwrap().as_mut().unwrap().owner = client.uuid.clone();
    let target = || {
        let slot = h.current_app.lock().unwrap();
        let game = slot.as_ref().unwrap();
        GameTarget {
            app_id: game.id,
            generation: game.generation.clone(),
            returns: h.quick_suspend.returns(),
            separate: false,
        }
    };
    let before = target();
    use butterpollo_session::remote::Confirmation::{Replace, Terminate};
    for kind in [Replace, Terminate] {
        h.confirmations.lock().unwrap().ask(
            &client.uuid,
            kind,
            &original,
            before.app_id,
            std::time::Instant::now(),
        );
    }
    let second = {
        let _turn = h.transition().unwrap();
        let attempt = Switch::park(h, &original, "Phone".into()).unwrap();
        let mut game = RunningApp::with_environment(&App::desktop(), Default::default()).unwrap();
        game.owner = client.uuid.clone();
        *h.current_app.lock().unwrap() = Some(game);
        attempt.commit();
        target()
    };
    assert_eq!(
        before.app_id, second.app_id,
        "even an identical app has a new launch"
    );
    let cancel = |value: &GameTarget| {
        let request = Request::builder()
            .uri(format!("/cancel-game?target={value}"))
            .body(Body::empty())
            .unwrap();
        let response = router(h.clone(), true)
            .layer(Extension(f.connection(true)))
            .oneshot(request);
        async move {
            let bytes = to_bytes(response.await.unwrap().into_body(), 4096)
                .await
                .unwrap();
            String::from_utf8(bytes.to_vec()).unwrap()
        }
    };
    assert!(cancel(&before).await.contains(r#"status_code="409""#));
    assert!(session_actions::restore_pc_for(h, &client, &before).is_err());
    assert_eq!(target(), second);
    let response = cancel(&second).await;
    assert!(response.contains("<cancel>1</cancel>"), "{response}");
    assert!(response.contains(&format!("<GameQuitTarget>{second}</GameQuitTarget>")));
    let restored = target();
    assert_eq!(restored.generation, original);
    assert_ne!(restored.returns, before.returns);
    for kind in [Replace, Terminate] {
        assert!(
            !h.confirmations
                .lock()
                .unwrap()
                .active(&client.uuid, kind, &original)
        );
    }
    for stale in [&before, &second] {
        assert!(cancel(stale).await.contains(r#"status_code="409""#));
        assert!(session_actions::close_named_game(h, &client, stale).is_err());
        assert!(session_actions::restore_pc_for(h, &client, stale).is_err());
        assert_eq!(target(), restored);
        assert!(h.quick_suspend.suspended_now());
    }
    resume_for(h, "test cleanup");
}

#[tokio::test]
async fn quit_during_the_second_launch_cannot_quit_the_restored_first_game() {
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::Request,
    };
    use butterpollo_stream::{quit, session_actions};
    use std::time::{Duration, Instant};
    use tower::ServiceExt;
    for route in ["cancel", "browser", "native", "terminate"] {
        let f = Fixture::new();
        let mut client = f.client(u32::MAX);
        client
            .extra
            .insert("host_control".into(), serde_json::Value::Bool(true));
        let h = &f.host;
        let generation = initially_paused(&f);
        let owner = client.uuid.clone();
        h.current_app.lock().unwrap().as_mut().unwrap().owner = owner.clone();
        let thread_host = h.clone();
        let first = generation.clone();
        let (ready, waiting) = std::sync::mpsc::channel();
        let preparing = std::thread::spawn(move || {
            let _turn = thread_host.launch_transition.lock().unwrap();
            let _named = thread_host.launch_started(&owner);
            let _switch = Switch::park(&thread_host, &first, "Phone".into()).unwrap();
            ready.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(8);
            while !thread_host.launch_stopped() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(thread_host.launch_stopped());
        });
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        match route {
            "terminate" => {
                // A legacy Terminate tile waits instead of cancelling B. Poll
                // the HTTP handler once so it has actually queued the request
                // before making the preparation fail.
                let pending = router(h.clone(), true)
                    .layer(Extension(f.connection(true)))
                    .oneshot(
                        Request::builder()
                            .uri("/launch?appid=2147483504")
                            .body(Body::empty())
                            .unwrap(),
                    );
                tokio::pin!(pending);
                tokio::select! {
                    biased;
                    early = &mut pending => panic!("Terminate skipped the transition: {early:?}"),
                    () = std::future::ready(()) => {}
                }
                assert!(h.stop_launch(|device| device == client.uuid));
                let response = pending.await.unwrap();
                let xml = to_bytes(response.into_body(), 4096).await.unwrap();
                let xml = String::from_utf8_lossy(&xml);
                assert!(
                    xml.contains("The game changed before it could be closed."),
                    "{xml}"
                );
            }
            "cancel" => {
                let response = router(h.clone(), true)
                    .layer(Extension(f.connection(true)))
                    .oneshot(
                        Request::builder()
                            .uri("/cancel")
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                let xml = to_bytes(response.into_body(), 4096).await.unwrap();
                assert!(String::from_utf8_lossy(&xml).contains("<cancel>1</cancel>"));
            }
            "browser" => assert_eq!(
                quit::stop_streams_for(h, &client.uuid, true),
                quit::StopStreams::Stopped
            ),
            _ => session_actions::session_action(h, &client, session_actions::Action::CloseGame)
                .unwrap(),
        }
        preparing.join().unwrap();
        {
            let current = h.current_app.lock().unwrap();
            let restored = current.as_ref().unwrap();
            assert_eq!(restored.generation, generation, "{route}");
            assert_eq!(restored.owner, client.uuid, "{route}");
        }
        assert!(h.quick_suspend.suspended_now(), "{route}");
        assert!(journal_exists(&f));
        resume_for(h, "test cleanup");
    }
}

#[test]
fn cancel_queued_on_a_busy_worker_does_not_close_a_game_restored_before_it_runs() {
    queued_legacy_quit(false);
}

#[test]
fn queued_legacy_quit_cannot_follow_the_owner_to_a_successful_replacement() {
    queued_legacy_quit(true);
}

fn queued_legacy_quit(replace: bool) {
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::Request,
    };
    use butterpollo_stream::{quit, session_actions};
    use std::time::Duration;
    use tower::ServiceExt;

    let rt = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let f = Fixture::new();
    let mut client = f.client(u32::MAX);
    client
        .extra
        .insert("host_control".into(), serde_json::Value::Bool(true));
    let h = &f.host;
    let original = initially_paused(&f);
    h.current_app.lock().unwrap().as_mut().unwrap().owner = client.uuid.clone();
    let (release, blocker) = std::sync::mpsc::channel();
    let occupied = rt.spawn_blocking(move || blocker.recv_timeout(Duration::from_secs(8)).unwrap());
    // Queue either on the original foreground, or while it is parked.
    let turn = h.transition().unwrap();
    let attempt = (!replace).then(|| Switch::park(h, &original, "Phone".into()).unwrap());
    let returns = h.quick_suspend.returns();
    let at_receipt = quit::QuitTarget::capture(h);
    let mut cancel = Box::pin(
        router(h.clone(), true)
            .layer(Extension(f.connection(true)))
            .oneshot(
                Request::builder()
                    .uri("/cancel")
                    .body(Body::empty())
                    .unwrap(),
            ),
    );
    rt.block_on(async {
        tokio::select! {
            biased;
            early = &mut cancel => panic!("worker was not occupied: {early:?}"),
            () = std::future::ready(()) => {}
        }
    });
    let expected = if replace {
        let switch = Switch::park(h, &original, "Phone".into()).unwrap();
        let mut second = RunningApp::with_environment(&App::desktop(), Default::default()).unwrap();
        second.owner = client.uuid.clone();
        let expected = second.generation.clone();
        *h.current_app.lock().unwrap() = Some(second);
        switch.commit();
        expected
    } else {
        drop(attempt);
        original
    };
    drop(turn);
    assert_eq!(h.quick_suspend.returns() == returns, replace);
    release.send(()).unwrap();
    rt.block_on(async {
        occupied.await.unwrap();
        let reply = cancel.await.unwrap();
        let xml = to_bytes(reply.into_body(), 4096).await.unwrap();
        assert!(String::from_utf8_lossy(&xml).contains("<cancel>1</cancel>"));
    });
    session_actions::session_action_at(h, &client, session_actions::Action::CloseGame, at_receipt)
        .unwrap();
    assert_eq!(
        h.current_app.lock().unwrap().as_ref().unwrap().generation,
        expected
    );
    if replace {
        h.stop_app(AppStop::WebUi);
    }
    assert!(h.quick_suspend.suspended_now());
    resume_for(h, "test cleanup");
}
