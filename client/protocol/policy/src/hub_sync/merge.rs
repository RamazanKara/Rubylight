//! Three-way field merge (`Base + Local + Remote`) for Host Hub Sync profiles.

use rubylight_native_api::hub::{
    NetworkMatcher, ProfileScope, ProfileWrite, StreamProfileSpec, SyncProfile,
};

use super::{MergeOutcome, ProfileConflict};

fn merge_field<T: Clone + PartialEq>(
    field: &str,
    base: Option<&T>,
    local: &T,
    remote: &T,
    conflicts: &mut Vec<String>,
) -> T {
    match base {
        Some(b) => {
            let local_changed = local != b;
            let remote_changed = remote != b;
            if local_changed && remote_changed && local != remote {
                conflicts.push(field.to_string());
                local.clone()
            } else if local_changed {
                local.clone()
            } else {
                remote.clone()
            }
        }
        None => {
            if local != remote {
                conflicts.push(field.to_string());
            }
            local.clone()
        }
    }
}

fn merge_opt<T: Clone + PartialEq>(
    field: &str,
    base: Option<&Option<T>>,
    local: &Option<T>,
    remote: &Option<T>,
    conflicts: &mut Vec<String>,
) -> Option<T> {
    match base {
        Some(b) => {
            let local_changed = local != b;
            let remote_changed = remote != b;
            if local_changed && remote_changed && local != remote {
                conflicts.push(field.to_string());
                local.clone()
            } else if local_changed {
                local.clone()
            } else {
                remote.clone()
            }
        }
        None => match (local, remote) {
            (Some(l), None) => Some(l.clone()),
            (None, Some(r)) => Some(r.clone()),
            (Some(l), Some(r)) if l == r => Some(l.clone()),
            (None, None) => None,
            _ => {
                conflicts.push(field.to_string());
                local.clone()
            }
        },
    }
}

/// Mirror the name and owner stored by HubState::put_profile. An unspecified
/// device owner is resolved by the PC, which knows the paired caller.
fn normalized_fields<'a>(
    scope: ProfileScope,
    owner: Option<&'a str>,
    name: &'a str,
) -> (Option<&'a str>, &'a str) {
    let owner = owner
        .map(|id| id.strip_suffix("#screen2").unwrap_or(id))
        .filter(|id| !id.is_empty())
        .or_else(|| (scope == ProfileScope::Shared).then_some("shared"));
    (owner, name.trim())
}

fn saved_fields(p: &SyncProfile) -> (Option<&str>, &str) {
    normalized_fields(p.scope, Some(&p.owner_device_uuid), &p.name)
}

fn matches_saved_profile(write: &ProfileWrite, saved: &SyncProfile) -> bool {
    let (owner, name) =
        normalized_fields(write.scope, write.owner_device_uuid.as_deref(), &write.name);
    let (saved_owner, saved_name) = saved_fields(saved);
    write.scope == saved.scope
        && (owner.is_none() || owner == saved_owner)
        && name == saved_name
        && write.network_matcher == saved.network_matcher
        && write.stream == saved.stream
        && write.input_deck_id == saved.input_deck_id
}

