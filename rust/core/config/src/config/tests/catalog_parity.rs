//! Parity and snapshot tests verifying generated tables and typed accessors match `settings.toml`.
use super::*;
use std::collections::BTreeSet;

#[test]
fn config_default_snapshot_covers_all_generated_typed_accessors() {
    let c = Config::default();
    assert!(c.hardware_metrics());
    assert_eq!(c.hardware_metrics_interval(), 1000);
    assert!(c.hdr_dynamic_metadata());
    assert!(c.phase_lock());
    assert!(c.keyboard_follows_focus());
    assert!(!c.text_input_surrounding_text());
    assert!(!c.native_connection());
    assert!(!c.webrtc_server());
    assert!(!c.file_transfer());
    assert!(!c.usb_forwarding());
    assert_eq!(c.usb_max_devices(), 8);
    assert!(!c.usb_network_adapters());
    assert!(c.couch_menu());
    assert_eq!(c.file_transfer_dir(), None);
    assert_eq!(c.file_transfer_max_bytes(), 4096 * 1024 * 1024);
    assert!(c.clipboard_image());
    assert_eq!(c.clipboard_image_max_bytes(), 16 * 1024 * 1024);
    assert_eq!(c.webrtc_port(), WEBRTC_PORT);
    assert_eq!(c.webrtc_media_port(), WEBRTC_MEDIA_PORT);
    assert!(!c.dsu_server_lan());
    assert!(c.enable_remote_monitor());
    assert_eq!(c.remove_remote_monitor(), RemoveRemoteMonitor::Never);
    assert_eq!(c.remote_takeover_confirm(), RemoteTakeoverConfirm::Always);
    assert!(c.auto_dualsense_features());
    assert_eq!(c.bitrate_adaptation(), BitrateAdaptation::On);
    assert_eq!(c.updates(), UpdatesMode::TellMe);
    assert!(c.pen_barrel_roll());
    assert_eq!(c.touch_mode(), TouchMode::Client);
    assert_eq!(c.steam_stick_touch_threshold(), 10);
    assert_eq!(c.touch_sensitivity(), 100);
    assert!(c.touch_gestures());
    assert!(c.client_cursor());
    assert_eq!(c.dd_rotation_option(), DisplayAdjust::Disabled);
    assert_eq!(c.dd_manual_rotation(), 0);
    assert_eq!(c.nucleus_path(), None);
    assert_eq!(c.nucleus_coop_players(), 4);
    assert_eq!(c.game_exit_grace_secs(), 5);
    assert_eq!(c.privacy_curtain_mode(), PrivacyCurtainMode::Off);
    assert!(!c.privacy_curtain_required());
    assert!(!c.gamescope());
    assert!(!c.gamescope_close_steam());
    assert!(!c.steam_big_picture());
    assert!(c.steam_account_return());
    assert_eq!(c.get("steam_account", ""), "");
}

#[test]
fn game_exit_grace_secs_clamps_to_zero_through_sixty() {
    assert_eq!(Config::default().game_exit_grace_secs(), 5);
    assert_eq!(
        Config::parse("game_exit_grace_secs = 0\n")
            .unwrap()
            .game_exit_grace_secs(),
        0
    );
    assert_eq!(
        Config::parse("game_exit_grace_secs = -5\n")
            .unwrap()
            .game_exit_grace_secs(),
        0
    );
    assert_eq!(
        Config::parse("game_exit_grace_secs = 25\n")
            .unwrap()
            .game_exit_grace_secs(),
        25
    );
    assert_eq!(
        Config::parse("game_exit_grace_secs = 120\n")
            .unwrap()
            .game_exit_grace_secs(),
        60
    );
}

/// Strip `#` comments outside double-quoted TOML strings so brackets/quotes in comments are ignored.
fn strip_toml_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let mut in_str = false;
        let mut escaped = false;
        for ch in line.chars() {
            if in_str {
                out.push(ch);
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_str = false;
                }
            } else if ch == '#' {
                break;
            } else {
                if ch == '"' {
                    in_str = true;
                }
                out.push(ch);
            }
        }
        out.push('\n');
    }
    out
}

