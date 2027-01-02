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
pub(crate) fn program(pid: u32, owner: &str) -> Option<(AudioProcess, String)> {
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
pub(super) fn key(exe: &str, owner: &str) -> String {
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
    if let Some(app) = journal
        .apps
        .iter()
        .find(|app| app.for_user(Some(owner)) && same_program(&app.exe, exe))
    {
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
        // An explicit choice of the captured endpoint is still a choice.
        // Leave this app alone and tell the player it can still be heard.
        ensure!(
            !before.iter().any(|d| d.eq_ignore_ascii_case(capture)),
            "program chose the captured device"
        );
        let change = before.each_ref().map(String::is_empty);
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
    Ok(hold(state, exe))
}

fn hold(state: &mut State, exe: &str) -> u64 {
    let id = super::NEXT_ROUTE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    state.active.entry(exe.into()).or_default().insert(id);
    id
}

/// A selected app can be silent or closed while Windows retains its pin.
/// Take our share before enumerating sessions, under the recovery lock.
pub(super) fn claim(
    state: &mut State,
    directory: &Path,
    owner: &str,
    output: &str,
    selected: &[String],
    held: &BTreeMap<String, AppRoute>,
) -> Result<Vec<(String, u64)>> {
    let mut tokens = Vec::new();
    for app in load(directory)?.apps {
        if app.voice.is_some()
            && app.for_user(Some(owner))
            && app.applied.eq_ignore_ascii_case(output)
            && !held.contains_key(&app.exe)
            && selected.contains(&key(&app.exe, owner))
            && !state.closing.keys().any(|e| same_program(e, &app.exe))
        {
            let id = hold(state, &app.exe);
            tokens.push((app.exe, id));
        }
    }
    Ok(tokens)
}

/// Only the pins outlive the worker, never its COM objects or listeners.
#[derive(Default)]
pub(crate) struct Retained(std::sync::Mutex<BTreeMap<String, Vec<AppRoute>>>);

impl Retained {
    pub(crate) fn keep(&self, routes: Routes) {
        if !routes.held.is_empty() {
            self.0
                .lock()
                .unwrap()
                .entry(routes.owner)
                .or_default()
                .extend(routes.held.into_values());
        }
    }

    /// An already-open session can still be on the virtual speakers. It
    /// should not count as a game keeping Desktop alive. Recheck the
    /// program and account since the process may have restarted.
    pub(crate) fn exclude(
        &self,
        players: &mut Vec<super::Player>,
        identify: impl Fn(u32, &str) -> Option<String>,
    ) {
        let pins = self.0.lock().unwrap();
        if pins.is_empty() {
            return;
        }
        let programs: Vec<_> = pins
            .iter()
            .map(|(owner, pins)| {
                let paths: Vec<_> = pins.iter().map(|pin| pin.exe.clone()).collect();
                (owner.clone(), paths)
            })
            .collect();
        drop(pins);
        players.retain(|p| {
            !programs.iter().any(|(owner, paths)| {
                identify(p.pid, owner)
                    .is_some_and(|path| paths.iter().any(|exe| same_program(&path, exe)))
            })
        });
    }
}

/// Held by the stream's audio route worker. Windows keeps the choice for
/// the executable across a restart. Dropping the last token restores it.
#[derive(Default)]
pub struct Routes {
    policy: std::cell::OnceCell<Option<Windows>>,
    generation: Option<u64>,
    watched: String,
    sessions: Option<crate::audio_route::notify::SessionWatch>,
    output: String,
    owner: String,
    held: BTreeMap<String, AppRoute>,
}

impl Routes {
    fn prepare<T>(
        &mut self,
        sink: &str,
        output: impl FnOnce() -> Result<T>,
        open: impl FnOnce() -> Result<Windows>,
        subscribe: impl FnOnce(&str) -> Result<crate::audio_route::notify::SessionWatch>,
    ) -> Result<T> {
        ensure!(!self.unsupported(), "per-app audio unavailable");
        let output = output().inspect_err(|_| {
            self.sessions = None;
            self.watched.clear();
            self.generation = None;
            self.held.clear();
        })?;
        self.policy
            .get_or_init(|| open().ok())
            .as_ref()
            .context("per-app audio unavailable")?;
        if self.watched != sink {
            sink.clone_into(&mut self.watched);
            self.sessions = subscribe(sink)
                .inspect_err(|error| {
                    tracing::debug!(%error, "checking chat sessions at the regular interval");
                })
                .ok();
        }
        Ok(output)
    }

    /// The OS exposes neither per-app policy interface. A different
    /// endpoint cannot change that during this stream.
    pub fn unsupported(&self) -> bool {
        matches!(self.policy.get(), Some(None))
    }

    pub fn update(
        &mut self,
        route: &crate::audio_route::Route,
        sink: &str,
        selected: &[String],
    ) -> Result<()> {
        let output = self.prepare(
            sink,
            || route.voice_output(sink)?.context("no separate chat output"),
            Windows::new,
            crate::audio_route::notify::SessionWatch::new,
        )?;
        let owner = process::user_sid().context("no signed-in account")?;
        if self.output != output.id || self.owner != owner {
            self.generation = None;
            self.held.clear();
            self.output.clone_from(&output.id);
            self.owner.clone_from(&owner);
        }
        let directory = route.directory();
        let capture = format!("{MMDEVAPI}{sink}{RENDER_INTERFACE}");
        let device = format!("{MMDEVAPI}{}{RENDER_INTERFACE}", output.id);
        let generation = super::journal_generation();
        if self.generation != Some(generation) {
            let tokens = claim(
                &mut STATE.lock().unwrap(),
                directory,
                &owner,
                &device,
                selected,
                &self.held,
            )?;
            for (exe, id) in tokens {
                self.held.insert(
                    exe.clone(),
                    AppRoute {
                        directory: directory.into(),
                        exe,
                        pid: 0, // A shared pin can precede the process.
                        sink_id: output.id.clone(),
                        sink: output.name.clone(),
                        routed: Routed::Sink(id),
                    },
                );
            }
            self.generation = Some(generation);
        }
        let apps = self
            .policy
            .get()
            .and_then(Option::as_ref)
            .context("per-app audio unavailable")?;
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
            let result = {
                let mut state = STATE.lock().unwrap();
                // Already playing elsewhere: only take a share of an existing
                // stream's route, never change an app that isn't in the mix.
                if !endpoint.eq_ignore_ascii_case(sink) && !state.active.contains_key(&exe) {
                    continue;
                }
                pin(
                    apps,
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
                    let (guard, result) = super::restore_unlocked(apps, &STATE, directory);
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
    fn voice_chat_stays_pinned_without_keeping_desktop_speakers_open() {
        use super::super::Player;
        let mut routes = Routes {
            owner: "owner".into(),
            ..Default::default()
        };
        let exe = r"c:\chat.exe";
        // A second token keeps this test entirely off the Windows audio service.
        let other = hold(&mut STATE.lock().unwrap(), exe);
        let token = hold(&mut STATE.lock().unwrap(), exe);
        routes.held.insert(
            exe.into(),
            AppRoute {
                directory: Default::default(),
                exe: exe.into(),
                pid: 7,
                sink_id: "calls".into(),
                sink: "Headset".into(),
                routed: Routed::Sink(token),
            },
        );
        let retained = Retained::default();
        retained.keep(routes);
        // The chat app restarted, and a game now uses its old process ID.
        let mut players = vec![
            Player {
                pid: 7,
                sounding: true,
            },
            Player {
                pid: 8,
                sounding: true,
            },
        ];
        retained.exclude(&mut players, |pid, owner| {
            assert_eq!(owner, "owner");
            Some(if pid == 8 { exe } else { "game.exe" }.into())
        });
        assert_eq!(
            players,
            [Player {
                pid: 7,
                sounding: true
            }]
        );
        assert!(STATE.lock().unwrap().active[exe].contains(&token));
        drop(retained);
        assert!(super::super::release(
            &mut STATE.lock().unwrap(),
            exe,
            other
        ));
    }

    #[test]
    fn voice_chat_missing_output_never_subscribes() {
        let mut routes = Routes::default();
        let mut subscribed = false;
        let result: Result<()> = routes.prepare(
            "capture",
            || anyhow::bail!("one device"),
            || panic!("no policy needed"),
            |_| {
                subscribed = true;
                anyhow::bail!("watch")
            },
        );
        assert!(result.is_err());
        assert!(!subscribed);
    }

    #[test]
    fn voice_chat_unsupported_policy_is_checked_only_once() {
        let mut routes = Routes::default();
        let (mut outputs, mut opened, mut watched) = (0, 0, 0);
        for _ in 0..3 {
            assert!(
                routes
                    .prepare(
                        "capture",
                        || {
                            outputs += 1;
                            Ok(())
                        },
                        || {
                            opened += 1;
                            anyhow::bail!("interface unavailable")
                        },
                        |_| {
                            watched += 1;
                            anyhow::bail!("watch")
                        }
                    )
                    .is_err()
            );
        }
        assert_eq!((outputs, opened, watched), (1, 1, 0));
        assert!(routes.unsupported());
    }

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
