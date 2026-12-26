//! App library JSON loading and normalization helpers for [`super`].
use anyhow::{Context, Result};
use butterpollo_session::state::App;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{PoisonError, atomic::Ordering},
};

impl super::Host {
    /// An error while the library file holds what the host has not read. One that is gone holds
    /// nothing to lose.
    pub(super) fn check_apps_read(&self) -> Result<()> {
        let current = match std::fs::metadata(&self.apps_path) {
            Ok(meta) => (meta.modified()?, meta.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let file = self.apps_path.display();
        if let Some(reason) = self.apps_reload_failed_for(Some(current)) {
            anyhow::bail!(
                "The game library file {file} was edited and can't be read: {reason}. Nothing was saved, so that edit is not lost. Correct the file, or delete it to keep the games as they are listed here, then save again."
            );
        }
        anyhow::ensure!(
            *self.apps_stamp.lock().unwrap() == Some(current),
            "Another program changed the game library file {file} just now. Nothing was saved. Save again."
        );
        Ok(())
    }

    /// Changes the library's app `uuid` with `change` and saves the library, as one save in the
    /// console does. The app stays its sync's: a sync writes only its own fields.
    pub fn change_app<T>(
        &self,
        uuid: &str,
        change: impl FnOnce(&mut App) -> Result<T>,
    ) -> Result<T> {
        // The save builds on what another program wrote to the library since.
        self.reload_apps();
        let mut apps = self.apps.write().unwrap_or_else(PoisonError::into_inner);
        let mut next = apps.clone();
        let app = next
            .iter_mut()
            .find(|app| app.extra.get("uuid").and_then(Value::as_str) == Some(uuid))
            .context("the game is no longer in the library")?;
        let result = change(app)?;
        self.assign_apps(&mut next)?;
        let mut document = self
            .app_document
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        document["apps"] = serde_json::to_value(&next)?;
        self.save_apps(&document)?;
        *apps = next;
        *self
            .app_document
            .write()
            .unwrap_or_else(PoisonError::into_inner) = document;
        self.config_version.fetch_add(1, Ordering::Release);
        Ok(result)
    }
}

/// Give each app a uuid and bring its settings to what the host reads now
/// (`migrate_app`); true when anything changed.
pub(super) fn normalize_library(document: &mut Value) -> bool {
    let mut assigned = false;
    if let Some(list) = document.get_mut("apps").and_then(Value::as_array_mut) {
        for app in list.iter_mut().filter_map(Value::as_object_mut) {
            if app
                .get("uuid")
                .and_then(Value::as_str)
                .is_none_or(|uuid| uuid.trim().is_empty())
            {
                app.insert("uuid".into(), json!(uuid::Uuid::new_v4().to_string()));
                assigned = true;
            }
            // A ViGEmBus controller type, say, becomes its VHF pad, and a
            // setting saved under an earlier name takes its current one.
            assigned |= butterpollo_config::config::migrate_app(app);
        }
    }
    assigned
}

/// The app library. One that cannot be read as a library starts the host
/// with no apps, as in Vibepollo, rather than keeping the host and its web
/// console down; the file is copied beside it so a later save cannot lose it.
pub(super) fn load_library(path: &std::path::Path, default: Value) -> Result<Value> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(default),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let Some(json) = butterpollo_session::state::json_bytes(&bytes) else {
        return Ok(default);
    };
    let parsed = serde_json::from_slice::<Value>(json)
        .map_err(anyhow::Error::from)
        .and_then(|document| {
            serde_json::from_value::<Vec<App>>(document.get("apps").cloned().unwrap_or(json!([])))?;
            Ok(document)
        });
    match parsed {
        Ok(document) => Ok(document),
        Err(error) => {
            let mut kept = path.as_os_str().to_owned();
            kept.push(".invalid");
            let kept = PathBuf::from(kept);
            butterpollo_session::state::atomic_write(&kept, &bytes)?;
            tracing::error!(
                error = %format!("{error:#}"),
                file = %path.display(),
                kept = %kept.display(),
                "the app library is not valid; starting with no apps"
            );
            Ok(json!({"env":{},"apps":[]}))
        }
    }
}
