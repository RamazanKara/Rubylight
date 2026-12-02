//! Generated fallback-console global setting catalog (`Control`, `Setting`, `GRIPS`, `GLOBAL`).
//! Generated from `rust/core/config/settings.toml` by `tools/generated_docs.py`; do not edit by hand.

#[derive(Clone, Copy)]
pub enum Control {
    Bool,
    Choice(&'static [&'static str]),
    Text,
    Number,
    Json,
}

pub struct Setting {
    pub key: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub control: Control,
}

macro_rules! console_settings {
    ($($group:literal => [$($key:literal, $label:literal, $control:expr;)*])*) => {
        &[$($(Setting { key: $key, label: $label, group: $group, control: $control },)*)*]
    };
}

use Control::*;
pub(super) use console_settings;

/// What a back grip can press (`back_grip_*`).
pub const GRIPS: &[&str] = &[
    "none",
    "a",
    "b",
    "x",
    "y",
    "lb",
    "rb",
    "lt",
    "rt",
    "l3",
    "r3",
    "back",
    "start",
    "guide",
    "dpad_up",
    "dpad_down",
    "dpad_left",
    "dpad_right",
    "touchpad",
    "misc",
];

pub const GLOBAL: &[Setting] = console_settings! {
    "App behavior" => [
        "terminate_on_pause", "Close app when last device disconnects", Bool;
        "exit_timeout", "App shutdown timeout (seconds)", Number;
        "quick_suspend", "Quick Suspend", Choice(&["off", "manual"]);
        "launch_curtain", "Launch curtain", Bool;
        "guest_join", "Guest join behavior", Choice(&["off", "ask", "allow"]);
        "guest_permission", "Default guest permissions", Choice(&["view", "controller", "controller-keyboard-mouse"]);
    ]
    "Audio" => [
        "virtual_sink", "Virtual audio device", Text;
        "stream_audio", "Stream audio", Bool;
        "play_audio_on_pc", "Keep PC audio playing while streaming", Bool;
        "audio_passthrough", "Audio passthrough (PCM / Dolby)", Bool;
        "audio_night_mode", "Audio night mode", Bool;
        "audio_headphone_surround", "Headphone surround", Bool;
        "audio_sink_capture_only", "Capture audio without changing default", Bool;
        "auto_capture_sink", "Follow Windows default audio device", Bool;
        "keep_sink_default", "Keep virtual speakers as default", Bool;
        "hold_sink_while_paused", "Keep virtual speakers active while paused", Bool;
        "install_steam_audio_drivers", "Auto-install Steam audio drivers", Bool;
        "stream_mic", "Allow client microphone", Bool;
    ]
    "Displays and HDR" => [
        "virtual_display_layout", "Virtual display layout", Choice(&["exclusive", "extended", "extended_primary", "extended_isolated", "extended_primary_isolated"]);
        "dd_configuration_option", "Physical monitor action", Choice(&["disabled", "verify_only", "ensure_active", "ensure_primary", "ensure_only_display"]);
        "dd_resolution_option", "Display resolution policy", Choice(&["disabled", "auto", "manual"]);
        "dd_manual_resolution", "Fixed resolution (WIDTHxHEIGHT)", Text;
        "dd_refresh_rate_option", "Display refresh rate policy", Choice(&["disabled", "auto", "manual", "prefer_highest"]);
        "dd_manual_refresh_rate", "Fixed refresh rate (Hz)", Number;
        "dd_hdr_option", "Windows HDR mode", Choice(&["auto", "force_on", "force_off", "disabled"]);
        "hdr_peak_brightness", "Virtual display HDR peak brightness (nits)", Number;
        "hdr_dynamic_metadata", "HDR10+ and HDR Vivid dynamic metadata", Bool;
        "hdr_sdr_tone_map", "HDR-to-SDR tone mapping", Bool;
        "hdr_dolby_vision", "Dolby Vision (HEVC / AV1)", Bool;
        "hdr_hlg", "HLG HDR", Bool;
        "dd_disconnect_behavior", "Display action on disconnect", Choice(&["restore", "keep_while_paused"]);
        "dd_config_revert_delay", "Display restore delay (ms)", Number;
        "dd_paused_virtual_display_timeout_secs", "Paused display timeout (seconds, 0 unlimited)", Number;
        "dd_hold_layout_while_paused", "Keep monitors off while paused", Bool;
        "dd_always_restore_from_golden", "Always restore saved monitor layout", Bool;
        "dd_activate_virtual_display", "Force virtual display", Bool;
        "vdd_in_driver_encode", "In-driver virtual display encoding", Bool;
        "dd_virtual_display_scale", "Virtual display scaling (%)", Number;
        "dd_snapshot_exclude_devices", "Displays excluded from layout restore (JSON)", Json;
        "dd_mode_remapping", "Mode substitutions (JSON)", Json;
        "vulkan_hdr_layer", "Vulkan HDR on virtual displays", Bool;
        "virtual_display_hdr_calibration", "Use PC Windows HDR calibration on virtual display", Bool;
        "fallback_mode", "Fallback stream mode (WIDTHxHEIGHTxFPS)", Text;
        "max_stream_resolution", "Max encode resolution (native or WIDTHxHEIGHT)", Text;
    ]
    "Frame generation and limiting" => [
        "frame_limiter_enable", "Limit FPS on physical monitors", Bool;
        "frame_limiter_provider", "Frame limiter provider", Choice(&["auto", "rtss", "none"]);
        "frame_limiter_fps_limit", "Custom FPS cap (0 matches stream)", Number;
        "virtual_display_refresh", "Virtual display refresh rate", Choice(&["legacy", "enabled", "480hz", "fixed-1000hz", "disabled"]);
        "rtss_install_path", "RTSS install folder", Text;
        "rtss_frame_limit_type", "RTSS sync mode", Choice(&["async", "front-edge-sync", "back-edge-sync", "nvidia-reflex"]);
        "rtss_allow_virtual_display_override", "Override RTSS mode on virtual displays", Bool;
    ]
    "Video and capture" => [
        "stream_preset", "Stream preset", Choice(&["lowest_latency", "balanced", "reference"]);
        "adapter_name", "Encoding GPU", Text;
        "adapter_pnp_id", "Encoding GPU device ID", Text;
        "encoder_focus", "Static area sharpening", Choice(&["off", "static", "centre"]);
        "dvr_enabled", "Instant replay & recording (Stream DVR)", Bool;
        "dvr_ring_seconds", "Replay buffer length (seconds)", Number;
        "dvr_quota_gb", "Clips storage limit (GB, 5-500)", Number;
        "dvr_directory", "Clips folder", Text;
        "hevc_mode", "HEVC support (0 auto, 1 off, 2 SDR, 3 HDR)", Number;
        "av1_mode", "AV1 support (0 auto, 1 off, 2 SDR, 3 HDR)", Number;
        "packed_444", "4:4:4 full color for Nightjar", Bool;
        "max_bitrate", "Maximum bitrate (Kbps, 0 unlimited)", Number;
        "limit_framerate", "Lock encoding to launch FPS", Bool;
        "minimum_fps_target", "Static screen resend rate (FPS)", Number;
        "phase_lock", "Display phase lock", Bool;
        "wgc_pacing_smoothing", "Steady fixed-grid pacing", Bool;
        "stream_reconfigure", "Dynamic resolution and FPS changes", Bool;
        "frame_warp", "Allow Frame Warp", Bool;
        "wgc_direct_encoder_input", "Pass GPU capture directly to encoder", Bool;
        "gpu_compute_conversion", "GPU compute color conversion", Bool;
        "idd_push_fence_ring", "GPU fence transport for virtual display", Bool;
        "wgc_slot_aligned_publish", "Sync capture to encode slots", Bool;
        "fec_percentage", "Forward error correction (%)", Number;
        "pyrowave", "Allow PyroWave codec", Bool;
        "pyrowave_critical_fec_percentage", "PyroWave error correction (%)", Number;
        "video_max_batch_size_kb", "Packet burst limit (KiB)", Number;
        "packet_pacing", "Packet pacing (auto, always, off, or Kbps)", Text;
        "keyframe_loss_pacing", "Pace packets after video loss", Bool;
        "bitrate_adaptation", "Adaptive bitrate (off, on, delay)", Choice(&["off", "on", "delay"]);
    ]
    "AMD encoding" => [
        "amd_usage", "AMF encoding profile", Choice(&["auto", "transcoding", "ultralowlatency", "lowlatency", "webcam", "high_quality", "lowlatency_high_quality"]);
        "amd_quality", "AMF quality preset", Choice(&["auto", "speed", "balanced", "quality"]);
        "amd_rc", "AMF rate control", Choice(&["auto", "cqp", "cbr", "vbr_latency", "vbr_peak", "qvbr", "hqvbr", "hqcbr"]);
        "amd_preanalysis", "AMF pre-analysis", Bool;
        "amd_vbaq", "AMF adaptive quantization (VBAQ)", Bool;
        "amd_enforce_hrd", "Enforce HRD buffer limits", Bool;
        "amd_coder", "AMF H.264 entropy coding", Choice(&["auto", "cabac", "cavlc"]);
        "amd_high_motion_quality_boost", "AMF high-motion quality boost", Bool;
        "amd_av1_latency_mode", "AMF AV1 latency mode", Choice(&["none", "power_saving", "realtime", "lowest"]);
        "amd_split_frame", "AMF split-frame encoding", Choice(&["auto", "enabled", "disabled"]);
        "amd_ltr_frames", "AMF long-term reference frames", Number;
    ]
    "NVIDIA encoding" => [
        "nvenc_preset", "NVENC preset (P1 fastest to P7 slowest)", Number;
        "nvenc_rate_control", "NVENC rate control", Choice(&["cbr", "vbr"]);
        "nvenc_target_quality", "NVENC VBR target quality (0 auto)", Number;
        "nvenc_peak_bitrate_ratio", "NVENC VBR peak multiplier", Choice(&["1", "1.25", "1.5", "2", "3"]);
        "nvenc_twopass", "NVENC multi-pass encoding", Choice(&["disabled", "quarter_res", "full_res"]);
        "nvenc_spatial_aq", "NVENC spatial AQ", Bool;
        "nvenc_temporal_aq", "NVENC temporal AQ", Bool;
        "nvenc_split_encode", "NVENC split-frame encoding", Choice(&["auto", "driver_decides", "enabled", "disabled", "two_strips", "three_strips", "four_strips"]);
        "nvenc_frame_budget_guard", "NVENC frame time guard", Bool;
        "nvenc_realtime_hags", "NVENC realtime GPU priority (HAGS)", Bool;
        "nvenc_latency_over_power", "Maximum GPU clocks while streaming", Bool;
        "nvidia_virtual_display_vsync", "Force NVIDIA VSync on virtual display", Bool;
        "nvenc_vbv_increase", "NVENC frame size headroom (%)", Number;
        "nvenc_weighted_prediction", "NVENC weighted prediction", Bool;
        "nvenc_h264_cavlc", "NVENC H.264 CAVLC", Bool;
        "nvenc_insert_filler_data", "NVENC insert filler data", Bool;
        "nvenc_min_qp_h264", "NVENC H.264 minimum QP (0 off)", Number;
        "nvenc_min_qp_hevc", "NVENC HEVC minimum QP (0 off)", Number;
        "nvenc_min_qp_av1", "NVENC AV1 minimum QP (0 off)", Number;
    ]
    "Input" => [
        "keyboard", "Keyboard input", Bool;
        "mouse", "Mouse input", Bool;
        "controller", "Controller input", Bool;
        "native_pen_touch", "Native pen and touch", Bool;
        "mouse_mode", "Mouse driver mode", Choice(&["auto", "virtual_mouse", "injection"]);
        "native_touchpad", "Native touchpad gestures", Bool;
        "gamepad", "Virtual controller type", Choice(&["auto", "vhf_xbox", "vhf_xbox_one", "vhf_ds4", "vhf_ds5", "usbip_ds5", "usbip_switch2", "vhf_switch", "vhf_steam", "vigem_x360", "vigem_ds4"]);
        "keybindings", "Key remapping (JSON)", Json;
        "always_send_scancodes", "Send keyboard scan codes", Bool;
        "key_rightalt_to_key_win", "Map right Alt to Windows key", Bool;
        "key_repeat_delay", "Key repeat delay (ms)", Number;
        "key_repeat_frequency", "Key repeat rate (Hz)", Number;
        "high_resolution_scrolling", "High-resolution scrolling", Bool;
        "forward_rumble", "Controller vibration", Bool;
        "audio_haptics", "Audio-to-haptics", Bool;
        "audio_haptics_strength", "Audio haptics strength (%, 0-200)", Number;
        "audio_haptics_curve", "Audio haptics curve", Choice(&["linear", "soft", "punchy"]);
        "audio_haptics_gate", "Audio haptics noise gate (dBFS, -80 to -10)", Number;
        "dualsense_haptics_gain", "DualSense haptics gain (0-4)", Number;
        "motion_as_ds4", "Use DualSense for motion input", Bool;
        "touchpad_as_ds4", "Use DualSense for touchpad input", Bool;
        "ds4_back_as_touchpad_click", "Back button clicks touchpad (ViGEmBus DS4)", Bool;
        "enable_dsu_server", "Emulator motion server (DSU)", Bool;
        "dsu_server_port", "DSU motion server port (UDP)", Number;
        "dsu_server_lan", "Allow LAN access to DSU motion server", Bool;
        "back_button_timeout", "Hold Back for Guide (ms, -1 off)", Number;
        "steam_deck_controller", "Steam Deck controller mode", Choice(&["auto", "steam_deck", "virtual_pad"]);
        "back_grip_l4", "Back grip L4 mapping", Choice(GRIPS);
        "back_grip_r4", "Back grip R4 mapping", Choice(GRIPS);
        "back_grip_l5", "Back grip L5 mapping", Choice(GRIPS);
        "back_grip_r5", "Back grip R5 mapping", Choice(GRIPS);
        "enable_input_only_mode", "Enable Remote Input entry", Bool;
    ]
    "Couch menu" => [
        "couch_menu", "Couch menu overlay", Bool;
        "couch_menu_open_with", "Couch menu triggers (controller, keyboard, touch)", Text;
        "couch_menu_controller_chord", "Couch menu controller shortcut", Text;
        "couch_menu_hold_ms", "Controller hold duration (ms, 300-3000)", Number;
        "couch_menu_corner_hold_ms", "Corner hold duration (ms, 500-3000)", Number;
        "couch_menu_keyboard_chord", "Couch menu keyboard shortcut", Choice(&["ctrl+alt+backspace", "ctrl+alt+home", "ctrl+alt+end", "ctrl+alt+insert"]);
    ]
    "Hardware metrics" => [
        "hardware_metrics", "Send hardware metrics to clients", Bool;
        "hardware_metrics_interval", "Hardware metrics interval (ms, 500-10000)", Number;
        "hardware_metrics_selection", "Hardware metrics filter (JSON list; empty for all)", Json;
    ]
    "Remote monitors" => [
        "remote_monitor_mute_audio", "Mute remote monitor audio", Bool;
        "remove_remote_monitor", "When to remove remote monitor", Choice(&["never", "stream_end", "disconnect"]);
        "remote_monitor_terminate_on_first_request", "Quit running game on first request", Bool;
        "remote_monitor_confirm_app_replacement", "Confirm before replacing running app", Bool;
    ]
    "Network, administration and commands" => [
        "locale", "Language", Choice(&["en", "en_GB", "en_US", "bg", "cs", "de", "es", "fr", "hu", "it", "ja", "ko", "pl", "pt", "pt_BR", "ru", "sv", "tr", "uk", "vi", "zh", "zh_TW"]);
        "port", "Base port", Number;
        "bind_address", "Listen address (empty for all interfaces)", Text;
        "address_family", "IP protocol", Choice(&["ipv4", "both"]);
        "enable_discovery", "Local network discovery (mDNS)", Bool;
        "enable_pairing", "Allow new pairings", Bool;
        "upnp", "Automatic port forwarding (UPnP/PCP/NAT-PMP)", Bool;
        "internet_play", "Play over the internet (direct connection)", Bool;
        "internet_play_stun_servers", "STUN servers (host:port, comma-separated)", Text;
        "away_wake_relay", "Remote wake relay", Bool;
        "webrtc_server", "WebRTC server (local network only)", Bool;
        "webrtc_port", "WebRTC signaling port (TCP)", Number;
        "webrtc_media_port", "WebRTC media port (UDP)", Number;
        "file_transfer", "File transfer", Bool;
        "file_transfer_dir", "File transfer folder", Text;
        "file_transfer_max_mb", "Max upload file size (MiB)", Number;
        "file_transfer_stream_mbps", "Transfer speed limit while streaming (Mbps, 0 unlimited)", Number;
        "shared_folders", "Shared folders (JSON list)", Text;
        "clipboard_image", "Clipboard image sync", Bool;
        "clipboard_image_max_mb", "Max clipboard image size (MiB, 1-64)", Number;
        "lan_encryption_mode", "Local network encryption (0 off, 1 optional, 2 required)", Number;
        "wan_encryption_mode", "Internet encryption (0 off, 1 optional, 2 required)", Number;
        "ping_timeout", "Client disconnect timeout (ms)", Number;
        "dscp_tagging", "Prioritize stream traffic (DSCP)", Bool;
        "origin_web_ui_allowed", "Web console access", Choice(&["pc", "lan", "wan"]);
        "csrf_allowed_origins", "Trusted web origins (JSON list)", Json;
        "session_token_ttl_seconds", "Sign-in token lifetime (seconds)", Number;
        "remember_me_refresh_token_ttl_seconds", "Remembered sign-in duration (seconds)", Number;
        "lock_on_last_disconnect", "Lock Windows after last disconnect", Bool;
        "system_tray", "Show system tray icon", Bool;
        "hide_tray_controls", "Hide tray stop controls", Bool;
        "min_log_level", "Log level (0 verbose to 6 off)", Number;
        "log_path", "Log file path", Text;
        "updates", "Automatic updates", Choice(&["off", "tell_me", "install"]);
        "notify_pre_releases", "Include pre-releases", Bool;
        "update_check_interval", "Update check interval (seconds, min 3600)", Number;
        "update_check_time", "Daily update check time (HH:MM)", Text;
        "legacy_ordering", "Legacy app ordering", Bool;
        "envvar_compatibility_mode", "Integer FPS in SUNSHINE_CLIENT_FPS", Bool;
        "global_prep_cmd", "Global prep commands (JSON)", Json;
        "global_state_cmd", "Global pause/resume commands (JSON)", Json;
        "server_cmd", "Quick PC commands (JSON)", Json;
    ]
};
