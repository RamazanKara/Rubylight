//! Tests for the macOS desktop input worker: non-blocking control passes,
//! relative-move coalescing across slow WindowServer posts, stale click drop,
//! and multi-client handoff ordering.

use super::*;
use crate::input::display_rect::OutputInfo;
use crate::input::sink::PostedEvent;
use butterpollo_config::config::Config;
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};

struct SlowSink {
    posted: Mutex<Vec<PostedEvent>>,
    cursor: Mutex<(f64, f64)>,
    gate: Arc<(Mutex<bool>, Condvar)>,
    first_entered: Arc<AtomicBool>,
    post_delay: Duration,
}

impl SlowSink {
    fn new(cursor: (f64, f64), post_delay: Duration) -> (Arc<Self>, Arc<(Mutex<bool>, Condvar)>) {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let sink = Arc::new(Self {
            posted: Mutex::new(Vec::new()),
            cursor: Mutex::new(cursor),
            gate: gate.clone(),
            first_entered: Arc::new(AtomicBool::new(false)),
            post_delay,
        });
        (sink, gate)
    }

    fn events(&self) -> Vec<PostedEvent> {
        self.posted.lock().unwrap().clone()
    }
}

struct SharedSink(Arc<SlowSink>);

impl EventSink for SharedSink {
    fn post(&mut self, event: &PostedEvent) -> Result<()> {
        if !self.0.first_entered.swap(true, Ordering::AcqRel) {
            let (lock, cvar) = &*self.0.gate;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cvar.wait(open).unwrap();
            }
        } else if !self.0.post_delay.is_zero() {
            std::thread::sleep(self.0.post_delay);
        }
        if let PostedEvent::MouseMove { position, .. } = *event {
            *self.0.cursor.lock().unwrap() = position;
        }
        self.0.posted.lock().unwrap().push(event.clone());
        Ok(())
    }

    fn cursor_location(&self) -> Option<(f64, f64)> {
        Some(*self.0.cursor.lock().unwrap())
    }

    fn cursor_visible(&self) -> bool {
        true
    }

    fn person_at_the_mac(&self) -> bool {
        false
    }

    fn initial_caps_lock(&self) -> bool {
        false
    }
}

fn single_display() -> Result<Vec<OutputInfo>> {
    Ok(vec![OutputInfo {
        id: 1,
        primary: true,
        rect: Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        },
    }])
}

