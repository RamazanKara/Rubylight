//! Nightjar -> paired Play -> the shared control worker, including a
//! permission change between receive and dispatch. No desktop injector.
use super::*;
use crate::media::session::input_tests::script;
use rubylight_wire::input::Input;
use std::{sync::atomic::AtomicBool, time::Duration};

#[derive(Default)]
struct Feedback {
    motor: AtomicBool,
    samples: AtomicBool,
    led: AtomicBool,
    text: AtomicBool,
    png: AtomicBool,
    image: AtomicBool,
    position: AtomicBool,
}
impl Listener for Feedback {
    fn control_event(&self, event: nightjar_engine::control::ControlEvent) {
        use nightjar_engine::control::ControlEvent::*;
        match event {
            Rumble { low_frequency, .. } => self.motor.store(low_frequency != 0, Ordering::Release),
            ControllerHaptics(p) => self.samples.store(p.frames() == 240, Ordering::Release),
            SetControllerLed { controller: 0, .. } => self.led.store(true, Ordering::Release),
            ClipboardSync(frame) => match frame.kind {
                rubylight_protocol::clipboard_sync::KIND_TEXT => {
                    self.text.store(true, Ordering::Release)
                }
                rubylight_protocol::clipboard_sync::KIND_PNG => {
                    self.png.store(true, Ordering::Release)
                }
                _ => {}
            },
            CursorShape(nightjar_engine::control::CursorShape::Image { .. }) => {
                self.image.store(true, Ordering::Release)
            }
            CursorPosition(_) => self.position.store(true, Ordering::Release),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stop {
    Lock,
    Revoke,
    Takeover,
    Disconnect,
    Quiet,
    Picture,
}

async fn while_held(stop: Stop) {
    let fixture = Fixture::new();
    let client = fixture.client(u32::MAX);
    let recorder = Arc::new(reconnect_harness::Fixture {
        record_inputs: AtomicBool::new(true),
        ..Default::default()
    });
    recorder
        .screen_locked
        .store(stop == Stop::Revoke, Ordering::Release);
    fixture.host.set_reconnect_fixture(recorder.clone());
    fixture
        .host
        .config
        .write()
        .unwrap()
        .values
        .insert("capture".into(), "dxgi".into());
    let (app, listener) = desktop(&fixture);
    let id = &fixture.host.identity;
    let device =
        ClientIdentity::from_pem(client.uuid.clone(), &id.certificate, &id.private_pem).unwrap();
    let port = listener.endpoint.local_addr().unwrap().port();
    let pc = Client::<()>::new("127.0.0.1", port + 5, Arc::new(device))
        .unwrap()
        .with_https_port(port);
    pc.pin_server_certificate_der(Some(id.der.clone()));
    let mut launch = launch(app.id());
    launch.options.clipboard_sync = stop == Stop::Revoke;
    let play = tokio::task::spawn_blocking(move || Play::start(&pc, launch))
        .await
        .unwrap()
        .unwrap();
    let send = Arc::new(AtomicBool::new(true));
    let pending = send.clone();
    let mut queue = nightjar_gamestream::input::InputQueue::for_events(u32::MAX);
    let mut again = false;
    let driver = play
        .start_input(move |now, sender| {
            if pending.swap(false, Ordering::Acquire) {
                if again && stop == Stop::Lock {
                    // Same device and generation. A fresh change of its
                    // controls must work without having to reconnect it.
                    for e in script(false).into_iter().chain(script(true)) {
                        queue.offer_event(e).unwrap();
                    }
                    return queue.poll_into(now, false, false, false, sender).0;
                }
                if again && stop == Stop::Picture {
                    queue.offer_event(script(false)[0].clone()).unwrap();
                    queue.offer_event(script(true)[0].clone()).unwrap();
                    return queue.poll_into(now, false, false, false, sender).0;
                }
                again = true;
                if stop == Stop::Disconnect {
                    queue.send_text(&"x".repeat(22000)).unwrap();
                }
                queue
                    .offer_event(nightjar_engine::input::InputEvent::ControllerArrival {
                        number: 0,
                        kind: 2,
                        capabilities: rubylight_wire::haptics::CAPABILITY,
                        supported_buttons: 0,
                    })
                    .unwrap();
                for event in script(true) {
                    queue.offer_event(event).unwrap();
                }
            }
            queue.poll_into(now, false, false, false, sender).0
        })
        .unwrap()
        .unwrap();
    let out = Output::default();
    let feedback = Arc::new(Feedback::default());
    let shared = Arc::new(Shared::new(feedback.clone(), false, false));
    let started = play
        .start_media(
            SessionConfig::default(),
            Box::new(out.clone()),
            Box::new(out),
            shared.clone(),
            Arc::new(AudioShared::default()),
        )
        .unwrap();
    assert!(
        started
            .outcome
            .host_control_messages
            .contains(&rubylight_protocol::cursor_shape::CURSOR_SHAPE_REQUEST_MESSAGE_TYPE)
            && started
                .outcome
                .host_control_messages
                .contains(&rubylight_protocol::cursor_shape::CURSOR_POSITION_MESSAGE_TYPE)
    );
    shared.started();
    let media = listener.service.pipeline.clone().unwrap();
    let mut poll = media.recorded_input(&fixture.host);
    let held = || {
        let seen = recorder.forwarded_inputs.lock().unwrap();
        seen.iter()
            .any(|e| matches!(e, Input::Keyboard { down: true, .. }))
            && seen
                .iter()
                .any(|e| matches!(e, Input::MouseButton { down: true, .. }))
            && seen
                .iter()
                .any(|e| matches!(e,Input::Controller{sticks,..} if sticks[0]!=0))
    };
    until("input passed to the shared injector", WAIT, || {
        poll();
        held()
    })
    .await;
    assert!(recorder.forwarded_inputs.lock().unwrap().iter().any(|e| {
        matches!(e, Input::Arrival { capabilities, .. } if capabilities & rubylight_wire::haptics::CAPABILITY != 0)
    }));
    if stop == Stop::Disconnect {
        let seen = recorder.forwarded_inputs.lock().unwrap();
        let size: usize = seen
            .iter()
            .take_while(|e| !matches!(e, Input::Keyboard { .. }))
            .filter_map(|e| match e {
                Input::Text(text) => Some(text.len()),
                _ => None,
            })
            .sum();
        assert_eq!(size, 22000);
    }
    use rubylight_wire::haptics;
    let running = || feedback.motor.load(Ordering::Acquire);
    recorder.pad_feedback.lock().unwrap().extend([
        (0x010b, vec![0xee, 0xff, 0xc0, 0, 0, 0, 1, 1, 0, 0]),
        (
            haptics::PACKET_TYPE,
            haptics::encode_pcm(0, 1, &[1; 960]).unwrap(),
        ),
        (0x5502, vec![0, 0, 1, 2, 3]),
    ]);
    if stop == Stop::Picture {
        let link = listener
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap()
            .peers
            .values()
            .find_map(|l| l.upgrade())
            .unwrap();
        link.output.with_picture_turn(|| {
            // A concurrent route lookup must not discard the incoming key.
            let _reader = listener
                .service
                .hub
                .as_ref()
                .unwrap()
                .routes
                .read()
                .unwrap();
            // The feedback burst must be waiting for this turn by the
            // time the player presses a key on a different socket.
            poll();
            std::thread::sleep(Duration::from_millis(20));
            recorder.forwarded_inputs.lock().unwrap().clear();
            send.store(true, Ordering::Release);
            driver.waker().unpark();
            let start = std::time::Instant::now();
            while start.elapsed() < Duration::from_millis(150) {
                poll();
                if recorder
                    .forwarded_inputs
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|e| matches!(e, Input::Keyboard { down: true, .. }))
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!("incoming input waited for the picture sender")
        });
    }
    until("pad feedback returns", WAIT, || {
        poll();
        running()
            && feedback.led.load(Ordering::Acquire)
            && feedback.samples.load(Ordering::Acquire)
    })
    .await;
    if stop == Stop::Revoke {
        use butterpollo_session::clipboard_image::{Image, encode_png};
        use butterpollo_stream::stream::clipboard_sync::tests::FAKE;
        use nightjar_engine::control::ClientMessage;
        use rubylight_protocol::clipboard_sync::{Frame, KIND_PNG, KIND_TEXT};
        let play = &started.playback.play;
        // The two one-shot preferences can arrive before Windows reports
        // a player desktop. Hold them across any number of locked passes.
        let link = listener
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap()
            .peers
            .values()
            .find_map(|l| l.upgrade())
            .unwrap();
        // An aborted FETCH, even before its header is read, must not
        // close the STATE listener or restart the current attachment.
        let mut aborted = link
            .connection
            .open(rubylight_native::wire::stream::REQUEST)
            .await
            .unwrap();
        aborted.reset(rubylight_native::wire::stream::close::FORMAT);
        play.desktop(ClientMessage::ClipboardSync(Frame::hello(1)))
            .unwrap();
        play.desktop(ClientMessage::CursorShapeRequest {
            enabled: true,
            want_position: true,
            want_state: false,
        })
        .unwrap();
        until("both preferences retained while locked", WAIT, || {
            poll();
            link.desktop.setup_pending()
        })
        .await;
        assert!(!feedback.image.load(Ordering::Acquire) && !feedback.text.load(Ordering::Acquire));
        recorder.screen_locked.store(false, Ordering::Release);
        poll();
        let png = |v| {
            encode_png(&Image {
                width: 2,
                height: 2,
                rgba: vec![v; 16],
            })
            .unwrap()
        };
        let data = png(200);
        for (kind, payload) in [(KIND_TEXT, vec![65; 2000]), (KIND_PNG, data.clone())] {
            play.desktop(ClientMessage::ClipboardSync(Frame {
                kind,
                token: 5,
                payload,
            }))
            .unwrap();
        }
        until(
            "both client offers reach the memory clipboard",
            WAIT,
            || {
                poll();
                let c = FAKE.0.lock().unwrap();
                c.text.len() == 2000 && c.png.as_ref() == Some(&data)
            },
        )
        .await;
        FAKE.copy_text_and_png(&"b".repeat(2200), png(245));
        until("both host offers reach the Nightjar listener", WAIT, || {
            poll();
            feedback.text.load(Ordering::Acquire) && feedback.png.load(Ordering::Acquire)
        })
        .await;
        #[cfg(not(target_os = "macos"))]
        {
            let session = fixture
                .host
                .sessions
                .lock()
                .unwrap()
                .active
                .values()
                .next()
                .unwrap()
                .clone();
            until("device-drawn pointer", WAIT, || {
                poll();
                session.client_cursor.active()
            })
            .await;
            reconnect_harness::fixture::cursor(&session);
            until("shape and position reach Nightjar", WAIT, || {
                poll();
                feedback.position.load(Ordering::Acquire) && feedback.image.load(Ordering::Acquire)
            })
            .await;
        }
    }
    let count = || recorder.input_releases.load(Ordering::Acquire);
    let before = count();
    let mut started = Some(started);
    recorder.forwarded_inputs.lock().unwrap().clear();
    match stop {
        Stop::Lock => recorder.screen_locked.store(true, Ordering::Release),
        Stop::Revoke => {
            fixture.host.paired.write().unwrap().clients[0].perm =
                butterpollo_stream::device_access::VIEW
        }
        Stop::Takeover => {
            let mut other = client;
            other.uuid = "next-device".into();
            fixture.host.continue_here(&other).unwrap();
        }
        Stop::Disconnect | Stop::Picture => {
            let end = started.take();
            tokio::task::spawn_blocking(move || drop(end))
                .await
                .unwrap();
        }
        Stop::Quiet => {
            // The feedback pump normally keeps the lease alive even at rest.
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let hub = listener.service.hub.as_ref().unwrap();
            let link = hub
                .routes
                .read()
                .unwrap()
                .peers
                .values()
                .find_map(|l| l.upgrade())
                .unwrap();
            link.silence();
            poll();
        }
    }
    until("release without waiting for another press", WAIT, || {
        poll();
        count() > before
    })
    .await;
    until("motors zero", Duration::from_secs(1), || !running()).await;
    if stop == Stop::Revoke {
        let link = listener
            .service
            .hub
            .as_ref()
            .unwrap()
            .routes
            .read()
            .unwrap()
            .peers
            .values()
            .find_map(|l| l.upgrade())
            .unwrap();
        let request = rubylight_native::Request {
            method: 24,
            json: br#"{"kind":2,"revision":1}"#.to_vec(),
            ..Default::default()
        };
        assert_eq!(link.fetch(&request).status, 403);
    }
    if matches!(stop, Stop::Revoke | Stop::Lock) {
        // Keep servicing confirmations and the next input round while
        // FocusLost and MotorZero cross the two sockets. An 80 ms nap
        // after sending would expire the entire 32 ms inbox.
        let mut service = async |duration| {
            let start = std::time::Instant::now();
            while start.elapsed() < duration {
                poll();
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        service(Duration::from_millis(80)).await;
        assert!(
            recorder.forwarded_inputs.lock().unwrap().is_empty(),
            "host released input was replayed before a new press"
        );
        send.store(true, Ordering::Release);
        driver.waker().unpark();
        if stop == Stop::Lock {
            until("new input reaches sign-in", WAIT, || {
                poll();
                held()
            })
            .await;
        } else {
            service(Duration::from_millis(80)).await;
            assert!(recorder.forwarded_inputs.lock().unwrap().is_empty());
        }
    }
    drop(poll);
    tokio::task::spawn_blocking(move || drop((driver, started)))
        .await
        .unwrap();
    until("client ends the shared session", WAIT, || {
        fixture.host.sessions.lock().unwrap().idle()
    })
    .await;
    listener.shutdown().await;
}

macro_rules! check {
    ($name:ident,$case:ident) => {
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $name() {
            while_held(Stop::$case).await
        }
    };
}
check!(native_input_lock_while_held, Lock);
check!(native_input_while_picture_turn_held, Picture);
check!(native_input_revoke_while_held, Revoke);
check!(native_input_takeover_while_held, Takeover);
check!(native_input_end_while_held, Disconnect);
check!(native_input_silence_while_held, Quiet);
