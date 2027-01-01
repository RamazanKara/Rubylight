//! Keep selected playback programs on the user's pre-stream output. Only
//! their per-app defaults move. Capture, channel layout and volume stay put.
use super::{
    App, AppRoute, Apps, MMDEVAPI, RENDER_INTERFACE, ROLES, Routed, STATE, State, Windows, load,
    policy::Voice, same_program, save, sessions::voice_sessions, watch,
};
use crate::process::{self, AudioProcess};
use anyhow::{Context, Result, ensure};
use butterpollo_config::config::DEFAULT_VOICE_CHAT_APPS;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};
use windows::Win32::Media::Audio::eCommunications;

mod names;
pub use names::playing_apps;
mod recovery;
#[cfg(test)]
pub(super) use recovery::restore_pending;
pub(super) use recovery::watch_pending;

/// Keep the PID alive and check both the desktop session and account. A
/// program started with "Run as different user" can be on the same desktop.
pub(super) fn program(pid: u32, owner: &str) -> Option<(AudioProcess, String)> {
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    let guard = AudioProcess::open(butterpollo_session::audio_scope::Identity {
        pid,
        started: process::creation_time(pid),
    })
    .ok()?;
    if guard.owner_sid().ok()? != owner {
        return None;
    }
    Some((guard, process::image_path(pid)?.to_lowercase()))
}

/// Built-in choices follow the executable name across updates. Additional
/// choices are bound to an account and full path, neither sent to the picker.
fn key(exe: &str, owner: &str) -> String {
    let name = super::policy::file_name(exe);
    if let Some(default) = known(name) {
        return default.into();
    }
    let digest = Sha256::new()
        .chain_update(owner)
        .chain_update([0])
        .chain_update(exe)
        .finalize();
    format!("{name}|{digest:x}")
}

fn known(file: &str) -> Option<&'static str> {
    DEFAULT_VOICE_CHAT_APPS
        .iter()
        .copied()
        .find(|app| app.eq_ignore_ascii_case(file))
}

pub(super) struct Target<'a> {
    pub(super) pid: u32,
    pub(super) exe: &'a str,
    pub(super) owner: &'a str,
    pub(super) capture: &'a str,
    pub(super) output: &'a str,
}

const CHAT_ROLES: [windows::Win32::Media::Audio::ERole; 3] = [ROLES[0], ROLES[1], eCommunications];

/// Called under the same lock as game routing and crash recovery. Never
/// replace a different pin or reassert a pin after a Volume mixer edit.
pub(super) fn pin(
    apps: &dyn Apps,
    state: &mut State,
    directory: &Path,
    target: Target<'_>,
) -> Result<u64> {
    let Target {
        pid,
        exe,
        owner,
        capture,
        output,
    } = target;
    ensure!(
        !capture.eq_ignore_ascii_case(output),
        "chat and capture share an output"
    );
    ensure!(
        !state.closing.keys().any(|e| same_program(e, exe)),
        "program stopping"
    );
    let mut journal = load(directory)?;
    if let Some(app) = journal.apps.iter().find(|app| same_program(&app.exe, exe)) {
        ensure!(
            app.exe == exe
                && app.voice.as_ref().is_some_and(|v| v.owner == owner)
                && app.applied.eq_ignore_ascii_case(output),
            "another route owns this program"
        );
    } else {
        let before = [
            apps.get(pid, ROLES[0])?,
            apps.get(pid, ROLES[1])?,
            apps.get(pid, eCommunications)?,
        ];
        let change = before
            .each_ref()
            .map(|value| value.is_empty() || value.eq_ignore_ascii_case(capture));
        ensure!(change.contains(&true), "program has its own output");
        let [console, multimedia, communications] = before;
        journal.apps.push(App {
            exe: exe.into(),
            before: [console, multimedia],
            applied: output.into(),
            previous_applied: None,
            voice: Some(Voice {
                owner: owner.into(),
                communications,
                change,
            }),
        });
        save(directory, &journal)?;
        for (role, change) in CHAT_ROLES.into_iter().zip(change) {
            if change {
                apps.set(pid, role, output)?;
                ensure!(
                    apps.get(pid, role)?.eq_ignore_ascii_case(output),
                    "chat output refused"
                );
            }
        }
    }
    let id = super::NEXT_ROUTE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    state.active.entry(exe.into()).or_default().insert(id);
    Ok(id)
}

