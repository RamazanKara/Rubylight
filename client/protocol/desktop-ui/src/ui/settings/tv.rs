//! The settings a TV leaves out (`Launcher::tv`, the webOS app): rows for what only the desktop
//! app does with a stream (its windows, decoders, presentation, upscaling, mouse and keyboard
//! handling, microphone, network tuning, updates and diagnostics). The TV's own decoder and
//! panel take care of the picture, so these would change nothing there.

use super::en;

/// Row ids (a row's first settings key, or its action id) that a TV does not draw.
const HIDDEN: &[&str] = &[
    // Recommended
    "simple_smoothness",
    "simple_screen",
    "mobile_bitrate",
    // Video
    "lower_bitrate",
    "hdr_format",
    "prefer_yuv444",
    "sdr_10bit",
    "frame_warp",
    "adaptive_quality",
    "quality_min_short_edge",
    "quality_min_fps",
    "hdr_desktop_brightness",
    "rtx_hdr",
    "rtx_video",
    // Display & image
    "window_mode",
    "video_scaling",
    "vrr",
    "vrr_wait",
    "frame_pacing",
    "vsync",
    "upscaling",
    "upscale_sharpness",
    "align_video_top",
    "full_range",
    "host_display",
    "virtual_display_scale",
    "virtual_display_dpi",
    // Mouse & keyboard
    "mouse_mode",
    "keyboard_follows_text_fields",
    "clipboard_sync",
    "mouse_speed",
    "mouse_nav_buttons",
    "native_touchpad",
    "stream_hotkeys",
    "keyboard_shortcuts",
    "capture_system_keys",
    "right_alt_as_meta",
    // Controller: the TV's app is always in front, its USB devices stay its own, and the Control
    // Center is driven with the D-pad.
    "background_controllers",
    "stream_menu_buttons",
    "controller_audio",
    "usb_forwarding",
    // Audio
    "microphone",
    "mic_echo_cancel",
    "mic_noise_suppression",
    "mic_auto_gain",
    "mic_gain",
    "mute_audio",
    "audio_passthrough",
    // Streaming
    "overlay_position",
    "auto_reconnect",
    "connection_test",
    "client_roaming",
    "network_grace_ms",
    "receive_coalescing",
    "jumbo_frames",
    "internet_play",
    "hide_connection_warnings",
    "compact_overlay_device_info",
    "dual_screen",
    "second_screen_width",
    "input_only_any_host",
    "wake_relay",
    // App
    "pin_lock",
    "report_problem",
    "check_updates_now",
    "check_updates",
    "sign_in",
    "windowed_launcher",
    "show_debug_settings",
    "logs",
    // Advanced
    "graphics_card",
    "renderer",
    "display_output",
    "video_planes",
    "high_performance_gpu_power",
    "decode_queue_frames",
    "steamgriddb_key",
    "igdb_client_id",
    "igdb_client_secret",
    // Debug
    "error_correction",
    "tell_host_wireless",
    "network_priority",
    "unbatched_input",
    "pyrowave_decoder",
    "decoder",
    "vulkan_video_first",
    "vulkan_rfi",
    "videotoolbox_rfi",
    "cursor_shapes",
    "pyrowave_pace",
    "post_stream_decode_time",
    "latency_benchmark",
    "export_latency_csv",
];

/// Sections with no row left on a TV, left out of its section list.
const HIDDEN_SECTIONS: &[&str] = &[en("Display & image"), en("Mouse & keyboard"), en("Debug")];

pub(super) fn hides(id: &str) -> bool {
    HIDDEN.contains(&id)
}

pub(super) fn hides_section(name: &str) -> bool {
    HIDDEN_SECTIONS.contains(&name)
}
