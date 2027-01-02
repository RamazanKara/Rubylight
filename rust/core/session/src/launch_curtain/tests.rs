//! The curtain's way down, the stuck-curtain paths first.
use super::*;

fn at(seconds: f32) -> Look {
    Look {
        elapsed: Duration::from_secs_f32(seconds),
        app_running: true,
        now_unix_ms: 1_000 + (seconds * 1000.0) as u64,
        ..Default::default()
    }
}

fn notice(kind: LauncherKind) -> LauncherNotice {
    LauncherNotice {
        launcher: "steam".into(),
        kind,
        window_title: "Steam Guard - Computer Authorization Required".into(),
        since_unix_ms: 777,
    }
}

#[test]
fn launch_curtain_times_out_in_every_phase_with_a_reason() {
    let stuck = [
        Look::default(),
        Look {
            game_up: true,
            ..Default::default()
        },
        Look {
            window: GameWindow::BehindOther,
            ..Default::default()
        },
        Look {
            window: GameWindow::Minimized,
            ..Default::default()
        },
        Look {
            launcher: Some(notice(LauncherKind::Update)),
            ..Default::default()
        },
        Look {
            secure_desktop: true,
            ..Default::default()
        },
    ];
    for look in stuck {
        let mut curtain = Curtain::new(false);
        let mut t = 0.0;
        while t < 44.9 {
            curtain.look(&at(t).with(&look));
            assert!(curtain.active(), "{look:?} lifted at {t}");
            t += 0.25;
        }
        assert!(curtain.look(&at(45.0).with(&look)), "{look:?}");
        assert_eq!(curtain.state().phase, Phase::TimedOut, "{look:?}");
        assert_eq!(curtain.state().reason, REASON_TIMED_OUT);
        assert!(!curtain.active());
        assert!(!curtain.state().has(flags::DISMISSIBLE));
        // Lifted for good: nothing brings it back.
        assert!(!curtain.look(&at(46.0)));
        assert!(!curtain.dismiss(Duration::from_secs(47)));
        assert_eq!(curtain.state().phase, Phase::TimedOut);
    }
}

impl Look {
    /// `self`'s time with what `other` saw.
    fn with(&self, other: &Look) -> Look {
        Look {
            elapsed: self.elapsed,
            now_unix_ms: self.now_unix_ms,
            app_running: self.app_running,
            ..other.clone()
        }
    }
}

#[test]
fn launch_curtain_fails_when_the_app_ends() {
    let mut curtain = Curtain::new(false);
    assert!(curtain.look(&Look {
        app_running: false,
        ..at(3.0)
    }));
    assert_eq!(curtain.state().phase, Phase::Failed);
    assert_eq!(curtain.state().reason, REASON_APP_ENDED);
    assert!(!curtain.active());
}

#[test]
fn launch_curtain_lifts_when_the_device_dismisses_it() {
    let mut curtain = Curtain::new(false);
    curtain.look(&Look {
        launcher: Some(notice(LauncherKind::SignIn)),
        ..at(1.0)
    });
    let before = curtain.state().sequence;
    assert!(curtain.dismiss(Duration::from_secs(2)));
    assert_eq!(curtain.state().phase, Phase::Dismissed);
    assert!(curtain.state().sequence > before);
    assert!(!curtain.active());
    assert!(!curtain.dismiss(Duration::from_secs(3)), "once");
}

#[test]
fn launch_curtain_lifts_after_two_looks_with_the_game_in_front() {
    let mut curtain = Curtain::new(false);
    assert_eq!(curtain.state().phase, Phase::StartingApp);
    assert!(curtain.look(&Look {
        game_up: true,
        ..at(1.0)
    }));
    assert_eq!(curtain.state().phase, Phase::WaitingWindow);
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::BehindClient,
        ..at(2.0)
    }));
    assert_eq!(curtain.state().phase, Phase::FocusingWindow);
    assert!(curtain.state().has(flags::FIRST_FRAME_SEEN));
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        ..at(2.25)
    });
    assert!(curtain.active(), "one look in front is not enough");
    // A launcher taking the front again starts the count over.
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::BehindClient,
        ..at(2.5)
    });
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        ..at(2.75)
    });
    assert!(curtain.active());
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        ..at(3.0)
    }));
    assert_eq!(curtain.state().phase, Phase::Ready);
    assert!(!curtain.active());
    assert!(!curtain.state().has(flags::DISMISSIBLE));
    assert!(curtain.state().has(flags::FIRST_FRAME_SEEN));
}

