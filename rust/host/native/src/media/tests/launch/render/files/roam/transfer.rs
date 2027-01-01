//! Run alone on the shaped loopback. Compare each direction to media alone.
use super::*;

/// A bidirectional 20 Mbit/s path with a 60 ms round trip and MTU 1280.
/// Exercise both a cold start and an in-progress transfer with queued data.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "isolated shaped loopback with two addresses, run alone"]
async fn native_stream_roam_with_upload() {
    assert_eq!(std::env::var("RUBYLIGHT_LINE_MBPS").as_deref(), Ok("20"));
    let mut passed = true;
    let mut baseline = [0; 2];
    for (mode, moving) in [
        ("idle", true),
        ("upload", true),
        ("download", true),
        ("upload", false),
        ("download", false),
    ] {
        let fixture = Fixture::new();
        let size = if moving { 500_000_000 } else { 12_000_000 };
        let run = start(&fixture, size, Output::default()).await;
        let old = run.started.playback.play.answer().attachment;
        let media = run.host.service.pipeline.clone().unwrap();
        let mut poll = media.recorded_input(&fixture.host);
        let (driver, send) = run.keyboard();
        if !moving {
            run.signal(2);
            run.moving(false).await;
        }
        let bytes = Arc::new(AtomicUsize::new(0));
        let worker = match mode {
            "upload" => Some(run.upload(size)),
            "download" => {
                let mut sink = Count(bytes.clone());
                let pc = run.client.clone();
                Some(tokio::task::spawn_blocking(move || {
                    assert_eq!(
                        pc.download_file(
                            "x",
                            size,
                            &mut sink,
                            &mut |_, _| {},
                            &TransferCancel::new()
                        )
                        .unwrap(),
                        size
                    );
                }))
            }
            _ => None,
        };
        let read = || run.uploaded.load(Ordering::Acquire) + bytes.load(Ordering::Relaxed);
        if moving && let Some(worker) = &worker {
            until("fast transfer", Duration::from_secs(120), || {
                poll();
                assert!(!worker.is_finished(), "early finish at {} bytes", read());
                read() >= 470_000_000
            })
            .await;
        }
        run.retain_last_callback();
        let start = Instant::now();
        let mut n = read();
        eprintln!("mode={mode} moving={moving} start after {n} bytes");
        if moving {
            run.signal(2);
        }
        let mut recovered = false;
        let mut input_ok = true;
        for i in 0..8 {
            send.send(i % 2 == 0).unwrap();
            driver.waker().unpark();
            let sent = Instant::now();
            let mut applied = None;
            while start.elapsed() < Duration::from_millis(500 * (i + 1)) {
                poll();
                if applied.is_none() && run.edges().len() > i as usize {
                    applied = Some(sent.elapsed().as_millis());
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let now = read();
            let rate = (now - n) as f64 * 16e-6;
            n = now;
            eprintln!(
                "{mode} moving={moving} t={} ms file={rate:.3} Mbit/s input_ms={applied:?}",
                (i + 1) * 500
            );
            // About 33 ms one way, allowing one poll of the input recorder.
            input_ok &= applied.is_some_and(|ms| ms <= 35);
            // The first sample after migration includes the old flight.
            if (1..6).contains(&i) && rate >= 14.0 {
                recovered = true;
            }
        }
        let gaps = run.gaps(mode);
        if mode == "idle" {
            baseline = gaps;
        }
        // The quiet link adds 30 ms to each direction. The initial
        // change can itself cost 41.7 ms picture and 70.7 ms sound.
        // Leave one recorder tick over that or the measured baseline.
        let media_ok = gaps[0] <= baseline[0].max(41_700) + 2_000
            && gaps[1] <= baseline[1].max(70_700) + 2_000;
        eprintln!("input_ok={input_ok} media_ok={media_ok} recovered={recovered}");
        passed &= input_ok && media_ok;
        poll();
        assert_eq!(run.started.playback.play.answer().attachment, old);
        assert!(run.link.live());
        assert_eq!(
            run.edges(),
            [true, false, true, false, true, false, true, false]
        );
        if let Some(worker) = worker {
            if !recovered {
                passed = false;
            }
            if !worker.is_finished() {
                run.signal(1);
            }
            until("complete response", Duration::from_secs(90), || {
                poll();
                worker.is_finished()
            })
            .await;
            worker.await.unwrap();
            assert_eq!(read(), size as usize);
        }
        drop(driver);
        run.stop().await;
    }
    assert!(
        passed,
        "throughput, media gap or key timing exceeded the shaped link limits"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn bulk_failed_move_releases_the_paused_upload() {
    const SIZE: u64 = 16_000_000;
    let f = Fixture::new();
    let mut line = Line::default();
    let run = start_on(&f, SIZE, Output::default(), |addr| line.listen(addr)).await;
    let cancel = Arc::new(TransferCancel::new());
    let upload = run.client.clone();
    let stop = cancel.clone();
    let mut work = tokio::task::spawn_blocking(move || {
        upload
            .upload_file("a", &mut std::io::repeat(37), SIZE, &mut |_, _| {}, &stop)
            .is_err()
    });
    until("upload started", WAIT, || {
        run.uploaded.load(Ordering::Acquire) > 0
    })
    .await;
    line.generation.store(usize::MAX, Ordering::Release);
    // Drain media already on the way. A packet heard after the check
    // starts intentionally restores the old route instead of retiring it.
    tokio::time::sleep(Duration::from_millis(100)).await;
    run.signal(2);
    // Measure from the failed check itself, including if RESUME cannot
    // get through. A working old route is allowed to keep its upload.
    until("route check failed", Duration::from_secs(5), || {
        run.out.failed_move.get().is_some()
    })
    .await;
    let failed = *run.out.failed_move.get().unwrap();
    let result = tokio::time::timeout_at((failed + Duration::from_secs(2)).into(), &mut work).await;
    cancel.cancel();
    line.generation.store(0, Ordering::Release);
    assert!(
        matches!(result, Ok(Ok(true))),
        "upload still waiting on the abandoned path"
    );
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn bulk_play_after_a_move_opens_on_the_proven_ip_then_reports_view_revocation() {
    use nightjar_engine::session::error::NativeFailure;
    let f = Fixture::new();
    let run = start(&f, 1, Output::default()).await;
    run.signal(2);
    run.moving(false).await;
    // Open a first child on the proven second address, on its own port.
    run.upload(1).await.unwrap();
    f.host.paired.write().unwrap().clients[0].perm &= !butterpollo_stream::device_access::VIEW;
    until("view revoked after move", WAIT, || {
        run.out.terminated.get().is_some()
    })
    .await;
    assert_eq!(
        run.out.terminated.get().copied(),
        Some(NativeFailure::Revoked as i32)
    );
    run.stop().await;
}