/// Performs field-level 3-way merge of a profile write against a newer server `remote`.
pub fn merge_three_way(
    base: Option<&SyncProfile>,
    local: &ProfileWrite,
    remote: &SyncProfile,
) -> MergeOutcome {
    let mut conflicts = Vec::new();
    let base_fields = base.map(saved_fields);
    let (remote_owner, remote_name) = saved_fields(remote);
    let (local_owner, local_name) =
        normalized_fields(local.scope, local.owner_device_uuid.as_deref(), &local.name);

    let scope = merge_field(
        "scope",
        base.map(|b| &b.scope),
        &local.scope,
        &remote.scope,
        &mut conflicts,
    );
    let owner_device_uuid = if local.scope == ProfileScope::Device && local_owner.is_none() {
        // A shared owner is not a device id when moving back to Device.
        if scope == ProfileScope::Device && remote.scope == ProfileScope::Shared {
            None
        } else {
            remote_owner
        }
    } else {
        merge_opt(
            "owner_device_uuid",
            base_fields.as_ref().map(|(owner, _)| owner),
            &local_owner,
            &remote_owner,
            &mut conflicts,
        )
    }
    .map(str::to_owned);
    let name = merge_field(
        "name",
        base_fields.as_ref().map(|(_, name)| name),
        &local_name,
        &remote_name,
        &mut conflicts,
    )
    .to_owned();
    let network_matcher: Option<NetworkMatcher> = merge_opt(
        "network_matcher",
        base.map(|b| &b.network_matcher),
        &local.network_matcher,
        &remote.network_matcher,
        &mut conflicts,
    );
    let input_deck_id = merge_opt(
        "input_deck_id",
        base.map(|b| &b.input_deck_id),
        &local.input_deck_id,
        &remote.input_deck_id,
        &mut conflicts,
    );

    let bs = base.map(|b| &b.stream);
    let ls = &local.stream;
    let rs = &remote.stream;
    let stream = StreamProfileSpec {
        width: merge_opt(
            "stream.width",
            bs.map(|s| &s.width),
            &ls.width,
            &rs.width,
            &mut conflicts,
        ),
        height: merge_opt(
            "stream.height",
            bs.map(|s| &s.height),
            &ls.height,
            &rs.height,
            &mut conflicts,
        ),
        fps: merge_opt(
            "stream.fps",
            bs.map(|s| &s.fps),
            &ls.fps,
            &rs.fps,
            &mut conflicts,
        ),
        bitrate_kbps: merge_opt(
            "stream.bitrate_kbps",
            bs.map(|s| &s.bitrate_kbps),
            &ls.bitrate_kbps,
            &rs.bitrate_kbps,
            &mut conflicts,
        ),
        codec: merge_opt(
            "stream.codec",
            bs.map(|s| &s.codec),
            &ls.codec,
            &rs.codec,
            &mut conflicts,
        ),
        hdr: merge_opt(
            "stream.hdr",
            bs.map(|s| &s.hdr),
            &ls.hdr,
            &rs.hdr,
            &mut conflicts,
        ),
        audio_layout: merge_opt(
            "stream.audio_layout",
            bs.map(|s| &s.audio_layout),
            &ls.audio_layout,
            &rs.audio_layout,
            &mut conflicts,
        ),
        upscaling: merge_opt(
            "stream.upscaling",
            bs.map(|s| &s.upscaling),
            &ls.upscaling,
            &rs.upscaling,
            &mut conflicts,
        ),
        video_scaling: merge_opt(
            "stream.video_scaling",
            bs.map(|s| &s.video_scaling),
            &ls.video_scaling,
            &rs.video_scaling,
            &mut conflicts,
        ),
        orientation: merge_opt(
            "stream.orientation",
            bs.map(|s| &s.orientation),
            &ls.orientation,
            &rs.orientation,
            &mut conflicts,
        ),
        resolution_scale_pct: merge_opt(
            "stream.resolution_scale_pct",
            bs.map(|s| &s.resolution_scale_pct),
            &ls.resolution_scale_pct,
            &rs.resolution_scale_pct,
            &mut conflicts,
        ),
        display_matcher: merge_opt(
            "stream.display_matcher",
            bs.map(|s| &s.display_matcher),
            &ls.display_matcher,
            &rs.display_matcher,
            &mut conflicts,
        ),
    };

    if conflicts.is_empty() {
        let merged = ProfileWrite {
            scope,
            owner_device_uuid,
            name,
            network_matcher,
            stream,
            input_deck_id,
        };
        // A create has no base to tell a later edit from a different profile.
        if matches_saved_profile(&merged, remote)
            && (base.is_some() || matches_saved_profile(local, remote))
        {
            MergeOutcome::Applied
        } else {
            MergeOutcome::Merged(merged)
        }
    } else {
        MergeOutcome::Conflict(Box::new(ProfileConflict {
            id: remote.id.clone(),
            server_revision: remote.revision,
            conflicting_fields: conflicts,
            base: base.cloned(),
            local: local.clone(),
            remote: remote.clone(),
        }))
    }
}