#[test]
fn slow_cgevent_post_never_blocks_control_thread_and_coalesces_moves() {
    let (sink, gate) = SlowSink::new((500.0, 500.0), Duration::ZERO);
    let (front_sink, front_gate) = SlowSink::new((500.0, 500.0), Duration::ZERO);
    *front_gate.0.lock().unwrap() = true;
    let worker_sink = sink.clone();
    let (done_tx, done_rx) = mpsc::channel();
    let mut injector = Injector::new_control_with(
        "display-1",
        "disabled",
        &Config::default(),
        Default::default(),
        || true,
        move || Ok(Box::new(SharedSink(front_sink))),
        move || Ok(Box::new(SharedSink(worker_sink))),
        single_display,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
        move |events, _, _| {
            let _ = done_tx.send(events.len());
        },
    )
    .expect("new_control_with");

    // First move enters the worker and stalls inside `CGEvent::post`.
    let started = Instant::now();
    injector.begin_input_pass(Some(started));
    assert!(
        injector
            .apply_all(&[Event::Relative { x: 4, y: 0 }])
            .is_empty()
    );
    assert!(injector.queued_desktop_input());

    let wait_enter = Instant::now();
    while !sink.first_entered.load(Ordering::Acquire) {
        assert!(
            wait_enter.elapsed() < Duration::from_secs(2),
            "worker did not pick up first move"
        );
        std::thread::sleep(Duration::from_millis(1));
    }

    // While the worker is blocked inside `post`, 50 more moves + steady-state
    // `follow_session` calls (`set_stream_size`, `hold_positions`,
    // `set_client_controller_allowed`) must return immediately without blocking
    // and coalesce into a single summed move.
    let burst_start = Instant::now();
    for _ in 0..50 {
        injector.set_stream_size(1920, 1080);
        injector.hold_positions(false);
        injector.set_client_controller_allowed(true);
        injector.begin_input_pass(Some(Instant::now()));
        assert!(
            injector
                .apply_all(&[Event::Relative { x: 2, y: 1 }])
                .is_empty()
        );
        assert!(injector.queued_desktop_input());
    }
    assert!(
        burst_start.elapsed() < Duration::from_millis(50),
        "control thread blocked for {:?}",
        burst_start.elapsed()
    );

    // Hold the stall long enough to prove `take_desktop_peaks` reports it.
    std::thread::sleep(Duration::from_millis(30));
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }

    // Expect two delivered batches: the initial move and one coalesced batch of 50 moves.
    let mut delivered = 0;
    let deadline = Instant::now() + Duration::from_secs(2);
    while delivered < 2 && Instant::now() < deadline {
        if let Ok(n) = done_rx.recv_timeout(Duration::from_millis(50)) {
            delivered += n;
        }
    }
    let events = sink.events();
    assert_eq!(
        events.len(),
        2,
        "50 moves while blocked should coalesce into 1 move: {events:?}"
    );
    match &events[1] {
        PostedEvent::MouseMove { delta, .. } => assert_eq!(*delta, (100, 50)),
        other => panic!("unexpected event: {other:?}"),
    }
    let (queue_max, inject_max) = injector.take_desktop_peaks();
    assert!(
        inject_max >= Duration::from_millis(25),
        "inject_max should measure the stalled post: {inject_max:?}"
    );
    assert!(
        queue_max >= Duration::from_millis(20),
        "queue_max should measure the wait behind the stalled post: {queue_max:?}"
    );
}

#[test]
fn slow_driver_queue_coalesces_without_crossing_click_edges() {
    let start = Instant::now();
    for delay in [2, 5, 20] {
        let queue = queue::Queue::default();
        let mut sum = 0i32;
        let mut edges = Vec::new();
        for tick in 0..=1000u64 {
            let now = start + Duration::from_millis(tick);
            if tick < 1000 {
                if matches!(tick, 317 | 743) {
                    assert!(queue.push(Work::Input(Input {
                        events: vec![Event::MouseButton {
                            button: 1,
                            down: tick == 317,
                        }],
                        received: Some(now),
                        queued: now,
                        token: 0,
                    })));
                }
                assert!(queue.push(Work::Input(Input {
                    events: vec![Event::Relative { x: 1, y: 0 }],
                    received: Some(now),
                    queued: now,
                    token: 0,
                })));
            }
            if tick % delay == 0
                && let Some((_, Some(Work::Input(batch)), _)) = queue.next(Some(now))
            {
                let done = now + Duration::from_millis(delay);
                assert!(done - batch.received.unwrap() <= Duration::from_millis(2 * delay));
                for event in batch.events {
                    match event {
                        Event::Relative { x, .. } => sum += i32::from(x),
                        Event::MouseButton { down, .. } => edges.push((sum, down)),
                        _ => unreachable!(),
                    }
                }
            }
        }
        assert_eq!(sum, 1000);
        assert_eq!(edges, [(317, true), (743, false)]);
    }
}

