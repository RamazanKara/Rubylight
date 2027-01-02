//! The host configuration: `sunshine.conf`-compatible `key = value` settings,
//! typed accessors with Vibepollo's defaults, per-app and per-client overrides,
//! and the port layout derived from the base port.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

mod catalog_gen {
    include!(concat!(env!("OUT_DIR"), "/catalog_gen.rs"));
}
mod display_layouts;
mod display_sizes;
mod retired_gen {
    include!(concat!(env!("OUT_DIR"), "/retired_gen.rs"));
}
mod save;
mod settings30;
mod swap_chain;
mod types;
pub use catalog_gen::{DEFAULT_VOICE_CHAT_APPS, HARDWARE_METRICS, RESTART_KEYS};
pub use display_layouts::{
    MAX_SAVED_DISPLAY_LAYOUTS, MAX_SAVED_LAYOUT_DISPLAYS, MAX_SAVED_LAYOUT_NAME_CHARS,
    SAVED_DISPLAY_LAYOUTS_KEY, SavedDisplayLayout, SavedDisplaySlot, parse_saved_display_layouts,
};
pub use display_sizes::{DisplaySize, parse_display_sizes};
pub use settings30::{DisplayAdjust, SETTINGS_30, TouchMode};
pub use swap_chain::{DIRECT_CONVERSION, SwapChainChoice, VIRTUAL_DISPLAY_D3D12};
pub use types::{
    BitrateAdaptation, DSU_DEFAULT_PORT, FEC_MAX_PERCENTAGE, KeyboardLayoutSetting,
    MAX_STREAM_RESOLUTION, MAX_STREAM_RESOLUTION_NATIVE, MAX_STREAM_RESOLUTION_RANGE,
    MIC_PORT_OFFSET, PacketPacing, Ports, PrivacyCurtainMode, QuickSuspendMode,
    RemoteTakeoverConfirm, RemoveRemoteMonitor, UpdatesMode, WEBRTC_MEDIA_PORT, WEBRTC_PORT,
    console_host, console_host_for, console_url, parse_console_bind, parse_klid,
    parse_max_stream_resolution, parse_resolution,
};

mod folders;
mod overrides;
mod retired;
mod text;
mod values;
use folders::parse_shared_folders;
pub use folders::{SharedFolderConfig, valid_folder_id, valid_folder_root};
pub use overrides::override_allowed;
use retired::retirement;
pub use retired::{
    AUTO_DUALSENSE_FEATURES, AUTO_UPDATE, BACKGROUND_MODE_KEY, BITRATE_ADAPTATION,
    DD_ACTIVATE_VIRTUAL_DISPLAY, DD_DISCONNECT_BEHAVIOR, DD_RESTORE_HOTKEY,
    DD_RESTORE_HOTKEY_MODIFIERS, DD_REVERT_ON_DISCONNECT, DEVICE_OVERRIDES_CONFIG,
    DEVICE_OVERRIDES_SETTING, FOLDED_KEYS, HDR_OPTION, HDR_REQUEST, HOST_PACING,
    LIBRARY_SYNC_OPTIONS, LINK_RATE, MOTION_AS_DS4, NVENC_HIGH_REFRESH, NVENC_TWOPASS, PACING_RATE,
    PACKET_PACING, REMOTE_CLIENT_DISCONNECT, REMOTE_CONFIRM_REPLACE, REMOTE_STREAM_END,
    REMOTE_TAKEOVER_CONFIRM, REMOTE_TERMINATE_FIRST, REMOVE_REMOTE_MONITOR, REMOVED_APP_KEYS,
    REMOVED_KEYS, REMOVED_PREFIXES, RENAMED_APP_SWITCHES, RENAMED_KEYS, RETIRED_SETTINGS,
    RETIRED_VALUES, Retired, RetiredSetting, TOUCHPAD_AS_DS4, UPDATE_CHECK_INTERVAL, UPDATES,
    VIRTUAL_DISPLAY_MODE, WIRELESS_PACING, current_name, fold_activate_virtual_display,
    fold_activate_virtual_display_decided, fold_auto_dualsense, fold_auto_dualsense_decided,
    fold_bitrate_adaptation, fold_bitrate_adaptation_decided, fold_disconnect_behavior,
    fold_library_sync, fold_nvenc_twopass, fold_nvenc_twopass_decided, fold_packet_pacing,
    fold_packet_pacing_decided, fold_remote_takeover_confirm, fold_remote_takeover_confirm_decided,
    fold_remove_remote_monitor, fold_remove_remote_monitor_decided, fold_restore_hotkey,
    fold_updates, folded_activate_virtual_display_below, folded_auto_dualsense,
    folded_auto_dualsense_below, folded_bitrate_adaptation, folded_bitrate_adaptation_below,
    folded_disconnect_behavior, folded_hdr, folded_in_layer, folded_nvenc_twopass,
    folded_packet_pacing, folded_packet_pacing_below, folded_remote_takeover_confirm,
    folded_remote_takeover_confirm_below, folded_remove_remote_monitor,
    folded_remove_remote_monitor_below, folded_restore_hotkey, folded_updates,
    holds_retired_settings, migrate_app, migrate_overrides, predates_7_0_migrations, removed,
    replace_retired, replacement, retired_background_mode, retired_encoder,
    retired_frame_generation, retired_name, retired_warning,
};
use text::{bracket_depth, decode, strip_comment};
pub use values::{
    fallback, first_report, invalid, number_text, parse_boolean, parse_integer, parse_time_of_day,
    refused, unquote,
};