#[test]
fn launch_curtain_bypass_is_lifted_from_the_start() {
    let curtain = Curtain::new(true);
    assert_eq!(curtain.state().phase, Phase::Ready);
    assert!(curtain.state().has(flags::DESKTOP_OR_LAUNCHER));
    assert!(!curtain.active());
    assert_eq!(curtain.state().sequence, 1);
}

#[test]
fn launch_curtain_launcher_prompt_asks_for_the_player_and_clears() {
    let mut curtain = Curtain::new(false);
    assert!(curtain.look(&Look {
        launcher: Some(notice(LauncherKind::SignIn)),
        ..at(4.0)
    }));
    let state = curtain.state().clone();
    assert_eq!(state.phase, Phase::AttentionNeeded);
    assert_eq!(state.prompt, PromptKind::SignIn);
    assert_eq!(state.launcher, "steam");
    assert!(state.has(flags::DISMISSIBLE));
    let owner = curtain.snapshot(3, true);
    assert_eq!(owner.phase, CurtainPhase::AttentionNeeded);
    assert!(owner.dismissible);
    let prompt = owner.prompt.unwrap();
    assert_eq!(prompt.kind, LauncherKind::SignIn);
    assert_eq!(prompt.since_unix_ms, 777);
    assert_eq!(prompt.window_title, state.title);
    let guest = curtain.snapshot(3, false);
    assert!(!guest.dismissible);
    assert_eq!(guest.prompt.unwrap().window_title, "");
    // The prompt went: back to waiting, without a prompt.
    assert!(curtain.look(&Look {
        game_up: true,
        ..at(5.0)
    }));
    assert_eq!(curtain.state().phase, Phase::WaitingWindow);
    assert_eq!(curtain.state().prompt, PromptKind::None);
    assert!(curtain.state().title.is_empty());
}

#[test]
fn launch_curtain_secure_desktop_asks_at_once_and_holds_the_lift() {
    let mut curtain = Curtain::new(false);
    assert!(curtain.look(&Look {
        secure_desktop: true,
        window: GameWindow::Front,
        ..at(0.25)
    }));
    let state = curtain.state();
    assert_eq!(state.phase, Phase::AttentionNeeded);
    assert_eq!(state.prompt, PromptKind::Uac);
    assert_eq!(state.launcher, WINDOWS);
    assert!(state.has(flags::UAC_SECURE_DESKTOP));
    curtain.look(&Look {
        secure_desktop: true,
        window: GameWindow::Front,
        ..at(0.5)
    });
    assert_eq!(curtain.state().phase, Phase::AttentionNeeded, "UAC holds");
    assert_eq!(
        curtain.snapshot(1, true).prompt.unwrap().kind,
        LauncherKind::Uac
    );
    assert_eq!(
        curtain.snapshot(1, true).prompt.unwrap().since_unix_ms,
        1_250
    );
    curtain.look(&Look {
        window: GameWindow::Front,
        ..at(0.75)
    });
    assert!(!curtain.state().has(flags::UAC_SECURE_DESKTOP));
    assert!(curtain.active());
    curtain.look(&Look {
        window: GameWindow::Front,
        ..at(1.0)
    });
    assert_eq!(curtain.state().phase, Phase::Ready);
}

#[test]
fn launch_curtain_repeats_an_unchanged_state_as_a_heartbeat() {
    let mut curtain = Curtain::new(false);
    let mut sent = vec![];
    let mut t = 0.0;
    while t < 10.0 {
        if curtain.look(&at(t)) {
            sent.push((t, curtain.state().sequence, curtain.state().elapsed_ms));
        }
        t += 0.25;
    }
    // Every two seconds, each with a newer sequence and the time since the launch.
    assert_eq!(sent.len(), 4, "{sent:?}");
    assert_eq!(sent[0].0, 2.0);
    for pair in sent.windows(2) {
        assert!(pair[1].1 > pair[0].1);
        assert!(pair[1].2 >= pair[0].2 + 2_000);
    }
    assert_eq!(curtain.state().phase, Phase::StartingApp);
}