#[test]
fn handoff_revokes_pending_presses_and_orders_release_before_next_peer() {
    let (sink_a, gate_a) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    let (front_a, fg_a) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    *fg_a.0.lock().unwrap() = true;
    let worker_a = sink_a.clone();

    let (sink_b, gate_b) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    *gate_b.0.lock().unwrap() = true;
    let (front_b, fg_b) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    *fg_b.0.lock().unwrap() = true;
    let worker_b = sink_b.clone();

    let b_done = Arc::new(AtomicUsize::new(0));
    let b_done_cb = b_done.clone();

    let mut peer_a = Injector::new_control_with(
        "display-1",
        "disabled",
        &Config::default(),
        Default::default(),
        || true,
        move || Ok(Box::new(SharedSink(front_a))),
        move || Ok(Box::new(SharedSink(worker_a))),
        single_display,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
        |_, _, _| {},
    )
    .expect("peer_a");

    let mut peer_b = Injector::new_control_with(
        "display-1",
        "disabled",
        &Config::default(),
        Default::default(),
        || true,
        move || Ok(Box::new(SharedSink(front_b))),
        move || Ok(Box::new(SharedSink(worker_b))),
        single_display,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
        move |_, _, _| {
            b_done_cb.fetch_add(1, Ordering::AcqRel);
        },
    )
    .expect("peer_b");

    // Peer A presses left button (blocks in gate_a), then queues another press.
    peer_a.apply_all(&[Event::MouseButton {
        button: 1,
        down: true,
    }]);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !sink_a.first_entered.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    peer_a.apply_all(&[Event::MouseButton {
        button: 3,
        down: true,
    }]);

    // Handoff to Peer B: revokes A's queued right-press, schedules A's release,
    // and B's press waits until A's release finishes (without blocking control).
    peer_a.release_for_handoff(false);
    let enqueue_b = Instant::now();
    peer_b.apply_all(&[Event::MouseButton {
        button: 1,
        down: true,
    }]);
    assert!(enqueue_b.elapsed() < Duration::from_millis(20));

    // Peer B must not have delivered while A is still holding the button.
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(b_done.load(Ordering::Acquire), 0);

    // Release A's stall: A releases left button (never posting the revoked right
    // press), then B delivers its press.
    {
        let (lock, cvar) = &*gate_a;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while b_done.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }

    let a_events = sink_a.events();
    assert!(
        a_events.iter().any(|e| matches!(
            e,
            PostedEvent::MouseButton {
                button: 0,
                down: false,
                ..
            }
        )),
        "peer A must release its held left button: {a_events:?}"
    );
    assert!(
        !a_events.iter().any(|e| matches!(
            e,
            PostedEvent::MouseButton {
                button: 1,
                down: true,
                ..
            }
        )),
        "peer A's revoked right button press must not be posted: {a_events:?}"
    );
    assert_eq!(sink_b.events().len(), 1);
}

#[test]
fn in_flight_batch_refuses_presses_after_revoke() {
    let (sink, gate) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    let (front_sink, fg) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    *fg.0.lock().unwrap() = true;
    let worker_sink = sink.clone();

    let mut injector = Injector::new_control_with(
        "display-1",
        "disabled",
        &Config::default(),
        Default::default(),
        || true,
        move || Ok(Box::new(SharedSink(front_sink))),
        move || Ok(Box::new(SharedSink(worker_sink))),
        single_display,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
        |_, _, _| {},
    )
    .expect("injector");

    // Single batch: move stalls in sink.post, followed by a left mouse down.
    injector.apply_all(&[
        Event::Relative { x: 1, y: 0 },
        Event::MouseButton {
            button: 1,
            down: true,
        },
    ]);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !sink.first_entered.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }

    // Revoke and drop while the move is still in flight.
    injector.revoke_all();
    drop(injector);

    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    std::thread::sleep(Duration::from_millis(40));

    let events = sink.events();
    assert!(
        !events.iter().any(|e| matches!(
            e,
            PostedEvent::MouseButton {
                button: 0,
                down: true,
                ..
            }
        )),
        "revoked client must not post remaining presses in an in-flight batch: {events:?}"
    );
}

