//! Which apps a device sees, and which cover belongs to an app, for every protocol that lists them.

use crate::{
    device_access::{VIEW, remote_owner},
    extensions::{offered_codecs, supports_hdr},
    launch::{STARTUP_CODEC_WAIT, remote_game},
    state::Shared,
};
use butterpollo_session::{
    catalog,
    remote::{self, Control},
    state::{App, Client},
};

mod steps;
pub use steps::{ListSteps, SLOW};

/// What a device may see of the PC's apps.
pub enum Listed {
    /// The device lacks the "List apps" permission.
    NotAllowed,
    Apps {
        entries: Vec<remote::Entry>,
        /// The PC can stream HDR to this device.
        hdr: bool,
    },
}

/// The apps `client` sees now. `asked` notes what the list waited for.
pub async fn listed(h: &Shared, client: &Client, asked: &ListSteps) -> Listed {
    if !client.allows(1 << 24) {
        return Listed::NotAllowed;
    }
    h.request_codec_probe();
    h.ask_pyrowave();
    asked.steps().mark("codec wait");
    h.wait_for_startup_codecs(STARTUP_CODEC_WAIT).await;
    // ApolloSync or MoonDeckBuddy may have changed apps.json since the last list.
    let (reloading, steps) = (h.clone(), asked.steps());
    steps.mark("app thread");
    let reload = move || {
        steps.mark("apps");
        reloading.reload_apps();
    };
    if let Err(error) = tokio::task::spawn_blocking(reload).await {
        tracing::warn!(%error, "reloading the app library failed");
    }
    let apps = h.apps.read().unwrap().clone();
    let config = h.config_snapshot();
    // The co-op entries follow the user's apps; reading Nucleus Co-op's
    // handlers and games touches files.
    let coop = {
        let (h, apps) = (h.clone(), apps.clone());
        let configured = crate::nucleus::configured(&config);
        let steps = asked.steps();
        steps.mark("co-op thread");
        let entries = move || {
            steps.mark("co-op");
            h.nucleus.entries(&apps, &configured)
        };
        match tokio::task::spawn_blocking(entries).await {
            Ok(coop) => coop,
            // The user's apps still list; only the co-op entries are missing.
            Err(error) => {
                tracing::error!(%error, "Co-op helper: the co-op entries did not load");
                Vec::new()
            }
        }
    };
    asked.steps().mark("entries");
    let configured = apps
        .iter()
        .map(|app| remote::Entry {
            id: app.id(),
            title: app.name.clone(),
            index: 0,
            uuid: app
                .extra
                .get("uuid")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .into(),
            art_version: app.id().to_string(),
            desktop: crate::process::opens_desktop(app),
        })
        .chain(coop.iter().map(|coop| remote::Entry {
            id: coop.id(),
            title: coop.entry.name.clone(),
            index: 0,
            uuid: String::new(),
            art_version: coop.id().to_string(),
            desktop: false,
        }))
        .enumerate()
        .map(|(index, entry)| remote::Entry { index, ..entry })
        .collect();
    let game = remote_game(h);
    let listed = if crate::invites::invited(client).is_some() {
        let visible = crate::invites::visible_apps(h, client);
        remote::joinable(
            game.as_ref().filter(|game| visible(game.app.id)),
            configured,
        )
    } else {
        remote::project(
            &client.uuid,
            remote_owner(h, &client.uuid),
            game.as_ref(),
            config.boolean("enable_input_only_mode", false),
            config.enable_remote_monitor(),
            configured,
        )
        .entries
    };
    let device = crate::stream::device_config(h, client).ok();
    let entries: Vec<_> = listed
        .into_iter()
        .filter(|entry| {
            let permission = match remote::identify(entry.id, &entry.uuid) {
                Some(Control::Resume | Control::RunningGame) => VIEW,
                Some(_) => 1 << 26,
                None => 1 << 24,
            };
            client.perm & permission != 0
        })
        .collect();
    let codecs = offered_codecs(h, device.as_ref().unwrap_or(&config));
    Listed::Apps {
        entries,
        hdr: supports_hdr(codecs),
    }
}

