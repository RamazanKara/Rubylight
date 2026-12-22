use super::*;
use crate::state::test_support::Fixture;
use butterpollo_media_policy::rtsp::Negotiated;
use butterpollo_session::session_history::REASON_ENDED;
use serde_json::json;

const PERM: u32 = 0x071f1f00;
const DAY: u64 = 24 * 60 * 60;

/// A device that asks for 80 Mbps.
struct Tv {
    f: Fixture,
    client: Client,
}

impl Tv {
    fn new() -> Self {
        let f = Fixture::new();
        let client = f.client(PERM);
        Self { f, client }
    }

    /// Half an hour that ended `days_ago`, with `lost` seconds of lost pictures.
    fn stream(&self, days_ago: u64, lost: Option<u32>) {
        self.stream_of(days_ago, lost, 0);
    }

    /// [`Self::stream`] of an app with these `moonlight_features`.
    fn stream_of(&self, days_ago: u64, lost: Option<u32>, moonlight_features: u32) {
        let h = &self.f.host;
        let client = clients(h)
            .into_iter()
            .find(|client| client.uuid == self.client.uuid)
            .unwrap();
        let config = Negotiated {
            configured_bitrate_kbps: 80_000,
            moonlight_features,
            ..Negotiated::default()
        };
        let session = Session::new(self.f.launch(client, Role::Stream), config);
        for second in 0..lost.unwrap_or(0) {
            h.stream_tips
                .sample(&session.launch.id, u64::from(second) + 1);
        }
        let ended = (now() - days_ago * DAY) * 1000;
        let entry = Entry {
            id: session.launch.id.clone(),
            device: self.client.uuid.clone(),
            device_name: self.client.name.clone(),
            role: "stream".into(),
            transport: "moonlight".into(),
            codec: "hevc".into(),
            width: 3840,
            height: 2160,
            fps: 60,
            bitrate_kbps: 40_000,
            requested_bitrate_kbps: 40_000,
            loss_percent: lost.map(|_| 0.4),
            end_reason: REASON_ENDED.into(),
            ended_unix_ms: ended,
            duration_ms: 1_800_000,
            ..Default::default()
        };
        super::ended(h, &session, &entry);
        h.stream_tips.flush();
    }

    /// The tip after four evenings that lost pictures.
    fn tip(&self) -> Tip {
        self.tip_since(0)
    }

    /// [`Self::tip`], with the last of the evenings `days_ago`.
    fn tip_since(&self, days_ago: u64) -> Tip {
        for evening in (0..4).rev() {
            self.stream(days_ago + evening, Some(90));
        }
        view(&self.f.host).tip.unwrap()
    }

    /// Moves the answer five days back: four evenings judge a change, and none is in the future.
    fn answered_five_days_ago(&self) {
        let mut tips = lock(&self.f.host.stream_tips.tips);
        let mut saved = serde_json::to_value(&*tips).unwrap();
        saved["book"]["trial"]["started"] = json!(now() - 5 * DAY);
        *tips = Tips::parse(&serde_json::to_vec(&saved).unwrap());
    }

    fn set(&self, limit: Value) {
        let mut paired = self.f.host.paired.write().unwrap();
        device_overrides::set_client_config_override(&mut paired.clients[0], SETTING, limit)
            .unwrap();
    }

    fn overrides(&self) -> Option<Value> {
        clients(&self.f.host)[0]
            .extra
            .get("config_overrides")
            .cloned()
    }

    fn file(&self) -> PathBuf {
        self.f.host.directory.join(FILE)
    }
}