#[test]
fn touch_mouse_mode_release_survives_250ms_stall() {
    let mut batch = Input {
        events: vec![
            Event::Touch {
                event: 1,
                id: 1,
                x: 0.5,
                y: 0.5,
                pressure: 0.5,
                major: 0.0,
                minor: 0.0,
                rotation: 0,
            },
            Event::Touch {
                event: 2,
                id: 1,
                x: 0.5,
                y: 0.5,
                pressure: 0.0,
                major: 0.0,
                minor: 0.0,
                rotation: 0,
            },
            Event::Touch {
                event: 4,
                id: 2,
                x: 0.5,
                y: 0.5,
                pressure: 0.0,
                major: 0.0,
                minor: 0.0,
                rotation: 0,
            },
        ],
        received: None,
        queued: Instant::now(),
        token: 0,
    };
    let dropped = batch.retain_releases();
    assert_eq!(dropped.events, 1);
    assert_eq!(
        batch.events.len(),
        2,
        "touch lifts must survive stall: {:?}",
        batch.events
    );
}

#[test]
fn update_overflow_preserves_hold_positions_false_and_handoff_finish() {
    let (sink, gate) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    let (front_sink, fg) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    *fg.0.lock().unwrap() = true;
    let worker_sink = sink.clone();

    let (done_tx, done_rx) = mpsc::channel();
    let mut injector = Injector::new_control_with(
        "display-1",
        "disabled",
        &Config::default(),
        Default::default(),
        || true,
        move || Ok(Box::new(SharedSink(front_sink))),
        move || Ok(Box::new(SharedSink(worker_sink))),
        single_display,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
        move |events, _, _| {
            let _ = done_tx.send(events.len());
        },
    )
    .expect("injector");

    // Stall the worker on an initial move.
    injector.apply_all(&[Event::Relative { x: 1, y: 0 }]);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !sink.first_entered.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }

    // Toggle hold_positions(true) -> hold_positions(false), then flood >256 stream-size updates.
    injector.hold_positions(true);
    injector.hold_positions(false);
    for step in 0..270u32 {
        injector.set_stream_size(1920 + (step % 2) * 2, 1080);
    }

    // Also verify a handoff release still runs cleanly after 270 state updates.
    let (sink_b, gate_b) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    *gate_b.0.lock().unwrap() = true;
    let (front_b, fg_b) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    *fg_b.0.lock().unwrap() = true;
    let worker_b = sink_b.clone();
    let b_done = Arc::new(AtomicUsize::new(0));
    let b_done_cb = b_done.clone();
    let mut peer_b = Injector::new_control_with(
        "display-1",
        "disabled",
        &Config::default(),
        Default::default(),
        || true,
        move || Ok(Box::new(SharedSink(front_b))),
        move || Ok(Box::new(SharedSink(worker_b))),
        single_display,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
        move |_, _, _| {
            b_done_cb.fetch_add(1, Ordering::AcqRel);
        },
    )
    .expect("peer_b");

    injector.release_for_handoff(false);
    peer_b.apply_all(&[Event::MouseButton {
        button: 3,
        down: true,
    }]);

    // Unblock worker A; Peer B must wake well under the 100 ms handoff timeout.
    let unblocked = Instant::now();
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while b_done.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        unblocked.elapsed() < Duration::from_millis(80),
        "handoff release must not be dropped on state update overflow: {:?}",
        unblocked.elapsed()
    );

    // Wait briefly for display lookup on worker A to settle, then verify absolute click works
    // (worker must NOT be stuck in resizing=true).
    std::thread::sleep(Duration::from_millis(30));
    injector.apply_all(&[
        Event::Absolute {
            x: 960,
            y: 540,
            width: 1920,
            height: 1080,
        },
        Event::MouseButton {
            button: 1,
            down: true,
        },
    ]);
    let wait_click = Instant::now();
    while !sink.events().iter().any(|e| {
        matches!(
            e,
            PostedEvent::MouseButton {
                button: 0,
                down: true,
                ..
            }
        )
    }) {
        assert!(
            wait_click.elapsed() < Duration::from_secs(2),
            "worker stuck in resizing=true after update overflow; events={:?}",
            sink.events()
        );
        let _ = done_rx.recv_timeout(Duration::from_millis(20));
    }
}

