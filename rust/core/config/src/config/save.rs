//! Configuration serialization, transactional patching (`update_with`), and pre-save checks.
use super::catalog_gen;
use super::retired;
use super::{
    BITRATE_ADAPTATION, Config, DD_RESTORE_HOTKEY, HDR_OPTION, HDR_REQUEST, LIBRARY_SYNC_OPTIONS,
    NVENC_TWOPASS, PACKET_PACING, REMOTE_TAKEOVER_CONFIRM, REMOVE_REMOTE_MONITOR, RENAMED_KEYS,
    SAVED_DISPLAY_LAYOUTS_KEY, UPDATES, VIRTUAL_DISPLAY_MODE, current_name,
    fold_activate_virtual_display, fold_auto_dualsense, fold_bitrate_adaptation,
    fold_disconnect_behavior, fold_nvenc_twopass, fold_packet_pacing, fold_remote_takeover_confirm,
    fold_remove_remote_monitor, fold_restore_hotkey, fold_updates, folded_hdr, folded_in_layer,
    parse_saved_display_layouts, removed, replacement, unquote,
};
use anyhow::{Result, bail};
use std::path::Path;

/// How the catalog spells the choice `value` names for the select `key`: a client that sends
/// `Game` or `"extended-primary"` saves the word the host reads. `None` for a value that is no
/// choice of it, which validation then refuses, and for a setting that is no select.
fn spelling(key: &str, value: &str) -> Option<&'static str> {
    let &(_, letters, choices) = catalog_gen::CHOICES
        .iter()
        .find(|(name, ..)| *name == key)?;
    let plain = |text: &str| -> String {
        text.chars()
            .filter(|c| !letters || c.is_ascii_alphanumeric())
            .map(|c| match c {
                '-' | ' ' => '_',
                c => c.to_ascii_lowercase(),
            })
            .collect()
    };
    let text = unquote(value.trim()).trim();
    let wanted = plain(text);
    let named = |choice: &&&str| **choice == text;
    choices
        .iter()
        .find(named)
        .or_else(|| choices.iter().find(|choice| plain(choice) == wanted))
        .copied()
}

/// A grip can press several of its catalog choices together. "none" stands alone.
pub(super) fn valid_choice(key: &str, value: &str, choices: &[&str]) -> bool {
    choices.contains(&value)
        || (key.starts_with("back_grip_")
            && value
                .split('+')
                .all(|part| part != "none" && choices.contains(&part)))
}

/// Encoding on the CPU, which only a Linux host has, is no choice of the catalog.
fn linux_encoder(config: &Config, key: &str) -> bool {
    cfg!(target_os = "linux") && key == "encoder" && config.get(key, "") == "software"
}

impl Config {
    /// Apply every catalog validator for which a value is present. Callers
    /// handling a restricted set of keys must check their own allowlist first.
    pub fn validate_catalog_values(&self) -> Result<()> {
        catalog_gen::validate_changed(self, &|key| {
            self.values.contains_key(key) && !linux_encoder(self, key)
        })
    }