/// Extract quoted string items from a TOML `[section]` key array (e.g. `hardware_metrics = [...]`).
fn toml_string_array(toml: &str, section: &str, key: &str) -> Vec<String> {
    let header = format!("[{section}]\n");
    let body = toml
        .split(&header)
        .nth(1)
        .and_then(|rest| rest.split("\n[").next())
        .unwrap_or_else(|| panic!("missing [{section}] in settings.toml"));
    let clean = strip_toml_comments(body);
    let prefix = format!("{key} = [");
    let after = clean
        .split(&prefix)
        .nth(1)
        .unwrap_or_else(|| panic!("missing {key} in [{section}]"));
    let mut out = Vec::new();
    let mut depth = 1i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut current = String::new();
    for ch in after.chars() {
        if in_str {
            if escaped {
                current.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                out.push(std::mem::take(&mut current));
                in_str = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    out
}

/// Count inline-table entries (`{ ... }`) inside a TOML `[section]` array key.
fn toml_inline_table_count(toml: &str, section: &str, key: &str) -> usize {
    let header = format!("[{section}]\n");
    let body = toml
        .split(&header)
        .nth(1)
        .and_then(|rest| rest.split("\n[").next())
        .unwrap_or_else(|| panic!("missing [{section}] in settings.toml"));
    let clean = strip_toml_comments(body);
    let prefix = format!("{key} = [");
    let after = clean
        .split(&prefix)
        .nth(1)
        .unwrap_or_else(|| panic!("missing {key} in [{section}]"));
    let mut depth = 1i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut count = 0usize;
    for ch in after.chars() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            '{' if depth == 1 => count += 1,
            _ => {}
        }
    }
    count
}

#[test]
fn generated_tables_match_settings_toml_counts_and_uniqueness() {
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut toml = std::fs::read_to_string(manifest.join("settings.toml"))
        .expect("read settings.toml")
        .replace("\r\n", "\n");
    let split_dir = manifest.join("settings.d");
    if split_dir.is_dir() {
        let mut parts: Vec<_> = std::fs::read_dir(&split_dir)
            .expect("read settings.d")
            .map(|e| e.expect("dir entry").path())
            .filter(|p| p.extension().is_some_and(|e| e == "toml"))
            .collect();
        parts.sort();
        for part in parts {
            toml.push('\n');
            toml.push_str(
                &std::fs::read_to_string(&part)
                    .expect("read settings.d fragment")
                    .replace("\r\n", "\n"),
            );
        }
    }
    let mut toml_keys = BTreeSet::new();
    let mut toml_overrides = BTreeSet::new();
    let mut toml_restarts = BTreeSet::new();
    let mut toml_settings_30 = BTreeSet::new();
    for block in toml.split("\n[[setting]]\n").skip(1) {
        let key = block
            .lines()
            .find_map(|line| line.strip_prefix("key = \"")?.strip_suffix('"'))
            .expect("every [[setting]] block has a key");
        assert!(
            toml_keys.insert(key),
            "duplicate key in settings.toml: {key}"
        );
        if block.lines().any(|line| line == "override_allowed = true") {
            toml_overrides.insert(key);
        }
        if block.lines().any(|line| line == "restart = true") {
            toml_restarts.insert(key);
        }
        if block.lines().any(|line| line == "settings_30 = true") {
            toml_settings_30.insert(key);
        }
    }
    assert_eq!(
        toml_keys.len(),
        super::super::catalog_gen::SETTING_COUNT,
        "settings.toml [[setting]] count drifted from catalog_gen::SETTING_COUNT"
    );

    let generated_overrides: BTreeSet<&str> = super::super::catalog_gen::OVERRIDE_ALLOWED
        .iter()
        .copied()
        .collect();
    assert_eq!(
        generated_overrides.len(),
        super::super::catalog_gen::OVERRIDE_ALLOWED.len()
    );
    assert_eq!(generated_overrides, toml_overrides);
    for key in &generated_overrides {
        assert!(override_allowed(key), "{key}");
        assert!(!retired_name(key), "{key} is retired yet overridable");
    }

    let generated_restarts: BTreeSet<&str> = RESTART_KEYS.iter().copied().collect();
    assert_eq!(generated_restarts.len(), RESTART_KEYS.len());
    assert_eq!(generated_restarts, toml_restarts);

    let generated_30: BTreeSet<&str> = SETTINGS_30.iter().map(|(k, _)| *k).collect();
    assert_eq!(generated_30.len(), SETTINGS_30.len());
    assert_eq!(generated_30, toml_settings_30);

    assert_eq!(
        HARDWARE_METRICS,
        toml_string_array(&toml, "rust", "hardware_metrics")
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
    );
    assert_eq!(
        RETIRED_VALUES.len(),
        toml_inline_table_count(&toml, "retired", "values")
    );
    assert_eq!(
        RENAMED_KEYS.len(),
        toml_inline_table_count(&toml, "retired", "renamed")
    );
    assert_eq!(
        REMOVED_KEYS,
        toml_string_array(&toml, "retired", "removed")
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
    );
    assert_eq!(
        REMOVED_PREFIXES,
        toml_string_array(&toml, "retired", "removed_prefixes")
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
    );
    assert_eq!(
        FOLDED_KEYS,
        toml_string_array(&toml, "retired", "folded")
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
    );
    assert_eq!(
        REMOVED_APP_KEYS,
        toml_string_array(&toml, "retired", "removed_app_keys")
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
    );
    assert_eq!(
        RENAMED_APP_SWITCHES.len(),
        toml_inline_table_count(&toml, "retired", "renamed_app_switches")
    );
}

#[test]
fn generated_restart_keys_match_host_web_config() {
    let web_config = include_str!("../../../../../host/web/src/web/config.rs");
    assert!(
        web_config.contains("use butterpollo_config::config::RESTART_KEYS;"),
        "host/web/src/web/config.rs must reuse butterpollo_config::config::RESTART_KEYS"
    );
    assert!(
        !web_config.contains("const RESTART_KEYS:"),
        "host/web/src/web/config.rs must not keep a duplicate RESTART_KEYS table"
    );
}

#[test]
fn mcp_guard_settings_default_fail_closed_and_clamp_custom_values() {
    let defaults = Config::default().mcp_guard_settings();
    assert!(!defaults.enabled);
    assert!(defaults.require_session_approval);
    assert_eq!(defaults.panic_hotkey, DEFAULT_MCP_PANIC_HOTKEY);
    assert_eq!(defaults.human_takeover_cooldown_ms, 5_000);
    assert_eq!(defaults.max_actions_per_sec, 10);
    assert_eq!(defaults.stuck_key_timeout_ms, 5_000);
    assert!(defaults.prefer_spectator_virtual_display);

    let custom = Config::parse(
        "mcp_computer_use_enabled = true\n\
         mcp_require_session_approval = false\n\
         mcp_panic_hotkey = \"Ctrl+Shift+Esc\"\n\
         mcp_human_takeover_cooldown_ms = 100\n\
         mcp_max_actions_per_sec = 999\n\
         mcp_spectator_virtual_display = false\n",
    )
    .unwrap()
    .mcp_guard_settings();
    assert!(!custom.enabled);
    assert!(custom.require_session_approval);
    assert_eq!(custom.panic_hotkey, "Ctrl+Shift+Esc");
    assert_eq!(custom.human_takeover_cooldown_ms, 5000);
    assert_eq!(custom.max_actions_per_sec, 10);
    assert!(!custom.prefer_spectator_virtual_display);

    let blank_hotkey = Config::parse("mcp_panic_hotkey = \"   \"\n")
        .unwrap()
        .mcp_guard_settings();
    assert_eq!(blank_hotkey.panic_hotkey, DEFAULT_MCP_PANIC_HOTKEY);
}

#[test]
fn steam_stick_touch_accepts_only_whole_percentages_through_thirty() {
    for value in ["0", "2", "10", "30", "-1", "31", "1.5"] {
        let config = Config::parse(&format!("steam_stick_touch_threshold = {value}")).unwrap();
        let valid = value.parse::<u8>().ok().filter(|v| *v <= 30);
        assert_eq!(
            config.validate_catalog_values().is_ok(),
            valid.is_some(),
            "{value}"
        );
        assert_eq!(config.steam_stick_touch_threshold(), valid.unwrap_or(10));
    }
}

#[test]
fn playnite_fullscreen_accepts_automatic_and_saved_booleans() {
    for value in ["auto", "true", "false", "invalid"] {
        let config =
            Config::parse(&format!("playnite_fullscreen_entry_enabled = {value}")).unwrap();
        assert_eq!(config.validate_catalog_values().is_ok(), value != "invalid");
    }
}

#[test]
fn assistant_upgrade_never_widens_access_or_relaxes_limits() {
    for control in [false, true] {
        for diagnostics in [false, true] {
            for approval in [false, true] {
                let cfg = Config::parse(&format!("mcp_computer_use_enabled = {control}\nmcp_troubleshooting_enabled = {diagnostics}\nmcp_require_session_approval = {approval}\nmcp_max_actions_per_sec = 2\nmcp_human_takeover_cooldown_ms = 17500\n")).unwrap();
                let guard = cfg.mcp_guard_settings();
                assert_eq!(guard.enabled, control && diagnostics);
                assert!(guard.require_session_approval);
                assert_eq!(guard.human_takeover_cooldown_ms, 17500);
                assert_eq!(guard.max_actions_per_sec, 2);
                assert_eq!(
                    cfg.integer("mcp_local_notice", 0),
                    i64::from(control != diagnostics) + 2 * i64::from(!approval)
                );
                let reloaded = Config::parse(&format!("{}\nmcp_require_session_approval = false\nmcp_max_actions_per_sec = 40\nmcp_spectator_virtual_display = false", cfg.text())).unwrap();
                assert_eq!(reloaded.values, cfg.values);
            }
        }
    }
}

#[test]
fn an_unused_display_setting_does_not_opt_in_to_the_signed_in_desktop() {
    for old in [
        "",
        "mcp_computer_use_enabled = false",
        "mcp_troubleshooting_enabled = true",
    ] {
        let c = Config::parse(&format!("{old}\nmcp_spectator_virtual_display = false")).unwrap();
        assert_eq!(c.get("mcp_local_target", ""), "ask");
        assert!(!c.mcp_guard_settings().enabled);
    }
    let desktop =
        Config::parse("mcp_computer_use_enabled = true\nmcp_spectator_virtual_display = false")
            .unwrap();
    assert_eq!(desktop.get("mcp_local_target", ""), "desktop");
}