#[test]
fn text_queue_bounded_while_worker_makes_slow_progress() {
    let queue = queue::Queue::default();
    let now = Instant::now();
    for i in 0..2_000 {
        assert!(queue.push(Work::Input(Input {
            events: vec![Event::Text("abcdefghij".into())],
            received: Some(now),
            queued: now,
            token: 0,
        })));
        if i % 20 == 0 {
            let _ = queue.next(Some(now));
        }
    }
    let (_, dropped) = queue.refresh(false);
    assert!(
        dropped.characters > 0,
        "20,000 queued text characters must hit hard text cap and account drops"
    );
}

#[test]
fn new_control_fails_synchronously_when_worker_sink_open_fails() {
    let (front_sink, fg) = SlowSink::new((0.0, 0.0), Duration::ZERO);
    *fg.0.lock().unwrap() = true;
    let opened = Injector::new_control_with(
        "display-1",
        "disabled",
        &Config::default(),
        Default::default(),
        || true,
        move || Ok(Box::new(SharedSink(front_sink))),
        || anyhow::bail!("worker sink unavailable"),
        single_display,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
        |_, _, _| {},
    );
    assert!(
        opened.is_err(),
        "new_control must fail synchronously when the worker sink cannot open"
    );
}

#[test]
fn external_input_gate_refuses_queued_presses_text_and_moves_but_allows_releases() {
    let (sink, gate) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    let (front_sink, fg) = SlowSink::new((100.0, 100.0), Duration::ZERO);
    *fg.0.lock().unwrap() = true;
    let worker_sink = sink.clone();

    let (done_tx, done_rx) = mpsc::channel();
    let mut injector = Injector::new_control_with(
        "display-1",
        "disabled",
        &Config::default(),
        Default::default(),
        || true,
        move || Ok(Box::new(SharedSink(front_sink))),
        move || Ok(Box::new(SharedSink(worker_sink))),
        single_display,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
        move |events, _, _| {
            let _ = done_tx.send(events.len());
        },
    )
    .expect("injector");

    let session_gate = InputGate::new();
    injector.set_input_gate(session_gate.clone());

    // First batch holds left button down and stalls inside `sink.post`.
    injector.apply_all(&[Event::MouseButton {
        button: 1,
        down: true,
    }]);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !sink.first_entered.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }

    // Queue a second batch containing a move, text, key press, AND the release of button 1.
    injector.apply_all(&[
        Event::Relative { x: 20, y: 0 },
        Event::Text("hi".into()),
        Event::Keyboard {
            key: 0x41,
            down: true,
            flags: 0,
            modifiers: 0,
        },
        Event::MouseButton {
            button: 1,
            down: false,
        },
    ]);

    // Trip the session gate directly (simulating kick/revoke/expiry/Leave/stop before
    // the control loop ever wakes up).
    session_gate.stop();

    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut batches = 0;
    while batches < 2 && Instant::now() < deadline {
        if done_rx.recv_timeout(Duration::from_millis(50)).is_ok() {
            batches += 1;
        }
    }

    let events = sink.events();
    assert!(
        !events.iter().any(|e| matches!(
            e,
            PostedEvent::MouseMove { .. }
                | PostedEvent::Unicode { down: true, .. }
                | PostedEvent::Key { down: true, .. }
        )),
        "stopped gate must refuse queued moves, text, and key presses: {events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            PostedEvent::MouseButton {
                button: 0,
                down: false,
                ..
            }
        )),
        "releases must still pass after revocation so held buttons never stick: {events:?}"
    );
}