    pub fn text(&self) -> String {
        self.values
            .iter()
            .map(|(k, v)| format!("{k} = {v}\n"))
            .collect()
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::Value::Object(
            self.values
                .iter()
                .map(|(k, v)| {
                    let parsed = serde_json::from_str(v)
                        .unwrap_or_else(|_| serde_json::Value::String(v.clone()));
                    (k.clone(), parsed)
                })
                .collect(),
        )
    }
    /// Fold the retired switches of a layer of settings (an app's or a
    /// device's overrides, or an earlier console's save) over what this
    /// configuration holds, which is the layers below it.
    pub fn fold_layer(&self, layer: &mut serde_json::Map<String, serde_json::Value>) {
        fold_bitrate_adaptation(layer, self.get(BITRATE_ADAPTATION, "on"));
        fold_packet_pacing(layer, self.get(PACKET_PACING, "auto"));
        fold_remove_remote_monitor(layer, self.get(REMOVE_REMOTE_MONITOR, "never"));
        fold_remote_takeover_confirm(layer, self.get(REMOTE_TAKEOVER_CONFIRM, "always"));
        fold_activate_virtual_display(layer, self.get(VIRTUAL_DISPLAY_MODE, ""));
        fold_auto_dualsense(layer, self.auto_dualsense_features());
        fold_nvenc_twopass(
            layer,
            self.get(NVENC_TWOPASS, ""),
            self.get("stream_preset", ""),
        );
    }
    pub fn update_with(
        &mut self,
        object: &serde_json::Map<String, serde_json::Value>,
        extra_validate: impl FnOnce(&Config, &dyn Fn(&str) -> bool) -> Result<()>,
    ) -> Result<()> {
        // A setting sent under an earlier name is saved under its current
        // one, unless that is sent too.
        let mut object = object.clone();
        for &(old, new) in RENAMED_KEYS {
            if let Some(value) = object.remove(old)
                && !object.contains_key(new)
            {
                object.insert(new.to_owned(), value);
            }
        }
        // The retired HDR request folds into Display HDR as it is sent with
        // it, or else over the Display HDR held: the configuration's own, or
        // for an app's or device's overrides the layers below them. An empty
        // or null request is Follow the device, as its reset was.
        if let Some(request) = object.remove(HDR_REQUEST) {
            let request = match request.as_str().map(|text| unquote(text.trim())) {
                Some(text) if !text.is_empty() => text.to_owned(),
                _ => "auto".to_owned(),
            };
            let folded = match object.get(HDR_OPTION) {
                Some(option) => folded_in_layer(option.as_str().unwrap_or_default(), &request),
                None => {
                    let held = self.get(HDR_OPTION, "auto");
                    folded_hdr(Some(held), &request).or_else(|| {
                        // Follow the device ends an earlier Always on or off.
                        (request == "auto"
                            && matches!(unquote(held.trim()), "force_on" | "force_off"))
                        .then_some("auto")
                    })
                }
            };
            if let Some(folded) = folded {
                object.insert(HDR_OPTION.to_owned(), folded.into());
            }
        }
        // The bitrate, pacing and remote monitor switches, as an earlier
        // console or an API caller sends them, fold into Adaptive bitrate,
        // Packet pacing and Remove remote monitor unless those are sent too.
        self.fold_layer(&mut object);
        // Likewise the disconnect, restore hotkey, min QP and update settings fold.
        fold_disconnect_behavior(&mut object);
        fold_restore_hotkey(
            &mut object,
            self.values.get(DD_RESTORE_HOTKEY).map(String::as_str),
        );
        retired::fold_min_qp(&mut object, |key| self.values.contains_key(key), true);
        fold_updates(&mut object, self.get(UPDATES, "tell_me"));
        object.retain(|key, _| !removed(key));
        let object = &object;
        let mut next = self.clone();
        for (key, value) in object {
            if key.starts_with("mcp_") && key != "mcp_allow_requests" {
                bail!("assistant safeguards cannot be changed here");
            }
            if !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || key.is_empty() {
                bail!("invalid configuration key");
            }
            // Legacy PATCH and POST both reset a setting when its value is
            // null/empty. Keeping the literal "null" silently defeats defaults.
            if value.is_null() || value.as_str() == Some("") {
                next.values.remove(key);
                continue;
            }
            let value = match value {
                serde_json::Value::String(v) => v.clone(),
                _ => value.to_string(),
            };
            if value.contains('\0') {
                bail!("configuration cannot contain NUL");
            }
            if value.contains(['\r', '\n'])
                && !(value.trim().starts_with('[') || value.trim().starts_with('{'))
            {
                bail!("configuration values cannot inject new keys");
            }
            let value = spelling(key, &value).map_or(value, str::to_owned);
            // A client or an old console sending a retired value saves its
            // replacement, as the file would be read.
            let value = replacement(key, &value).map_or(value, str::to_owned);
            next.values.insert(key.clone(), value);
        }
        // Changing a shared Library sync setting re-decides it for every
        // launcher: the per-launcher keys of earlier releases go.
        for &(option, default, prefixes) in LIBRARY_SYNC_OPTIONS {
            let shared = format!("library_{option}");
            let Some(sent) = object.get(&shared) else {
                continue;
            };
            let sent = match sent {
                serde_json::Value::String(text) => text.clone(),
                serde_json::Value::Null => String::new(),
                other => other.to_string(),
            };
            let held = self
                .values
                .get(&shared)
                .map(String::as_str)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or(default);
            if held == sent {
                continue;
            }
            for prefix in prefixes {
                next.values.remove(&format!("{prefix}_{option}"));
            }
        }
        if object.contains_key(SAVED_DISPLAY_LAYOUTS_KEY)
            && let Some(raw) = next.values.get(SAVED_DISPLAY_LAYOUTS_KEY)
        {
            let parsed = parse_saved_display_layouts(raw).map_err(anyhow::Error::msg)?;
            if parsed.is_empty() {
                next.values.remove(SAVED_DISPLAY_LAYOUTS_KEY);
            } else {
                next.values.insert(
                    SAVED_DISPLAY_LAYOUTS_KEY.to_owned(),
                    serde_json::to_string(&parsed)?,
                );
            }
        }
        // Only what changes is checked: a value the file already had (the
        // host reads it leniently) must not block every other save.
        let changed = |key: &str| object.contains_key(key) && next.values.contains_key(key);
        catalog_gen::validate_changed(&next, &|key| changed(key) && !linux_encoder(&next, key))?;
        extra_validate(&next, &changed)?;
        // The default, which 8.2.1 refuses when it is written out: after a way back to it, no Work
        // session and no game on its own desktop would start.
        if unquote(next.get("amd_enforce_hrd", "").trim()) == "auto" {
            next.values.remove("amd_enforce_hrd");
        }
        *self = next;
        Ok(())
    }
    /// Before `keys` are written to sunshine.conf: values the file would not
    /// give back, and settings that would keep the host from starting.
    pub fn check_saved_with<'a>(
        &self,
        keys: impl IntoIterator<Item = &'a String>,
        mut extra_check: impl FnMut(&str, &str) -> Result<()>,
    ) -> Result<()> {
        for key in keys {
            let key = current_name(key);
            let Some(value) = self.values.get(key) else {
                continue;
            };
            // '#' starts a comment and a value opening [ or { runs until it
            // closes, so such a value would be cut short, or swallow the
            // settings after it, on the next start. Check syntax as written
            // without re-folding against missing sibling keys.
            let expected = value.lines().map(str::trim).collect::<Vec<_>>().join("\n");
            let (stored, _) = Self::parse_names_as_written(&format!("{key} = {value}\n"))?;
            if stored.values.get(key).map(String::as_str) != Some(expected.trim()) {
                bail!(
                    "{key} cannot be saved: in the configuration file # starts a comment and a value opening [ or {{ has to close it"
                );
            }
            let value = unquote(value.trim());
            if key == "gamescope_steam_profile"
                && !value.is_empty()
                && !super::valid_folder_id(value)
            {
                bail!(
                    "Use a Steam profile name with up to 64 letters, numbers, underscores or hyphens."
                );
            }
            if key == "bind_address" && value.parse::<std::net::IpAddr>().is_err() {
                bail!("bind_address must be an IP address of this PC, or blank for all of them");
            }
            if key == "log_path"
                && (value.ends_with(['\\', '/'])
                    || (Path::new(value).is_absolute() && Path::new(value).is_dir()))
            {
                bail!("log_path must name a file, not a folder");
            }
            if matches!(
                key,
                "log_path" | "file_state" | "credentials_file" | "file_apps" | "cert" | "pkey"
            ) && is_hooks_file_name(value)
            {
                bail!("{key} cannot point to hooks.json");
            }
            extra_check(key, value)?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn update(
        &mut self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        self.update_with(object, |_, _| Ok(()))
    }
    #[cfg(test)]
    pub(crate) fn check_saved<'a>(&self, keys: impl IntoIterator<Item = &'a String>) -> Result<()> {
        self.check_saved_with(keys, |_, _| Ok(()))
    }
}