#[test]
fn a_tip_is_applied_to_the_one_device_and_undone_to_nothing() {
    let tv = Tv::new();
    let h = &tv.f.host;
    assert_eq!(view(h), View::default());
    let tip = tv.tip();
    assert_eq!((tip.from_kbps, tip.to_kbps), (80_000, 55_000));
    assert_eq!((tip.now.troubled, tip.now.streams), (4, 4));
    assert_eq!(tip.device, "Parity device");
    assert!(!tip.missed);

    let after = answer(h, &tip.id, Answer::Accept).unwrap();
    assert_eq!(after.tip, None);
    assert_eq!(after.applied.unwrap().kbps, 55_000);
    assert_eq!(tv.overrides(), Some(json!({"max_bitrate": 55_000})));
    let saved = std::fs::read_to_string(&h.paired_path).unwrap();
    assert!(saved.contains("55000"), "saved, not only in memory");
    // The answer survives a restart of the host.
    let tips = Tips::parse(&std::fs::read(tv.file()).unwrap());
    assert_eq!(tips.applied.unwrap().previous, None);

    assert_eq!(undo(h).unwrap(), View::default());
    assert_eq!(tv.overrides(), None, "as if it had never been there");
    assert!(undo(h).is_err());
}

#[test]
fn ok_puts_the_card_away_and_leaves_the_change_and_its_check() {
    let tv = Tv::new();
    let h = &tv.f.host;
    assert_eq!(done(h).unwrap(), View::default(), "nothing to put away");
    let tip = tv.tip_since(6);
    assert!(
        answer(h, &tip.id, Answer::Accept)
            .unwrap()
            .applied
            .is_some()
    );
    let limit = tv.overrides();
    assert_eq!(done(h).unwrap(), View::default());
    assert_eq!(view(h), View::default());
    let saved = Tips::parse(&std::fs::read(tv.file()).unwrap());
    assert!(saved.applied.is_some_and(|applied| applied.seen));
    assert_eq!(tv.overrides(), limit);
    // It did not help: the way back is still offered.
    tv.answered_five_days_ago();
    for evening in (0..4).rev() {
        tv.stream(evening, Some(90));
    }
    assert!(view(h).tip.is_some_and(|tip| tip.missed));
}

#[test]
fn undo_brings_back_exactly_the_limit_before() {
    for before in [json!("90000"), json!(90_000)] {
        let tv = Tv::new();
        tv.set(before.clone());
        let tip = tv.tip();
        answer(&tv.f.host, &tip.id, Answer::Accept).unwrap();
        assert_eq!(tv.overrides(), Some(json!({"max_bitrate": 55_000})));
        undo(&tv.f.host).unwrap();
        assert_eq!(tv.overrides(), Some(json!({"max_bitrate": before})));
    }
}

#[test]
fn undo_refuses_after_a_newer_change_and_leaves_it() {
    let tv = Tv::new();
    let h = &tv.f.host;
    let tip = tv.tip();
    answer(h, &tip.id, Answer::Accept).unwrap();
    tv.set(json!(70_000));
    let refused = undo(h).unwrap_err();
    assert_eq!(refused.to_string(), CHANGED);
    assert_eq!(tv.overrides(), Some(json!({"max_bitrate": 70_000})));
    assert_eq!(view(h), View::default());
}

#[test]
fn a_change_that_did_not_help_offers_the_way_back() {
    let tv = Tv::new();
    let h = &tv.f.host;
    let tip = tv.tip_since(6);
    answer(h, &tip.id, Answer::Accept).unwrap();
    tv.answered_five_days_ago();
    for days_ago in (0..4).rev() {
        tv.stream(days_ago, Some(120));
    }
    let back = view(h).tip.unwrap();
    assert!(back.missed);
    assert_eq!((back.from_kbps, back.to_kbps), (55_000, 80_000));
    assert_eq!(
        answer(h, &back.id, Answer::Accept).unwrap(),
        View::default()
    );
    assert_eq!(tv.overrides(), None);
}

#[test]
fn an_app_that_announced_its_reports_and_sent_none_lost_nothing() {
    for (features, still_checking) in [(FEC_STATUS_FEATURE, false), (0, true)] {
        let tv = Tv::new();
        let tip = tv.tip_since(6);
        answer(&tv.f.host, &tip.id, Answer::Accept).unwrap();
        tv.answered_five_days_ago();
        for days_ago in (0..4).rev() {
            tv.stream_of(days_ago, None, features);
        }
        let tips = lock(&tv.f.host.stream_tips.tips);
        assert_eq!(tips.book.checking().is_some(), still_checking, "{features}");
        // The limit helped and stays.
        assert_eq!(tv.overrides(), Some(json!({"max_bitrate": 55_000})));
    }
}