pub struct Cover {
    pub bytes: Vec<u8>,
    pub format: CoverFormat,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverFormat {
    Png,
    Jpeg,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverRefusal {
    /// No such cover, or one this device may not see.
    Missing,
    /// The file is neither PNG nor JPEG.
    UnknownFormat,
}

/// The cover of the listed entry `requested_id`, or its `wide` picture. An unknown app has the
/// stand-in cover but no wide picture.
pub async fn cover(
    h: &Shared,
    client: &Client,
    requested_id: Option<u32>,
    wide: bool,
) -> Result<Cover, CoverRefusal> {
    let app = requested_id.and_then(|id| {
        let id = remote_game(h)
            .filter(|game| id == remote::running_game_id(game.app.id))
            .map_or(id, |game| game.app.id);
        h.apps
            .read()
            .unwrap()
            .iter()
            .find(|a| a.id() == id || a.aliases.contains(&id))
            .cloned()
    });
    let assets = h.assets.parent().unwrap_or(&h.assets).to_path_buf();
    let control_art = requested_id
        .and_then(|id| remote::identify(id, ""))
        .and_then(|control| match control {
            Control::Resume => Some("resume.png"),
            Control::DisconnectMonitor => Some("disconnect-remote-monitor.png"),
            Control::DisconnectInput => Some("disconnect-remote-input.png"),
            Control::Terminate => Some("terminate.png"),
            Control::Monitor => Some("remote-monitor.png"),
            Control::Input => Some("remote-input.png"),
            _ => None,
        });
    // No stand-in cover for a game an invited device doesn't see: Nightjar would keep that as the
    // game's cover.
    if control_art.is_none()
        && let Some(id) = app.as_ref().map(App::id).or(requested_id)
        && !crate::invites::visible_apps(h, client)(id)
    {
        return Err(CoverRefusal::Missing);
    }
    // Resolve co-op entries and inspect artwork headers off the async runtime.
    let path = {
        let h = h.clone();
        match tokio::task::spawn_blocking(move || {
            let app = match app {
                Some(app) => Some(app),
                None if control_art.is_none() => match requested_id {
                    Some(id) => {
                        let apps = h.apps.read().unwrap().clone();
                        let configured = crate::nucleus::configured(&h.config.read().unwrap());
                        h.nucleus
                            .resolve(&apps, &configured, id)
                            .map(|coop| coop.app)
                    }
                    None => None,
                },
                None => None,
            };
            if wide {
                app.as_ref().and_then(|a| catalog::hero_artwork(a, &assets))
            } else {
                Some(
                    control_art
                        .map(|name| assets.join("remote-session").join(name))
                        .or_else(|| app.map(|a| catalog::artwork(&a, &assets)))
                        .unwrap_or_else(|| assets.join("box.png")),
                )
            }
        })
        .await
        {
            Ok(Some(path)) => path,
            _ => return Err(CoverRefusal::Missing),
        }
    };
    const MAX_COVER_BYTES: u64 = 16 * 1024 * 1024;
    use tokio::io::AsyncReadExt;
    let Ok(file) = tokio::fs::File::open(&path).await else {
        return Err(CoverRefusal::Missing);
    };
    let Ok(meta) = file.metadata().await else {
        return Err(CoverRefusal::Missing);
    };
    if !meta.is_file() || meta.len() > MAX_COVER_BYTES {
        return Err(CoverRefusal::Missing);
    }
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(1024 * 1024));
    if file
        .take(MAX_COVER_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .is_err()
        || bytes.len() as u64 > MAX_COVER_BYTES
    {
        return Err(CoverRefusal::Missing);
    }
    let format = if bytes.starts_with(b"\x89PNG") {
        CoverFormat::Png
    } else if bytes.starts_with(b"\xff\xd8") {
        CoverFormat::Jpeg
    } else {
        return Err(CoverRefusal::UnknownFormat);
    };
    Ok(Cover { bytes, format })
}