#[test]
fn launch_curtain_clips_long_prompt_titles_for_the_wire() {
    let mut curtain = Curtain::new(false);
    curtain.look(&Look {
        launcher: Some(LauncherNotice {
            launcher: "a-launcher-with-a-very-long-identifier-indeed".into(),
            kind: LauncherKind::Prompt,
            window_title: "語".repeat(300),
            since_unix_ms: 1,
        }),
        ..at(1.0)
    });
    let wire = curtain.state().encode().expect("clipped to fit");
    assert!(rubylight_protocol::launch_curtain::CurtainState::decode(&wire).is_some());
}

#[test]
fn window_is_small_checks_coverage_against_streamed_monitor_at_85_percent() {
    let monitor = [0, 0, 1920, 1080];
    // Borderless / fullscreen covers 100% -> not small.
    assert!(!window_is_small([0, 0, 1920, 1080], monitor));
    // Maximized window with taskbar (1920x1000 = 92.6%) -> not small.
    assert!(!window_is_small([0, 0, 1920, 1000], monitor));
    // Exactly 85% coverage (1920x918) -> not small.
    assert!(!window_is_small([0, 0, 1920, 918], monitor));
    // Small splash (800x450 = 17.4%) and 720p windowed (1280x720 = 44.4%) -> small.
    assert!(window_is_small([560, 315, 1360, 765], monitor));
    assert!(window_is_small([320, 180, 1600, 900], monitor));
    // Slightly below 85% (1920x917) -> small.
    assert!(window_is_small([0, 0, 1920, 917], monitor));
    // Window completely on another monitor -> 0% intersection -> small.
    assert!(window_is_small([1920, 0, 3840, 1080], monitor));
    // Non-positive monitor rect fails open (not small).
    assert!(!window_is_small([0, 0, 800, 600], [0, 0, 0, 0]));
    // Zero-area or inverted transient window rect -> small.
    assert!(window_is_small([0, 0, 0, 0], monitor));
    assert!(window_is_small([100, 100, 50, 50], monitor));
    // Borderless / maximized window overscanning slightly past monitor edges -> not small.
    assert!(!window_is_small([-8, -8, 1928, 1088], monitor));
    // Non-zero origin monitor (secondary display at x=1920).
    assert!(!window_is_small(
        [1920, 0, 3840, 1080],
        [1920, 0, 3840, 1080]
    ));
    assert!(window_is_small(
        [2200, 200, 3000, 700],
        [1920, 0, 3840, 1080]
    ));
}

#[test]
fn launch_curtain_holds_for_small_splash_until_fullscreen_transition() {
    let mut curtain = Curtain::new(false);
    // Small splash takes foreground from t=1.0s to t=3.5s: curtain holds.
    let mut t = 1.0;
    while t <= 3.5 {
        curtain.look(&Look {
            game_up: true,
            window: GameWindow::Front,
            small_foreground: true,
            ..at(t)
        });
        assert!(curtain.active(), "splash lifted curtain early at {t}s");
        assert_eq!(curtain.state().phase, Phase::WaitingWindow);
        assert!(curtain.state().has(flags::FIRST_FRAME_SEEN));
        t += 0.25;
    }
    // Game transitions to fullscreen at t=3.75s: needs READY_LOOKS (2) looks to lift.
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: false,
        ..at(3.75)
    });
    assert!(curtain.active(), "first fullscreen look confirms paint");
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: false,
        ..at(4.0)
    }));
    assert_eq!(curtain.state().phase, Phase::Ready);
    assert!(!curtain.active());
}

