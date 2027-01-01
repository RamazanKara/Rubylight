//! Unit tests for Host Hub Sync policy (3-way merge, outbox compaction, cover diffing).

use super::*;
use rubylight_native_api::hub::{NetworkMatcher, ProfileScope};

fn profile(rev: u64, fps: u32, bitrate: u32, res_scale: Option<u8>) -> SyncProfile {
    SyncProfile {
        id: "couch".into(),
        revision: rev,
        scope: ProfileScope::Device,
        owner_device_uuid: "dev-1".into(),
        name: "Couch".into(),
        network_matcher: Some(NetworkMatcher {
            kind: "lan".into(),
            ssid: None,
        }),
        stream: StreamProfileSpec {
            width: Some(1920),
            height: Some(1080),
            fps: Some(fps),
            bitrate_kbps: Some(bitrate),
            resolution_scale_pct: res_scale,
            ..Default::default()
        },
        input_deck_id: None,
        updated_unix_ms: 100,
        updated_by_device: "dev-1".into(),
    }
}

#[test]
fn merges_disjoint_three_way_edits_and_flags_same_field_collisions() {
    let base = profile(7, 60, 40_000, Some(100));
    let mut local = profile_to_write(&base);
    local.stream.bitrate_kbps = Some(25_000);
    let remote = profile(8, 90, 40_000, Some(75));

    match merge_three_way(Some(&base), &local, &remote) {
        MergeOutcome::Merged(merged) => {
            assert_eq!(merged.stream.bitrate_kbps, Some(25_000));
            assert_eq!(merged.stream.fps, Some(90));
            assert_eq!(merged.stream.resolution_scale_pct, Some(75));
        }
        other => panic!("expected disjoint edits to merge, got {other:?}"),
    }

    // Same field changed differently -> Conflict.
    let mut collide = profile_to_write(&base);
    collide.stream.fps = Some(120);
    match merge_three_way(Some(&base), &collide, &remote) {
        MergeOutcome::Conflict(c) => {
            assert_eq!(c.server_revision, 8);
            assert_eq!(c.conflicting_fields, vec!["stream.fps"]);
        }
        other => panic!("expected conflict on fps, got {other:?}"),
    }
}

#[test]
fn compacts_outbox_puts_and_deletes_cleanly() {
    let base = profile(3, 60, 30_000, None);
    let w1 = profile_to_write(&base);
    let mut w2 = w1.clone();
    w2.name = "Updated".into();
    let compacted = compact_outbox(vec![
        OutboxOp::Put {
            id: "couch".into(),
            base_revision: 3,
            base: Some(base.clone()),
            write: w1.clone(),
            queued_unix_ms: 1,
        },
        OutboxOp::Put {
            id: "temp-new".into(),
            base_revision: 0,
            base: None,
            write: w1.clone(),
            queued_unix_ms: 2,
        },
        OutboxOp::Delete {
            id: "temp-new".into(),
            base_revision: 0,
            base: None,
            queued_unix_ms: 3,
        },
        OutboxOp::Put {
            id: "couch".into(),
            base_revision: 4,
            base: None,
            write: w2.clone(),
            queued_unix_ms: 4,
        },
    ]);
    assert_eq!(compacted.len(), 1);
    match &compacted[0] {
        OutboxOp::Put {
            id,
            base_revision,
            write,
            ..
        } => {
            assert_eq!(id, "couch");
            assert_eq!(*base_revision, 3);
            assert_eq!(write.name, "Updated");
        }
        _ => panic!("expected compacted put"),
    }
}

#[test]
fn plans_cover_fetches_only_when_etag_differs() {
    let remote = vec![
        CoverEntry {
            app_id: 1,
            etag: "sha256:aaa".into(),
            ..Default::default()
        },
        CoverEntry {
            app_id: 2,
            etag: "sha256:bbb".into(),
            ..Default::default()
        },
        CoverEntry {
            app_id: 3,
            etag: "sha256:ccc".into(),
            ..Default::default()
        },
    ];
    let local = BTreeMap::from([
        (1, "\"sha256:aaa\"".into()),
        (2, "sha256:old".into()),
        (99, "sha256:gone".into()),
    ]);
    let fetch: Vec<u32> = covers_to_fetch(&remote, &local)
        .into_iter()
        .map(|c| c.app_id)
        .collect();
    assert_eq!(fetch, vec![2, 3]);
    assert_eq!(stale_local_cover_ids(&remote, &local), vec![99]);

    let weak = BTreeMap::from([
        (1, "W/\"sha256:aaa\"".into()),
        (2, "\"sha256:bbb\"".into()),
        (3, "sha256:ccc".into()),
    ]);
    assert!(covers_to_fetch(&remote, &weak).is_empty());
}