/// Held by the stream's audio route worker. Windows keeps the choice for
/// the executable across a restart. Dropping the last token restores it.
#[derive(Default)]
pub struct Routes {
    watched: String,
    sessions: Option<crate::audio_route::notify::SessionWatch>,
    output: String,
    held: BTreeMap<String, AppRoute>,
}

impl Routes {
    pub fn update(
        &mut self,
        route: &crate::audio_route::Route,
        sink: &str,
        selected: &[String],
    ) -> Result<()> {
        if self.watched != sink {
            sink.clone_into(&mut self.watched);
            self.sessions = crate::audio_route::notify::SessionWatch::new(sink)
                .inspect_err(|error| {
                    tracing::debug!(%error, "checking chat sessions at the regular interval");
                })
                .ok();
        }
        let output = route
            .voice_output(sink)
            .and_then(|output| output.context("no separate chat output"))
            .inspect_err(|_| self.held.clear())?;
        if self.output != output.id {
            self.held.clear();
            self.output.clone_from(&output.id);
        }
        let owner = process::user_sid().context("no signed-in account")?;
        let directory = route.directory();
        let capture = format!("{MMDEVAPI}{sink}{RENDER_INTERFACE}");
        let device = format!("{MMDEVAPI}{}{RENDER_INTERFACE}", output.id);
        let mut failed = false;
        let mut seen = std::collections::BTreeSet::new();
        for (pid, endpoint, active) in voice_sessions(sink)? {
            let Some((_guard, exe)) = program(pid, &owner) else {
                continue;
            };
            if !selected.contains(&key(&exe, &owner)) {
                continue;
            }
            if self.held.contains_key(&exe) {
                // A program using an explicit device may ignore Windows' choice.
                // Keep the user's choice and report any sound still on the stream.
                failed |= active && endpoint.eq_ignore_ascii_case(sink) && !seen.contains(&exe);
                continue;
            }
            if !endpoint.eq_ignore_ascii_case(sink) && !endpoint.eq_ignore_ascii_case(&output.id) {
                continue;
            }
            let apps = Windows::new()?;
            let result = {
                let mut state = STATE.lock().unwrap();
                // Already playing elsewhere: only take a share of an existing
                // stream's route, never change an app that isn't in the mix.
                if !endpoint.eq_ignore_ascii_case(sink) && !state.active.contains_key(&exe) {
                    continue;
                }
                pin(
                    &apps,
                    &mut state,
                    directory,
                    Target {
                        pid,
                        exe: &exe,
                        owner: &owner,
                        capture: &capture,
                        output: &device,
                    },
                )
            };
            match result {
                Ok(id) => {
                    seen.insert(exe.clone());
                    self.held.insert(
                        exe.clone(),
                        AppRoute {
                            directory: directory.into(),
                            exe,
                            pid,
                            sink_id: output.id.clone(),
                            sink: output.name.clone(),
                            routed: Routed::Sink(id),
                        },
                    );
                }
                Err(error) => {
                    tracing::debug!(%error, "chat output unavailable");
                    failed = true;
                    // A partial change is already journalled. Restore it now
                    // or let the existing restart watcher finish the job.
                    let (guard, result) = super::restore_unlocked(&apps, &STATE, directory);
                    drop(guard);
                    if !matches!(result, Ok(false)) {
                        watch(directory);
                    }
                }
            }
        }
        ensure!(!failed, "chat still in the captured mix");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn voice_chat_defaults_follow_updates_but_never_select_a_browser_or_game() {
        for file in ["Discord.exe", "Mumble.exe", "TeamSpeak.exe"] {
            assert_eq!(
                key(&format!(r"c:\new\{}", file.to_lowercase()), "owner"),
                file
            );
        }
        for file in [
            "msedge.exe",
            "game.exe",
            "discord.exe.bak",
            "notdiscord.exe",
        ] {
            assert!(known(file).is_none());
        }
    }

    #[test]
    fn voice_chat_matches_one_program_and_account_without_showing_paths() {
        let app = key(r"c:\a\call.exe", "first");
        assert!(app.starts_with("call.exe|"));
        assert!(!app.contains('\\'));
        assert_ne!(app, key(r"c:\b\call.exe", "first"));
        assert_ne!(app, key(r"c:\a\call.exe", "second"));
    }
}