#[test]
fn launch_curtain_lifts_windowed_game_after_settle_grace_expires() {
    let mut curtain = Curtain::new(false);
    let start = 2.0;
    let grace = SETTLE_GRACE.as_secs_f32();
    // Hold throughout the bounded settle grace while the window remains small.
    let mut t = start;
    while t < start + grace - 0.01 {
        curtain.look(&Look {
            game_up: true,
            window: GameWindow::Front,
            small_foreground: true,
            ..at(t)
        });
        assert!(curtain.active(), "lifted before settle grace at {t}s");
        t += 0.25;
    }
    // Once settle grace expires, READY_LOOKS lifts cleanly for a windowed game.
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(start + grace)
    });
    assert!(curtain.active());
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(start + grace + 0.25)
    }));
    assert_eq!(curtain.state().phase, Phase::Ready);
    assert!(!curtain.active());
}

#[test]
fn launch_curtain_honors_attention_needed_dismissed_and_timeout_during_settle_grace() {
    // 1. AttentionNeeded (launcher prompt and UAC) interrupts settle grace immediately.
    let mut curtain = Curtain::new(false);
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(1.0)
    });
    assert_eq!(curtain.state().phase, Phase::WaitingWindow);
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        launcher: Some(notice(LauncherKind::SignIn)),
        ..at(1.5)
    }));
    assert_eq!(curtain.state().phase, Phase::AttentionNeeded);
    assert_eq!(curtain.state().prompt, PromptKind::SignIn);
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        secure_desktop: true,
        ..at(2.0)
    }));
    assert_eq!(curtain.state().phase, Phase::AttentionNeeded);
    assert_eq!(curtain.state().prompt, PromptKind::Uac);

    // 2. Dismissed lifts immediately during settle grace.
    let mut curtain = Curtain::new(false);
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(1.0)
    });
    assert!(curtain.active());
    assert!(curtain.dismiss(Duration::from_secs(2)));
    assert_eq!(curtain.state().phase, Phase::Dismissed);
    assert!(!curtain.active());

    // 3. TIMEOUT still bounds the curtain even if settle grace starts near 45s.
    let mut curtain = Curtain::new(false);
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(43.0)
    });
    assert!(curtain.active());
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(45.0)
    }));
    assert_eq!(curtain.state().phase, Phase::TimedOut);
    assert_eq!(curtain.state().reason, REASON_TIMED_OUT);
    assert!(!curtain.active());
}

#[test]
fn launch_curtain_resets_settle_grace_after_splash_closes_to_missing() {
    let grace = SETTLE_GRACE.as_secs_f32();

    // 1. First splash closes (Missing); a second small window opens > SETTLE_GRACE later and
    // holds until fullscreen arrives instead of lifting immediately on stale small_front_since.
    let mut curtain = Curtain::new(false);
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(1.0)
    });
    assert!(curtain.active());
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Missing,
        ..at(3.0)
    });
    assert!(curtain.active());
    let second_start = 1.0 + grace + 1.0;
    let mut t = second_start;
    while t <= second_start + 3.0 {
        curtain.look(&Look {
            game_up: true,
            window: GameWindow::Front,
            small_foreground: true,
            ..at(t)
        });
        assert!(
            curtain.active(),
            "second splash lifted curtain early at {t}s"
        );
        assert_eq!(curtain.state().phase, Phase::WaitingWindow);
        t += 0.25;
    }
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: false,
        ..at(second_start + 3.25)
    });
    assert!(curtain.active(), "first fullscreen look confirms paint");
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: false,
        ..at(second_start + 3.5)
    }));
    assert_eq!(curtain.state().phase, Phase::Ready);
    assert!(!curtain.active());

    // 2. If the second small window stays windowed, it gets its own SETTLE_GRACE and then lifts.
    let mut curtain = Curtain::new(false);
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(1.0)
    });
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Missing,
        ..at(3.0)
    });
    let mut t = second_start;
    while t < second_start + grace - 0.01 {
        curtain.look(&Look {
            game_up: true,
            window: GameWindow::Front,
            small_foreground: true,
            ..at(t)
        });
        assert!(curtain.active(), "lifted before fresh grace at {t}s");
        t += 0.25;
    }
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(second_start + grace)
    });
    assert!(curtain.active());
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(second_start + grace + 0.25)
    }));
    assert_eq!(curtain.state().phase, Phase::Ready);
    assert!(!curtain.active());

    // 3. Overall TIMEOUT (45 s) still lifts even after a reset near the end of the launch window.
    let mut curtain = Curtain::new(false);
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(1.0)
    });
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Missing,
        ..at(3.0)
    });
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(35.0)
    });
    assert!(curtain.active());
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(44.75)
    });
    assert!(curtain.active());
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(45.0)
    }));
    assert_eq!(curtain.state().phase, Phase::TimedOut);
    assert_eq!(curtain.state().reason, REASON_TIMED_OUT);
    assert!(!curtain.active());
}