/// Matches `hooks.json` case-insensitively after stripping Windows trailing
/// dots, spaces, and NTFS alternate data stream suffixes (`::$DATA`).
fn is_hooks_file_name(path: &str) -> bool {
    let base = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let stem = base
        .split(':')
        .next()
        .unwrap_or(base)
        .trim_end_matches(['.', ' ']);
    stem.eq_ignore_ascii_case("hooks.json")
}

#[cfg(test)]
mod hooks_guard_tests {
    use super::*;

    #[test]
    fn config_refuses_location_keys_pointing_to_hooks_json_variants() {
        let mut cfg = Config::default();
        for variant in [
            "hooks.json",
            "HOOKS.JSON",
            "hooks.json.",
            "hooks.json ",
            "hooks.json::$DATA",
            r"C:\ProgramData\Butterpollo\config\hooks.json.",
        ] {
            for key in [
                "log_path",
                "file_state",
                "credentials_file",
                "file_apps",
                "cert",
                "pkey",
            ] {
                cfg.values.insert(key.into(), variant.into());
                let err = cfg.check_saved([&key.to_owned()]).unwrap_err();
                assert!(
                    err.to_string().contains("hooks.json"),
                    "{key}={variant:?}: {err}"
                );
                cfg.values.remove(key);
            }
        }
    }
}