/// How long a display waits for a device whose connection was lost, unless the user chose how
/// long displays stay. As long as Nightjar tries to come back
/// (`WINDOW_MS` in `client/protocol/policy/src/recovery.rs`).
pub const LOST_CONNECTION_HOLD: std::time::Duration = std::time::Duration::from_secs(60);

/// Default global panic kill-switch hotkey for MCP computer use.
pub const DEFAULT_MCP_PANIC_HOTKEY: &str = "Ctrl+Alt+Esc";

/// Fail-closed MCP computer-use guardrail settings read from [`Config`].
///
/// Mirrors `rubylight_native_api::mcp_ipc::AgentGuardConfig` without adding a
/// dependency on `rubylight-native-api` to `butterpollo-config`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpGuardSettings {
    pub enabled: bool,
    pub require_session_approval: bool,
    pub panic_hotkey: String,
    pub human_takeover_cooldown_ms: u64,
    pub max_actions_per_sec: u32,
    pub stuck_key_timeout_ms: u64,
    pub prefer_spectator_virtual_display: bool,
}

impl Default for McpGuardSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            require_session_approval: true,
            panic_hotkey: DEFAULT_MCP_PANIC_HOTKEY.to_owned(),
            human_takeover_cooldown_ms: 5_000,
            max_actions_per_sec: 10,
            stuck_key_timeout_ms: 5_000,
            prefer_spectator_virtual_display: true,
        }
    }
}