#[test]
fn launch_curtain_does_not_reset_settle_grace_on_brief_unfocus_while_window_stays_open() {
    let mut curtain = Curtain::new(false);
    let start = 2.0;
    let grace = SETTLE_GRACE.as_secs_f32();
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(start)
    });
    // Briefly losing foreground while the window remains present must not restart SETTLE_GRACE.
    for (t, window) in [
        (10.0, GameWindow::BehindOther),
        (10.25, GameWindow::BehindClient),
        (10.5, GameWindow::Minimized),
    ] {
        curtain.look(&Look {
            game_up: true,
            window,
            ..at(t)
        });
        assert!(curtain.active());
    }
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(start + grace - 0.25)
    });
    assert!(curtain.active());
    curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(start + grace)
    });
    assert!(curtain.active());
    assert!(curtain.look(&Look {
        game_up: true,
        window: GameWindow::Front,
        small_foreground: true,
        ..at(start + grace + 0.25)
    }));
    assert_eq!(curtain.state().phase, Phase::Ready);
    assert!(!curtain.active());
}

#[test]
fn launch_curtain_download_changes_do_not_hold_the_game_or_hide_prompts() {
    use rubylight_protocol::launch_curtain::DownloadState;
    let mut curtain = Curtain::new(false);
    let mut look = Look {
        download: Some(Download {
            state: DownloadState::Updating,
            done: 3,
            total: 10,
        }),
        ..at(0.25)
    };
    assert!(curtain.look(&look));
    assert_eq!(curtain.state().download, look.download);
    assert!(!curtain.look(&look));
    look.download.as_mut().unwrap().done = 4;
    assert!(curtain.look(&look));
    look.launcher = Some(notice(LauncherKind::Update));
    assert!(curtain.look(&look));
    assert_eq!(curtain.state().download, look.download);
    look.secure_desktop = true;
    assert!(curtain.look(&look));
    assert!(curtain.state().download.is_none());
    look.secure_desktop = false;
    look.window = GameWindow::Front;
    curtain.look(&look);
    curtain.look(&look);
    assert_eq!(curtain.state().phase, Phase::Ready);
    assert!(curtain.state().download.is_none());
}

#[test]
fn launch_curtain_locked_session_lifts_instead_of_showing_uac() {
    let mut curtain = Curtain::new(false);
    assert!(curtain.look(&Look {
        secure_desktop: true,
        session_locked: true,
        download: Some(Download {
            state: rubylight_protocol::launch_curtain::DownloadState::Updating,
            done: 0,
            total: 100,
        }),
        ..at(1.0)
    }));
    assert_eq!(curtain.state().phase, Phase::Ready);
    assert!(curtain.state().has(flags::DESKTOP_OR_LAUNCHER));
    assert!(!curtain.state().has(flags::UAC_SECURE_DESKTOP));
    assert!(!curtain.state().has(flags::DISMISSIBLE));
    assert_eq!(curtain.state().prompt, PromptKind::None);
    assert!(curtain.state().download.is_none());
    assert!(!curtain.active());
}

#[test]
fn launch_curtain_unlocked_secure_desktop_still_asks_for_uac() {
    let mut curtain = Curtain::new(false);
    assert!(curtain.look(&Look {
        secure_desktop: true,
        session_locked: false,
        ..at(1.0)
    }));
    assert_eq!(curtain.state().phase, Phase::AttentionNeeded);
    assert_eq!(curtain.state().prompt, PromptKind::Uac);
    assert!(curtain.state().has(flags::UAC_SECURE_DESKTOP));
    assert!(curtain.active());
}
