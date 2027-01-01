//! A closed app has no audio policy until it opens a session again. WMI
//! reports process creation too early and its blocking wait cannot be
//! unparked by WASAPI, so listen only while a chat restore is pending.
use super::{Apps, STATE, State, Windows, load};
use crate::{
    audio_app_route::{idle, restore_unlocked, watcher::SWEEP},
    audio_route::{endpoints, notify},
    os_helpers::ComGuard,
};
use anyhow::Result;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};

fn pending(state: &State, directory: &Path, owner: Option<&str>) -> bool {
    load(directory).is_ok_and(|journal| {
        journal
            .apps
            .iter()
            .any(|app| app.voice.is_some() && app.for_user(owner) && idle(state, app))
    })
}

/// The ordinary process watcher and its sweep stay in place as a fallback.
pub(in crate::audio_app_route) fn watch_pending(state: &mut State, directory: &Path) {
    if state.voice_restore.is_some()
        || !pending(state, directory, crate::process::user_sid().as_deref())
    {
        return;
    }
    let directory = directory.to_owned();
    match thread::Builder::new()
        .name("voice chat restore".into())
        .spawn(move || {
            if let Err(error) = listen(&directory) {
                STATE.lock().unwrap().voice_restore = None;
                tracing::debug!(%error, "chat restoration using the process watcher");
            }
        }) {
        Ok(handle) => state.voice_restore = Some(handle.thread().clone()),
        Err(error) => tracing::debug!(%error, "chat restoration using the process watcher"),
    }
}

fn listen(directory: &Path) -> Result<()> {
    let _com = ComGuard::new()?;
    let apps = Windows::new()?;
    let worker = thread::current();
    let refresh = Arc::new(AtomicBool::new(true));
    let changed = refresh.clone();
    let _topology = notify::EndpointWatch::new_filtered(
        Arc::new(move || {
            changed.store(true, Ordering::Release);
            worker.unpark();
        }),
        notify::NotifyFilter::EndpointChanges,
    )
    .ok();
    let mut listeners = Vec::new();
    loop {
        let start = Instant::now();
        if refresh.swap(false, Ordering::Acquire) {
            listeners.clear();
            for device in endpoints()? {
                if let Ok(listener) = notify::SessionWatch::new(&device.id) {
                    listeners.push(listener);
                }
            }
        }
        // Subscribe first, then close the race with an app that already started.
        if !restore_pending(&apps, &STATE, directory) {
            return Ok(());
        }
        notify::park_until_event(start, SWEEP);
    }
}

pub(in crate::audio_app_route) fn restore_pending(
    apps: &dyn Apps,
    state: &Mutex<State>,
    directory: &Path,
) -> bool {
    // Share the account, manual-device-change and active-stream guards
    // with regular recovery. The process watcher reports and retries errors.
    let (mut guard, _) = restore_unlocked(apps, state, directory);
    if pending(&guard, directory, apps.owner().as_deref()) {
        return true;
    }
    // A concurrent disconnect either saw this worker or will start another.
    guard.voice_restore = None;
    false
}