/// Retain all keys, including extension keys a newer UI or client may write.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    pub values: BTreeMap<String, String>,
}
impl Config {
    /// Read `sunshine.conf` as Vibepollo does, so an imported file never stops
    /// the host: a line without `=` or with an unusable key is skipped with a
    /// warning, characters before a key (a UTF-8 byte order mark) are dropped,
    /// the first of duplicate keys wins and an empty value keeps the default.
    /// `#` starts a comment outside quotes, and a value opening `[` or `{`
    /// continues until its brackets close. A setting saved under an earlier
    /// name is read under its current one (`RENAMED_KEYS`).
    pub fn parse(text: &str) -> Result<Self> {
        Ok(Self::parse_retiring(text)?.0)
    }
    /// `parse`, and the retired values it replaced (`RETIRED_VALUES`,
    /// `RETIRED_SETTINGS`).
    pub fn parse_retiring(text: &str) -> Result<(Self, Vec<Retired>)> {
        let (mut config, retired) = Self::parse_names_as_written(text)?;
        config.rename_keys(&retired);
        Ok((config, retired))
    }
    fn parse_names_as_written(text: &str) -> Result<(Self, Vec<Retired>)> {
        let mut values = BTreeMap::new();
        let mut retired = Vec::new();
        let mut lines = text.lines();
        // Lazily materialize `raw_lines` and `BracketIndex` only if linear lookahead
        // exhausts its small budget (e.g. adversarial files with many unclosed `[`/`{`).
        let mut raw_lines: Vec<&str> = Vec::new();
        let mut bracket_index: Option<BracketIndex> = None;
        let mut linear_budget = 128usize;
        let mut line_index = 0usize;
        loop {
            let raw = if bracket_index.is_some() {
                if line_index >= raw_lines.len() {
                    break;
                }
                raw_lines[line_index]
            } else {
                let Some(next_raw) = lines.next() else {
                    break;
                };
                next_raw
            };
            let number = line_index + 1;
            line_index += 1;
            if raw.contains('\0') {
                tracing::warn!(line = number, "configuration line contains NUL; skipped");
                continue;
            }
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                tracing::warn!(line = number, "configuration line has no '='; skipped");
                continue;
            };
            let key = key
                .trim()
                .trim_start_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
            let trimmed_value = value.trim();
            let mut value: std::borrow::Cow<'_, str> = std::borrow::Cow::Borrowed(trimmed_value);
            if trimmed_value.starts_with(['[', '{']) {
                let d0 = i64::from(bracket_depth(trimmed_value));
                if d0 < 0 {
                    tracing::warn!(
                        line = number,
                        key,
                        "configuration list is not closed; skipped"
                    );
                    continue;
                }
                if d0 > 0 {
                    let mut closed = false;
                    if bracket_index.is_none() && linear_budget > 0 {
                        let mut probe = lines.clone();
                        let mut depth = d0;
                        let mut scanned = 0usize;
                        let mut hit_nul = false;
                        let mut hit_eof = false;
                        while scanned < linear_budget {
                            let Some(next) = probe.next() else {
                                hit_eof = true;
                                break;
                            };
                            scanned += 1;
                            if next.contains('\0') {
                                hit_nul = true;
                                break;
                            }
                            depth += i64::from(bracket_depth(strip_comment(next)));
                            if depth <= 0 {
                                break;
                            }
                        }
                        linear_budget = linear_budget.saturating_sub(scanned);
                        if hit_nul {
                            tracing::warn!(
                                line = number,
                                key,
                                "configuration list continuation contains NUL; skipped"
                            );
                            continue;
                        }
                        if hit_eof || depth < 0 {
                            tracing::warn!(
                                line = number,
                                key,
                                "configuration list is not closed; skipped"
                            );
                            continue;
                        }
                        if depth == 0 {
                            let mut combined = String::from(trimmed_value);
                            for _ in 0..scanned {
                                let next = lines.next().expect("probed line exists");
                                combined.push('\n');
                                combined.push_str(strip_comment(next).trim());
                            }
                            line_index += scanned;
                            value = std::borrow::Cow::Owned(combined);
                            closed = true;
                        }
                    }
                    if !closed {
                        let index = bracket_index.get_or_insert_with(|| {
                            raw_lines = text.lines().collect();
                            BracketIndex::new(&raw_lines)
                        });
                        let Some((end_line, final_depth)) = index.find_close(line_index, d0) else {
                            if index.hits_nul_before_eof(line_index) {
                                tracing::warn!(
                                    line = number,
                                    key,
                                    "configuration list continuation contains NUL; skipped"
                                );
                            } else {
                                tracing::warn!(
                                    line = number,
                                    key,
                                    "configuration list is not closed; skipped"
                                );
                            }
                            continue;
                        };
                        if final_depth != 0 {
                            tracing::warn!(
                                line = number,
                                key,
                                "configuration list is not closed; skipped"
                            );
                            continue;
                        }
                        let mut combined = String::from(trimmed_value);
                        for &next in &raw_lines[line_index..=end_line] {
                            combined.push('\n');
                            combined.push_str(strip_comment(next).trim());
                        }
                        line_index = end_line + 1;
                        value = std::borrow::Cow::Owned(combined);
                    }
                }
            }
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                tracing::warn!(line = number, key, "invalid configuration key; skipped");
                continue;
            }
            if value.is_empty() {
                continue;
            }
            // A removed setting that still carries a value is reported like a
            // retired value (and scrubbed when the host writes the file back),
            // so a hand-edited or imported profile does not lose it silently.
            if removed(key) {
                let value = value.into_owned();
                tracing::warn!(key, value, "removed configuration key ignored");
                retired.push(Retired {
                    key: key.to_owned(),
                    value,
                    current: "",
                    reason: "the setting was removed in an earlier release and is no longer read",
                });
                continue;
            }
            if values.contains_key(key) {
                tracing::warn!(
                    line = number,
                    key,
                    "configuration key repeated; the first value is used"
                );
                continue;
            }
            // The console then shows, and the next save writes, the
            // replacement.
            let final_value = if let Some((current, reason)) = retirement(key, &value) {
                let old_value = value.into_owned();
                tracing::info!(
                    key,
                    retired = old_value,
                    current,
                    "retired setting value replaced"
                );
                retired.push(Retired {
                    key: key.to_owned(),
                    value: old_value,
                    current,
                    reason,
                });
                current.to_owned()
            } else {
                swap_chain::saved(key, &value).map_or_else(|| value.into_owned(), str::to_owned)
            };
            values.insert(key.to_owned(), final_value);
        }
        Ok((Self { values }, retired))
    }
    /// Move settings found under an earlier name to their current one. When
    /// both names are set the current one is what the host has read, so it
    /// stays and the earlier one is dropped. The file keeps the earlier name
    /// until the console next saves, which writes every setting under the
    /// name it is held under here.
    fn rename_keys(&mut self, retired: &[Retired]) {
        self.fold_assistant();
        if self.values.is_empty() {
            return;
        }
        // Whether a pre-7.0 release wrote this file, before its old names go.
        // Only keys retired before v7.0.0 trigger pre-7.0 library sync and minimum QP migrations,
        // so v7.0.x files holding 7.1+-retired keys keep their settings. Include removed keys
        // already moved to `retired` during parsing (e.g. `experimental_packed_444`).
        let pre_7_0_file = predates_7_0_migrations(&self.values)
            || retired
                .iter()
                .any(|entry| retired::is_pre_7_0_retired_key(&entry.key));
        for &(old, new) in RENAMED_KEYS {
            if let Some(value) = self.values.remove(old)
                && !self.values.contains_key(new)
            {
                self.values.insert(new.to_owned(), value);
            }
        }
        // Each launcher's sync options fold into the shared Library sync
        // settings; a launcher that differs keeps its key as an override.
        fold_library_sync(&mut self.values, pre_7_0_file);
        retired::fold_min_qp_values(&mut self.values, pre_7_0_file);
        if let Some(request) = self.values.remove(HDR_REQUEST)
            && let Some(folded) = folded_in_layer(
                self.values.get(HDR_OPTION).map_or("auto", String::as_str),
                &request,
            )
        {
            self.values.insert(HDR_OPTION.to_owned(), folded.to_owned());
        }
        // The two bitrate switches fold into Adaptive bitrate; a value
        // already saved under it wins.
        let link = self.values.remove(retired::LINK_RATE);
        let congestion = self.values.remove(retired::CONGESTION);
        if let Some(folded) = folded_bitrate_adaptation(link.as_deref(), congestion.as_deref())
            && !self.values.contains_key(BITRATE_ADAPTATION)
        {
            self.values
                .insert(BITRATE_ADAPTATION.to_owned(), folded.to_owned());
        }
        // Force virtual display folds into virtual_display_mode when unset or disabled.
        let activate_virtual = self.values.remove(DD_ACTIVATE_VIRTUAL_DISPLAY);
        if let Some(folded) = folded_activate_virtual_display_below(
            activate_virtual.as_deref(),
            self.values.get(VIRTUAL_DISPLAY_MODE).map(String::as_str),
            None,
        ) {
            self.values
                .insert(VIRTUAL_DISPLAY_MODE.to_owned(), folded.to_owned());
        }
        // Display restore hotkey modifiers fold into the single hotkey chord string.
        let restore_mods = self.values.remove(DD_RESTORE_HOTKEY_MODIFIERS);
        if let Some(folded) = folded_restore_hotkey(
            self.values.get(DD_RESTORE_HOTKEY).map(String::as_str),
            restore_mods.as_deref(),
        ) {
            self.values.insert(DD_RESTORE_HOTKEY.to_owned(), folded);
        }
        // Motion and touchpad DualSense switches fold into auto_dualsense_features.
        let motion = self.values.remove(MOTION_AS_DS4);
        let touchpad = self.values.remove(TOUCHPAD_AS_DS4);
        if let Some(folded) = folded_auto_dualsense(motion.as_deref(), touchpad.as_deref())
            && !self.values.contains_key(AUTO_DUALSENSE_FEATURES)
        {
            self.values
                .insert(AUTO_DUALSENSE_FEATURES.to_owned(), folded.to_string());
        }
        // NVENC high refresh mode folds into nvenc_twopass = below_120 unless
        // nvenc_twopass or lowest_latency already decides two-pass mode.
        let high_refresh = self.values.remove(NVENC_HIGH_REFRESH);
        if let Some(folded) = folded_nvenc_twopass(
            high_refresh.as_deref(),
            self.values.get(NVENC_TWOPASS).map(String::as_str),
            self.values.get("stream_preset").map(String::as_str),
        ) {
            self.values
                .insert(NVENC_TWOPASS.to_owned(), folded.to_owned());
        }
        // Remote takeover confirmation switches fold into remote_takeover_confirm.
        let terminate_first = self.values.remove(REMOTE_TERMINATE_FIRST);
        let confirm_replace = self.values.remove(REMOTE_CONFIRM_REPLACE);
        if let Some(folded) =
            folded_remote_takeover_confirm(terminate_first.as_deref(), confirm_replace.as_deref())
            && !self.values.contains_key(REMOTE_TAKEOVER_CONFIRM)
        {
            self.values
                .insert(REMOTE_TAKEOVER_CONFIRM.to_owned(), folded.to_owned());
        }
        // The pacing rate and the two adaptive pacing switches fold into
        // Packet pacing; a value already saved under it wins.
        let rate = self.values.remove(retired::PACING_RATE);
        let host = self.values.remove(retired::HOST_PACING);
        let wireless = self.values.remove(retired::WIRELESS_PACING);
        if let Some(folded) =
            folded_packet_pacing(rate.as_deref(), host.as_deref(), wireless.as_deref())
            && !self.values.contains_key(PACKET_PACING)
        {
            self.values.insert(PACKET_PACING.to_owned(), folded);
        }
        // The remote monitor's two switches fold into Remove remote monitor;
        // a value already saved under it wins.
        let stream_end = self.values.remove(REMOTE_STREAM_END);
        let client_disconnect = self.values.remove(REMOTE_CLIENT_DISCONNECT);
        if let Some(folded) =
            folded_remove_remote_monitor(stream_end.as_deref(), client_disconnect.as_deref())
            && !self.values.contains_key(REMOVE_REMOTE_MONITOR)
        {
            self.values
                .insert(REMOVE_REMOTE_MONITOR.to_owned(), folded.to_owned());
        }
        // Restore displays on disconnect folds into the disconnect behavior;
        // a value already saved wins.
        let revert = self.values.remove(DD_REVERT_ON_DISCONNECT);
        if let Some(folded) = folded_disconnect_behavior(revert.as_deref())
            && !self.values.contains_key(DD_DISCONNECT_BEHAVIOR)
        {
            self.values
                .insert(DD_DISCONNECT_BEHAVIOR.to_owned(), folded.to_owned());
        }
        // Install updates automatically and an interval of 0 fold into
        // Updates; a value already saved under it wins.
        let auto_update = self.values.remove(AUTO_UPDATE);
        let folded = folded_updates(
            self.values.get(UPDATE_CHECK_INTERVAL).map(String::as_str),
            auto_update.as_deref(),
        );
        if let Some(folded) = folded {
            if folded == "off" {
                self.values.remove(UPDATE_CHECK_INTERVAL);
            }
            if !self.values.contains_key(UPDATES) {
                self.values.insert(UPDATES.to_owned(), folded.to_owned());
            }
        }
    }
    pub fn load(path: &Path) -> Result<Self> {
        Ok(Self::load_retiring(path)?.0)
    }
    /// `load`, and the retired values it replaced. The host writes the
    /// replacements back and warns once, so the next start is quiet.
    pub fn load_retiring(path: &Path) -> Result<(Self, Vec<Retired>)> {
        match std::fs::read(path) {
            Ok(bytes) => Self::parse_retiring(&decode(&bytes))
                .with_context(|| format!("reading {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(e.into()),
        }
    }
    /// The value of `key`, or `default` when it is unset or empty.
    pub fn get<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.values
            .get(key)
            .map(String::as_str)
            .filter(|v| !unquote(v.trim()).trim().is_empty())
            .unwrap_or(default)
    }
    /// Whether a host started with `other` reads the same for `key`, one of [`RESTART_KEYS`]: a
    /// default counts as itself whether it is saved or not, however it is spelled.
    pub fn starts_like(&self, other: &Self, key: &str) -> bool {
        let default = catalog_gen::RESTART_DEFAULTS
            .iter()
            .find_map(|&(known, default)| (known == key).then_some(default))
            .unwrap_or_default();
        let read = |config: &Self| {
            let text = unquote(config.get(key, default).trim()).trim().to_owned();
            // As `boolean` and `integer` read it: what they refuse is the default.
            if matches!(default, "true" | "false") {
                parse_boolean(&text).map_or(default.to_owned(), |on| on.to_string())
            } else if parse_integer(default).is_some() {
                parse_integer(&text).map_or(default.to_owned(), |number| number.to_string())
            } else {
                text
            }
        };
        read(self) == read(other)
    }
    pub fn boolean(&self, key: &str, default: bool) -> bool {
        let Some(value) = self.values.get(key).filter(|v| !v.trim().is_empty()) else {
            return default;
        };
        parse_boolean(value).unwrap_or_else(|| {
            invalid(key, value);
            default
        })
    }
    /// Whether a disconnected device's display is kept while its app runs
    /// (`dd_disconnect_behavior=keep_while_paused`) instead of restored after
    /// the restore delay (`restore`, the default). An unknown value reads as
    /// `restore`.
    pub fn keeps_display_while_paused(&self) -> bool {
        let value = self.get(DD_DISCONNECT_BEHAVIOR, "restore");
        let s = unquote(value.trim());
        if s.eq_ignore_ascii_case("keep_while_paused") {
            true
        } else if s.eq_ignore_ascii_case("restore") {
            false
        } else {
            invalid(DD_DISCONNECT_BEHAVIOR, value);
            false
        }
    }
    /// How long a disconnected stream's display or idle audio route stays
    /// retained before reverting (`dd_config_revert_delay`, default 3 s,
    /// at most 30 days).
    pub fn dd_config_revert_delay(&self) -> std::time::Duration {
        const MAX_DELAY_MS: i64 = 30 * 24 * 60 * 60 * 1000;
        std::time::Duration::from_millis(
            self.integer("dd_config_revert_delay", 3000)
                .clamp(0, MAX_DELAY_MS) as u64,
        )
    }
    /// How long a disconnected stream may keep its display. Exclusive layouts
    /// must release even when an older profile disables restoration: otherwise
    /// the local user's physical displays can remain off for hours. Keeping the
    /// monitors off while paused (`dd_hold_layout_while_paused`, which no older
    /// profile carries) is the user's choice to keep them off: such a layout keeps
    /// its display as long as an ordinary one would (issue #92).
    pub fn display_disconnect_delay(&self, exclusive: bool) -> Option<std::time::Duration> {
        let forced = exclusive && !self.boolean("dd_hold_layout_while_paused", false);
        if forced || !self.keeps_display_while_paused() {
            Some(self.dd_config_revert_delay())
        } else {
            let seconds = self
                .integer("dd_paused_virtual_display_timeout_secs", 7200)
                .max(0);
            (seconds != 0).then(|| std::time::Duration::from_secs(seconds as u64))
        }
    }
    /// [`Self::display_disconnect_delay`] for a device whose connection was lost: at least
    /// [`LOST_CONNECTION_HOLD`], so that it finds its game's display when it comes back. A
    /// `dd_config_revert_delay` someone chose stays as it is, and so does a shorter time for
    /// paused displays where those are kept.
    pub fn display_lost_delay(&self, exclusive: bool) -> Option<std::time::Duration> {
        let delay = self.display_disconnect_delay(exclusive)?;
        let chosen = self
            .values
            .get("dd_config_revert_delay")
            .is_some_and(|value| !value.trim().is_empty());
        if chosen {
            return Some(delay);
        }
        let paused = if self.keeps_display_while_paused() {
            self.display_disconnect_delay(false)
        } else {
            None
        };
        let hold = paused.map_or(LOST_CONNECTION_HOLD, |time| time.min(LOST_CONNECTION_HOLD));
        Some(delay.max(hold))
    }
    /// Packet pacing: `auto` (the default: adaptive pacing for a client that
    /// reports a Wi-Fi or cellular route on H.264, HEVC and AV1), `always`
    /// (every client and codec, PyroWave included), `none`, `off` (slower on
    /// Wi-Fi only, see [`PacketPacing::Off`]), or a fixed rate in kbps. An unreadable value is reported and reads as `auto`; a rate
    /// of 0 or below is no rate, as the earlier pacing limit read it.
    pub fn packet_pacing(&self) -> PacketPacing {
        let value = self.get(PACKET_PACING, "auto");
        let s = unquote(value.trim());
        if s.eq_ignore_ascii_case("auto") {
            PacketPacing::Auto
        } else if s.eq_ignore_ascii_case("always") {
            PacketPacing::Always
        } else if s.eq_ignore_ascii_case("off") {
            PacketPacing::Off
        } else if s.eq_ignore_ascii_case("none") {
            PacketPacing::Unpaced
        } else {
            match parse_integer(value) {
                Some(rate) if rate > 0 => PacketPacing::Fixed(rate),
                // A rate of 0 or below is no rate, as the earlier pacing
                // limit read it.
                Some(_) => PacketPacing::Auto,
                None => {
                    invalid(PACKET_PACING, value);
                    PacketPacing::Auto
                }
            }
        }
    }
    /// Whether a remote monitor is removed when its stream ends: for
    /// `stream_end`, and for `disconnect`, which removes it then and when the
    /// device disconnects (both earlier switches on removed it at both).
    pub fn removes_remote_monitor_at_stream_end(&self) -> bool {
        self.remove_remote_monitor() != RemoveRemoteMonitor::Never
    }
    /// Whether the stream's packet pacing adapts to the link, by Packet
    /// pacing: `always` for every client on every codec (codec 0-3, PyroWave
    /// included), `auto` for a client that reports a Wi-Fi or cellular route
    /// (`client_wireless`) on H.264, HEVC and AV1 (codec 0-2) while PyroWave
    /// keeps its calibrated-pace policy, and never for `off`, `none` or a fixed rate.
    pub fn adaptive_packet_pacing(&self, codec: u8, client_wireless: bool) -> bool {
        match self.packet_pacing() {
            PacketPacing::Always => codec <= 3,
            PacketPacing::Auto => client_wireless && codec <= 2,
            PacketPacing::Off | PacketPacing::Unpaced | PacketPacing::Fixed(_) => false,
        }
    }
    /// The fixed packet pacing rate in kbps, `None` when Packet pacing is
    /// not a positive rate. A fixed rate owns pacing: adaptive pacing and
    /// the loss latch both stay off.
    pub fn manual_pacing_kbps(&self) -> Option<i64> {
        match self.packet_pacing() {
            PacketPacing::Fixed(rate) => Some(rate),
            _ => None,
        }
    }
    /// Pace like Wi-Fi after a lost keyframe or repeated frame loss. A
    /// manual pacing rate keeps its own policy, an explicit `off` or `none`
    /// disables software pacing, and a stream owned by adaptive pacing uses that.
    pub fn keyframe_loss_pacing(&self, codec: u8, client_wireless: bool) -> bool {
        match self.packet_pacing() {
            PacketPacing::Off | PacketPacing::Unpaced | PacketPacing::Fixed(_) => false,
            PacketPacing::Always => codec > 3,
            PacketPacing::Auto => !(client_wireless && codec <= 2),
        }
    }
    /// Whether a wired H.264, HEVC, or AV1 stream under `PacketPacing::Auto`
    /// hands packet pacing over to adaptive packet pacing after sustained
    /// client-reported loss (or a remembered lossy route).
    pub fn adaptive_pacing_after_loss(&self, codec: u8, client_wireless: bool) -> bool {
        codec <= 2 && !client_wireless && self.packet_pacing() == PacketPacing::Auto
    }
    /// Lower the encoder bitrate when the link cannot carry the stream:
    /// Adaptive bitrate on, or on with network delay.
    pub fn link_rate_adaptation(&self) -> bool {
        self.bitrate_adaptation() != BitrateAdaptation::Off
    }
    /// Packet-level congestion control from the client's arrival feedback: Adaptive bitrate's
    /// `delay` (not the default until the A/B decides).
    pub fn congestion_control(&self) -> bool {
        self.bitrate_adaptation() == BitrateAdaptation::Delay
    }
    /// An integer setting; Vibepollo also writes quoted (`"756"`) and
    /// hexadecimal (`0x2a`) values.
    pub fn integer(&self, key: &str, default: i64) -> i64 {
        let Some(value) = self.values.get(key).filter(|v| !v.trim().is_empty()) else {
            return default;
        };
        parse_integer(value).unwrap_or_else(|| {
            invalid(key, value);
            default
        })
    }
    /// A list setting. JSON arrays and Vibepollo's `[a, b]` or `a, b` lists
    /// are accepted; numbers are returned as written.
    pub fn list(&self, key: &str) -> Vec<String> {
        let Some(value) = self.values.get(key) else {
            return Vec::new();
        };
        if let Ok(serde_json::Value::Array(items)) = serde_json::from_str(value) {
            return items
                .into_iter()
                .map(|item| match item {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                })
                .filter(|s| !s.trim().is_empty())
                .collect();
        }
        let inner = value.trim();
        let inner = inner.strip_prefix('[').unwrap_or(inner);
        let inner = inner.strip_suffix(']').unwrap_or(inner);
        let mut items = Vec::new();
        let (mut depth, mut quote, mut start) = (0i32, false, 0);
        for (i, c) in inner.char_indices() {
            match c {
                '"' => quote = !quote,
                '[' | '{' if !quote => depth += 1,
                ']' | '}' if !quote => depth -= 1,
                ',' if !quote && depth == 0 => {
                    items.push(&inner[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        items.push(&inner[start..]);
        items
            .into_iter()
            .map(|item| unquote(item.trim()).to_owned())
            .filter(|item| !item.is_empty())
            .collect()
    }
    /// `virtual_display_mode`; unset, it is per client where the OS ships the
    /// IddCx the driver needs (`os_gate::virtual_display`, Windows 11 23H2 and
    /// later) and disabled before that, as Vibepollo does on Windows 10.
    pub fn virtual_display_mode(&self, windows_11: bool) -> &str {
        unquote(
            self.get(
                "virtual_display_mode",
                if windows_11 { "per_client" } else { "disabled" },
            )
            .trim(),
        )
        .trim()
    }
    /// `max_stream_resolution`: the host-wide cap on the picture every stream
    /// is encoded at, `None` for `native` (the default), which codes what each
    /// device asks for. A value the console would refuse is reported and
    /// behaves as native.
    pub fn max_stream_resolution(&self) -> Option<(u32, u32)> {
        let value = self.get(MAX_STREAM_RESOLUTION, MAX_STREAM_RESOLUTION_NATIVE);
        parse_max_stream_resolution(value)
            .inspect_err(|_| invalid(MAX_STREAM_RESOLUTION, value))
            .ok()
            .flatten()
    }
    /// `virtual_display_sizes`: the player's own sizes for the virtual display. An entry the
    /// console would refuse is reported and left out.
    pub fn virtual_display_sizes(&self) -> Vec<DisplaySize> {
        display_sizes::readable(&self.list("virtual_display_sizes"))
    }
    pub fn log_level(&self) -> &'static str {
        let s = unquote(self.get("min_log_level", "info").trim()).trim();
        if s == "0" || s.eq_ignore_ascii_case("verbose") || s.eq_ignore_ascii_case("trace") {
            "trace"
        } else if s == "1" || s.eq_ignore_ascii_case("debug") {
            "debug"
        } else if s == "2" || s.eq_ignore_ascii_case("info") {
            "info"
        } else if s == "3" || s.eq_ignore_ascii_case("warning") || s.eq_ignore_ascii_case("warn") {
            "warn"
        } else if s == "4"
            || s == "5"
            || s.eq_ignore_ascii_case("error")
            || s.eq_ignore_ascii_case("fatal")
        {
            "error"
        } else if s == "6" || s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("off") {
            "off"
        } else {
            "info"
        }
    }
    /// The base port. An out-of-range port is ignored, as in Vibepollo.
    pub fn port(&self) -> Result<u16> {
        let n = self.integer("port", 47989);
        if !PORTS.contains(&n) {
            invalid("port", self.get("port", ""));
            return Ok(47989);
        }
        Ok(n as u16)
    }
    pub fn ports(&self) -> Result<Ports> {
        Ok(Ports::from_base(self.port()?))
    }
    /// The PyroWave error-correction share, in percent: follows `fec_percentage`,
    /// as for every codec.
    pub fn pyrowave_fec_percentage(&self) -> i64 {
        self.integer("fec_percentage", 20)
    }
    /// Seconds between automatic update checks (`update_check_interval`, a
    /// day unless set); 0 or less is no check, as is Updates `off`.
    pub fn update_check_interval(&self) -> i64 {
        if self.updates() == UpdatesMode::Off {
            0
        } else {
            self.integer(UPDATE_CHECK_INTERVAL, 86400)
        }
    }
    /// `update_check_time`: the time of day (`HH:MM` on this PC's clock) of
    /// the daily automatic update check, as seconds after midnight. `None`
    /// when it is unset, and for text that is not a time (reported once):
    /// the check then follows `update_check_interval`.
    pub fn update_check_time(&self) -> Option<u32> {
        let value = self
            .values
            .get("update_check_time")
            .filter(|v| !v.trim().is_empty())?;
        let time = parse_time_of_day(value);
        if time.is_none() {
            invalid("update_check_time", value);
        }
        time
    }
    /// `keyboard_layout`: `client` (the default, the layout the device reports
    /// in 0x553E), `us` or an 8-hex-digit Windows layout id such as `00000407`.
    /// The host turns a device's keys into scan codes with it.
    pub fn keyboard_layout(&self) -> KeyboardLayoutSetting {
        match unquote(self.get("keyboard_layout", "client").trim()).trim() {
            "" | "client" => KeyboardLayoutSetting::Client,
            "us" => KeyboardLayoutSetting::Us,
            other => match parse_klid(other) {
                Some(klid) => KeyboardLayoutSetting::Klid(klid),
                None => {
                    invalid("keyboard_layout", other);
                    KeyboardLayoutSetting::Client
                }
            },
        }
    }
    /// How fast uploads are written while a stream runs, in bytes per
    /// second (`file_transfer_stream_mbps`, 50 by default). 0 or less does
    /// not slow them.
    pub fn file_transfer_stream_rate(&self) -> Option<u64> {
        let mbps = self.integer("file_transfer_stream_mbps", 50);
        (mbps > 0).then(|| (mbps as u64).saturating_mul(125_000))
    }
    /// `shared_folders` (Experimental): a JSON list of id, name and path. A
    /// list that isn't that, repeats or misspells an id, or names a path that
    /// isn't a folder on a drive of this PC is reported, and none is shared.
    pub fn shared_folders(&self) -> Vec<SharedFolderConfig> {
        let value = self.get("shared_folders", "[]");
        match parse_shared_folders(value) {
            Ok(folders) => folders,
            Err(_) => {
                refused(
                    "shared_folders",
                    "[redacted]",
                    "invalid folder configuration",
                );
                Vec::new()
            }
        }
    }
    /// `saved_display_layouts`: named monitor arrangements saved in the
    /// console. An unreadable value is reported and ignored so older or
    /// hand-edited files stay readable.
    pub fn saved_display_layouts(&self) -> Vec<SavedDisplayLayout> {
        let value = self.get(SAVED_DISPLAY_LAYOUTS_KEY, "[]");
        if value.trim().is_empty() {
            return Vec::new();
        }
        match parse_saved_display_layouts(value) {
            Ok(layouts) => layouts,
            Err(error) => {
                refused(SAVED_DISPLAY_LAYOUTS_KEY, value, &error);
                Vec::new()
            }
        }
    }
    /// The DSU (cemuhook) motion server's UDP port when `enable_dsu_server`
    /// is on (off by default). `dsu_server_port` defaults to 26760, Foundation
    /// Sunshine's; a value outside 1024..=65535 is reported and that is used.
    pub fn dsu_server_port(&self) -> Option<u16> {
        self.boolean("enable_dsu_server", false)
            .then(|| self.webrtc_port_setting("dsu_server_port", DSU_DEFAULT_PORT))
    }
    fn webrtc_port_setting(&self, key: &str, default: u16) -> u16 {
        let n = self.integer(key, i64::from(default));
        if !WEBRTC_PORTS.contains(&n) {
            invalid(key, self.get(key, ""));
            return default;
        }
        n as u16
    }
    /// Only migrate the installation file. A later write of an old key cannot
    /// override the new choice or relax the local safeguards.
    fn fold_assistant(&mut self) {
        let had = self.values.contains_key("mcp_allow_requests");
        let mut take = |key: &str| self.values.remove(key).and_then(|v| parse_boolean(&v));
        let control = take("mcp_computer_use_enabled");
        let diagnostics = take("mcp_troubleshooting_enabled");
        let approval = take("mcp_require_session_approval");
        let isolated = take("mcp_spectator_virtual_display");
        let mut changed =
            control.is_some() || diagnostics.is_some() || approval.is_some() || isolated.is_some();
        for (old, new) in [
            ("mcp_panic_hotkey", "mcp_local_shortcut"),
            ("mcp_human_takeover_cooldown_ms", "mcp_local_cooldown"),
            ("mcp_max_actions_per_sec", "mcp_local_rate"),
        ] {
            if let Some(value) = self.values.remove(old)
                && !had
            {
                changed = true;
                self.values.insert(new.into(), value);
            }
        }
        if !changed || had {
            return;
        }
        let (control, diagnostics) = (control.unwrap_or(false), diagnostics.unwrap_or(false));
        self.values.insert(
            "mcp_allow_requests".into(),
            (control && diagnostics).to_string(),
        );
        let notice = u8::from(control != diagnostics) + 2 * u8::from(approval == Some(false));
        if notice != 0 {
            self.values
                .insert("mcp_local_notice".into(), notice.to_string());
        }
        let target = match isolated {
            Some(false) if control => "desktop",
            Some(false) => "ask",
            Some(true) => "isolated",
            None if control => "isolated",
            None => "ask",
        };
        self.values.insert("mcp_local_target".into(), target.into());
    }

    /// Host-wide MCP computer-use safety guardrail settings.
    ///
    /// Defaults are fail-closed: disabled, explicit per-session approval,
    /// `Ctrl+Alt+Esc` panic hotkey, 5000 ms human-takeover cooldown (clamped to
    /// 5000..=60000), 10 actions/s rate limit (clamped to 1..=10), and spectator
    /// virtual display preferred.
    pub fn mcp_guard_settings(&self) -> McpGuardSettings {
        let defaults = McpGuardSettings::default();
        let raw_hotkey = unquote(self.get("mcp_local_shortcut", DEFAULT_MCP_PANIC_HOTKEY)).trim();
        let panic_hotkey = if raw_hotkey.is_empty() {
            defaults.panic_hotkey
        } else {
            raw_hotkey.to_owned()
        };
        let cooldown = self
            .integer(
                "mcp_local_cooldown",
                defaults.human_takeover_cooldown_ms as i64,
            )
            .clamp(5000, 60_000) as u64;
        let max_actions = self
            .integer("mcp_local_rate", i64::from(defaults.max_actions_per_sec))
            .clamp(1, 10) as u32;
        McpGuardSettings {
            enabled: self.boolean("mcp_allow_requests", defaults.enabled),
            require_session_approval: true,
            panic_hotkey,
            human_takeover_cooldown_ms: cooldown,
            max_actions_per_sec: max_actions,
            stuck_key_timeout_ms: defaults.stuck_key_timeout_ms,
            prefer_spectator_virtual_display: self.get("mcp_local_target", "ask") != "desktop",
        }
    }
    pub fn path(&self, key: &str, directory: &Path, default: &str) -> PathBuf {
        let p = PathBuf::from(unquote(self.get(key, default).trim()).trim());
        if p.is_absolute() {
            p
        } else {
            directory.join(p)
        }
    }
}

/// Lazily-built O(N) prefix-sum min-segment-tree for multiline bracket values.
/// Lets unclosed or NUL-interrupted `[`/`{` values fail in O(log N) without O(N^2)
/// backtracking or string allocation.
struct BracketIndex {
    prefix: Vec<i64>,
    next_nul: Vec<usize>,
    size: usize,
    tree: Vec<i64>,
}

impl BracketIndex {
    fn new(raw_lines: &[&str]) -> Self {
        let n = raw_lines.len();
        let mut prefix = Vec::with_capacity(n + 1);
        prefix.push(0i64);
        let mut acc = 0i64;
        for &raw in raw_lines {
            let stripped = strip_comment(raw);
            acc += i64::from(bracket_depth(stripped));
            prefix.push(acc);
        }
        let mut next_nul = vec![n; n + 1];
        let mut nearest = n;
        for i in (0..n).rev() {
            if raw_lines[i].contains('\0') {
                nearest = i;
            }
            next_nul[i] = nearest;
        }
        let len = prefix.len();
        let size = len.next_power_of_two();
        let mut tree = vec![i64::MAX; size * 2];
        tree[size..size + len].copy_from_slice(&prefix);
        for i in (1..size).rev() {
            tree[i] = tree[i * 2].min(tree[i * 2 + 1]);
        }
        Self {
            prefix,
            next_nul,
            size,
            tree,
        }
    }

    fn hits_nul_before_eof(&self, start_line: usize) -> bool {
        let n = self.prefix.len() - 1;
        self.next_nul[start_line] < n
    }

    /// Finds the first line `j` in `start_line..next_nul[start_line]` where
    /// `d0 + prefix[j + 1] - prefix[start_line] <= 0`, returning `(j, final_depth)`.
    fn find_close(&self, start_line: usize, d0: i64) -> Option<(usize, i64)> {
        let end_exclusive = self.next_nul[start_line];
        if start_line >= end_exclusive {
            return None;
        }
        let base = self.prefix[start_line];
        let target = base.saturating_sub(d0);
        // Search prefix indices in [start_line + 1, end_exclusive] (inclusive).
        let idx = self.first_le(1, 0, self.size - 1, start_line + 1, end_exclusive, target)?;
        let final_depth = d0 + (self.prefix[idx] - base);
        Some((idx - 1, final_depth))
    }

    fn first_le(
        &self,
        node: usize,
        lo: usize,
        hi: usize,
        ql: usize,
        qr: usize,
        target: i64,
    ) -> Option<usize> {
        if qr < lo || hi < ql || self.tree[node] > target {
            return None;
        }
        if lo == hi {
            return Some(lo);
        }
        let mid = lo + (hi - lo) / 2;
        self.first_le(node * 2, lo, mid, ql, qr, target)
            .or_else(|| self.first_le(node * 2 + 1, mid + 1, hi, ql, qr, target))
    }
}
/// Base ports whose derived ports (base - 5 to base + 21) are all valid.
const PORTS: std::ops::RangeInclusive<i64> = 1029..=65514;
/// Range a saved WebRTC or DSU port may take.
const WEBRTC_PORTS: std::ops::RangeInclusive<i64> = 1024..=65535;
#[cfg(test)]
mod tests;