#[test]
fn save_as_copy_keeps_remote_create_and_prunes_remote_delete() {
    // Two devices created the same profile ID offline: SaveAsCopy inserts the winning remote profile.
    let mut engine = SyncEngine::from_cached(Some(HubSnapshot::default()), Vec::new());
    let local_write = ProfileWrite {
        scope: ProfileScope::Device,
        name: "Mine".into(),
        ..Default::default()
    };
    engine.queue_put("couch".into(), local_write, 10);
    let remote = profile(1, 90, 35_000, None);
    assert!(engine.reconcile_conflict("couch", Some(&remote)).is_none());
    assert!(engine.conflict.is_some());
    engine.resolve_conflict(
        ConflictChoice::SaveAsCopy {
            new_id: "couch-1".into(),
            new_name: "Mine (copy)".into(),
        },
        20,
    );
    assert!(engine.conflict.is_none());
    let snap_ids: Vec<&str> = engine
        .snapshot
        .as_ref()
        .unwrap()
        .profiles
        .iter()
        .map(|p| p.id.as_str())
        .collect();
    assert_eq!(snap_ids, vec!["couch"]);

    // Remote deleted profile: SaveAsCopy prunes the deleted ID from snapshot and queues the copy.
    let mut snap = HubSnapshot::default();
    snap.profiles.push(profile(2, 60, 20_000, None));
    let mut del_engine = SyncEngine::from_cached(Some(snap), Vec::new());
    del_engine.queue_put(
        "couch".into(),
        profile_to_write(&profile(2, 120, 20_000, None)),
        30,
    );
    assert!(del_engine.reconcile_conflict("couch", None).is_none());
    del_engine.resolve_conflict(
        ConflictChoice::SaveAsCopy {
            new_id: "couch-2".into(),
            new_name: "Couch (copy)".into(),
        },
        40,
    );
    assert!(del_engine.snapshot.as_ref().unwrap().profiles.is_empty());

    // on_delete_succeeded clears any stale pending conflict for the deleted ID.
    del_engine.conflict = Some(ProfileConflict {
        id: "gone".into(),
        server_revision: 1,
        conflicting_fields: vec!["name".into()],
        base: None,
        local: ProfileWrite::default(),
        remote: profile(1, 60, 20_000, None),
    });
    del_engine.on_delete_succeeded("gone", 9);
    assert!(del_engine.conflict.is_none());
}

#[test]
fn a_fresh_snapshot_confirms_only_edits_that_reached_the_pc() {
    let mut engine = SyncEngine::default();
    let base = profile(5, 60, 1000, None);
    let saved = profile(6, 120, 1000, None);
    let snapshot = |profile| HubSnapshot {
        profiles: vec![profile],
        ..Default::default()
    };
    engine.apply_snapshot_200(snapshot(base.clone()), None);
    let mut write = profile_to_write(&saved);
    write.owner_device_uuid = None;
    engine.queue_put("couch".into(), write, 1);
    engine.queue_delete("other", 2);
    assert!(!engine.confirm_saved_head());
    engine.apply_snapshot_200(snapshot(profile(6, 90, 1000, None)), None);
    assert!(!engine.confirm_saved_head());
    engine.apply_snapshot_200(snapshot(saved), None);
    assert!(engine.confirm_saved_head());
    assert_eq!(engine.outbox[0].id(), "other");
    assert!(engine.confirm_saved_head());
    assert_eq!(engine.status, SyncStatus::Synced);
    assert!(engine.conflict.is_none() && engine.outbox.is_empty());
}

#[test]
fn another_devices_fps_edit_does_not_repeat_an_acknowledged_bitrate_write() {
    let base = profile(5, 60, 10_000, None);
    let mut local = profile_to_write(&base);
    local.stream.bitrate_kbps = Some(35_000);
    let saved = profile(7, 90, 35_000, None);
    let snapshot = |profile| HubSnapshot {
        profiles: vec![profile],
        ..Default::default()
    };
    let mut engine = SyncEngine::default();
    engine.apply_snapshot_200(snapshot(base), None);
    engine.queue_put("couch".into(), local, 1);
    engine.apply_snapshot_200(snapshot(saved.clone()), None);
    let mut conflict = engine.clone();
    assert!(engine.confirm_saved_head());
    assert!(conflict.reconcile_conflict("couch", Some(&saved)).is_none());
    for confirmed in [engine, conflict] {
        assert!(confirmed.outbox.is_empty() && confirmed.conflict.is_none());
        assert_eq!(confirmed.snapshot.unwrap().profiles, std::slice::from_ref(&saved));
    }
}

#[test]
fn created_profiles_need_a_full_match_after_host_normalization() {
    let mut saved = profile(1, 60, 10_000, None);
    let mut local = profile_to_write(&saved);
    local.name = "  Couch ".into();
    local.owner_device_uuid = Some("dev-1#screen2".into());
    assert_eq!(merge_three_way(None, &local, &saved), MergeOutcome::Applied);
    saved.stream.hdr = Some(true);
    assert_ne!(merge_three_way(None, &local, &saved), MergeOutcome::Applied);
    saved.stream.hdr = None;
    saved.owner_device_uuid = "other".into();
    assert!(matches!(
        merge_three_way(None, &local, &saved),
        MergeOutcome::Conflict(_)
    ));
}