#[test]
fn idle_handover_median_stays_well_below_one_millisecond() {
    let (sink, gate) = SlowSink::new((500.0, 500.0), Duration::ZERO);
    *gate.0.lock().unwrap() = true;
    let (front_sink, fg) = SlowSink::new((500.0, 500.0), Duration::ZERO);
    *fg.0.lock().unwrap() = true;
    let worker_sink = sink.clone();

    let (done_tx, done_rx) = mpsc::channel();
    let mut injector = Injector::new_control_with(
        "display-1",
        "disabled",
        &Config::default(),
        Default::default(),
        || true,
        move || Ok(Box::new(SharedSink(front_sink))),
        move || Ok(Box::new(SharedSink(worker_sink))),
        single_display,
        Duration::from_millis(500),
        Instant::now,
        Duration::ZERO,
        move |_, received, injected| {
            if let Some(sent) = received {
                let _ = done_tx.send(injected.saturating_duration_since(sent));
            }
        },
    )
    .expect("injector");

    // Warm up the worker thread before measuring.
    injector.begin_input_pass(Some(Instant::now()));
    injector.apply_all(&[Event::Relative { x: 1, y: 0 }]);
    let _ = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    const SAMPLES: usize = 200;
    let mut worker_us = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        std::thread::sleep(Duration::from_millis(2));
        let sent = Instant::now();
        injector.begin_input_pass(Some(sent));
        assert!(
            injector
                .apply_all(&[Event::Relative { x: 1, y: 0 }])
                .is_empty()
        );
        let latency = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        worker_us.push(latency.as_secs_f64() * 1e6);
    }
    worker_us.sort_by(f64::total_cmp);
    let p50 = worker_us[SAMPLES / 2];
    let p95 = worker_us[(SAMPLES * 95) / 100];
    let p99 = worker_us[(SAMPLES * 99) / 100];
    let max = *worker_us.last().unwrap();
    eprintln!("idle_handover_us: p50={p50:.1} p95={p95:.1} p99={p99:.1} max={max:.1}");
    assert!(
        p50 < 1000.0,
        "idle hand-over median must stay far below 1 ms: p50={p50:.1}us p95={p95:.1}us p99={p99:.1}us"
    );
}

#[test]
fn a_reconnect_in_the_same_session_still_types() {
    let session_gate = InputGate::new();
    let connect = || {
        let (sink, _open) = SlowSink::new((100.0, 100.0), Duration::ZERO);
        *_open.0.lock().unwrap() = true;
        let (front_sink, front_open) = SlowSink::new((100.0, 100.0), Duration::ZERO);
        *front_open.0.lock().unwrap() = true;
        let worker_sink = sink.clone();
        let mut injector = Injector::new_control_with(
            "display-1",
            "disabled",
            &Config::default(),
            Default::default(),
            || true,
            move || Ok(Box::new(SharedSink(front_sink))),
            move || Ok(Box::new(SharedSink(worker_sink))),
            single_display,
            Duration::from_millis(500),
            Instant::now,
            Duration::ZERO,
            |_, _, _| {},
        )
        .expect("injector");
        injector.set_input_gate(session_gate.clone());
        (injector, sink)
    };
    let types = |injector: &mut Injector, sink: &SlowSink| {
        injector.apply_all(&[Event::Text("a".into())]);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if sink
                .events()
                .iter()
                .any(|e| matches!(e, PostedEvent::Unicode { down: true, .. }))
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    };

    // The new connection is there before the old one is let go, and another one comes after it.
    let (old, _) = connect();
    let (mut new, new_sink) = connect();
    drop(old);
    assert!(
        types(&mut new, &new_sink),
        "the second connection is mute: {:?}",
        new_sink.events()
    );
    drop(new);
    let (mut third, third_sink) = connect();
    assert!(
        types(&mut third, &third_sink),
        "the third connection is mute"
    );

    session_gate.stop();
    let (mut kicked, kicked_sink) = connect();
    kicked.apply_all(&[Event::Text("b".into())]);
    std::thread::sleep(Duration::from_millis(100));
    assert!(kicked_sink.events().is_empty(), "an ended session typed");
}