#[test]
fn no_thanks_changes_no_setting() {
    let tv = Tv::new();
    let tip = tv.tip();
    assert_eq!(
        answer(&tv.f.host, &tip.id, Answer::Dismiss).unwrap(),
        View::default()
    );
    assert_eq!(tv.overrides(), None);
    assert!(answer(&tv.f.host, &tip.id, Answer::Accept).is_err());
    assert_eq!(tv.overrides(), None);
}

#[test]
fn a_device_that_cannot_be_saved_leaves_nothing_half_done() {
    let tv = Tv::new();
    let tip = tv.tip();
    let before = std::fs::read(tv.file()).unwrap();
    // A folder in the file's place refuses the write.
    let paired = &tv.f.host.paired_path;
    std::fs::remove_file(paired).unwrap();
    std::fs::create_dir_all(paired.join("child")).unwrap();
    assert!(answer(&tv.f.host, &tip.id, Answer::Accept).is_err());
    assert_eq!(tv.overrides(), None);
    assert_eq!(std::fs::read(tv.file()).unwrap(), before);
    assert_eq!(view(&tv.f.host).tip.unwrap().id, tip.id, "still on offer");
}

#[test]
fn nothing_shows_while_a_device_streams() {
    let tv = Tv::new();
    let tip = tv.tip();
    let live = tv.f.session(tv.client.clone(), Role::Stream);
    assert_eq!(view(&tv.f.host), View::default());
    tv.f.host
        .sessions
        .lock()
        .unwrap()
        .active
        .remove(&live.launch.id);
    assert_eq!(view(&tv.f.host).tip.unwrap().id, tip.id);
}

#[test]
fn a_device_whose_app_gives_tips_is_left_alone() {
    let tv = Tv::new();
    let h = &tv.f.host;
    let agent = |name: &str| {
        lock(&h.client_agents).insert(tv.client.uuid.clone(), name.into());
    };
    agent("Moonlight/6.1");
    let tip = tv.tip();
    // The owner installs a Nightjar that gives tips itself: silent at once.
    agent("Nightjar");
    assert_eq!(view(h), View::default());
    assert!(answer(h, &tip.id, Answer::Accept).is_err());
    let records = lock(&h.stream_tips.tips).book.records().len();
    tv.stream(0, Some(90));
    assert_eq!(lock(&h.stream_tips.tips).book.records().len(), records);
}

#[test]
fn a_game_with_its_own_bitrate_says_nothing_about_the_device() {
    let tv = Tv::new();
    tv.f.host.apps.write().unwrap()[0].extra.insert(
        device_overrides::CONFIG.into(),
        json!({"max_bitrate": 100_000}),
    );
    for days_ago in (0..4).rev() {
        tv.stream(days_ago, Some(90));
    }
    assert_eq!(view(&tv.f.host), View::default());
}

#[test]
fn a_setting_changed_by_hand_silences_the_tip_until_a_stream_ran_with_it() {
    let tv = Tv::new();
    tv.tip();
    tv.set(json!(40_000));
    assert_eq!(view(&tv.f.host), View::default());
}

#[test]
fn turning_the_tips_off_deletes_them() {
    let tv = Tv::new();
    let h = &tv.f.host;
    tv.tip();
    assert!(tv.file().exists());
    h.config
        .write()
        .unwrap()
        .values
        .insert("stream_tips".into(), "false".into());
    settings_saved(h);
    assert!(!tv.file().exists());
    tv.stream(0, Some(90));
    assert_eq!(view(h), View::default());
    assert!(!tv.file().exists());
}

#[test]
fn the_housekeeping_tick_counts_seconds_with_lost_pictures() {
    let tips = StreamTips::load(&std::env::temp_dir().join("no-such-profile"), true);
    for total in [0, 0, 3, 3, 4, 4] {
        tips.sample("a", total);
    }
    // Three pictures lost in one second are one such second.
    assert_eq!(lock(&tips.lost)["a"], (4, 2));
}
