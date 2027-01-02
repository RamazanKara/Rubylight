//! Rubylight host stream runtime: paired HTTPS, ENet and media senders, session lifecycle,
//! capture/encode/audio/input workers, and hardware/process orchestration.
pub mod access;
pub mod app_list;
pub mod assist;
pub mod auto_lock;
pub mod auto_rate;
pub mod bandwidth_probe;
pub mod clipboard_service;
pub mod continue_here;
pub mod controller_sessions;
pub mod couch_menu;
pub mod device_access;
pub mod display_session;
pub mod dsu;
pub mod dvr_store;
pub mod extensions;
pub mod file_transfers;
pub mod frame_generation;
pub mod game_files;
pub mod game_settings;
pub mod game_updates;
#[cfg_attr(target_os = "linux", path = "gamepad_driver/linux.rs")]
#[cfg_attr(target_os = "macos", path = "gamepad_driver/macos.rs")]
pub mod gamepad_driver;
pub mod gamescope;
pub mod hooks;
pub mod host_warnings;
pub mod hub_store;
mod idle_memory;
pub mod internet_play;
pub mod invites;
pub mod launch;
pub mod launch_curtain;
pub mod launch_focus;
pub mod launcher_watch;
pub mod library;
pub mod logging;
pub mod lossless;
pub mod maintenance;
pub mod mcp_bridge;
pub mod mic;
pub mod multiclient;
pub mod network;
pub mod network_path;
pub mod nucleus;
pub mod nvidia_component;
pub mod nvidia_enhance;
pub mod outbound;
pub mod paired_https;
pub mod pairing;
pub mod pairing_approvals;
pub mod pc_access;
pub mod playnite;
pub mod power_action;
pub mod privacy_curtain;
pub mod process;
pub mod pyrowave_probe;
pub mod pyrowave_send;
pub mod quick_suspend;
pub mod quit;
pub mod radeon_profile;
pub mod radeon_session;
pub mod remote_display;
pub mod runtime;
pub mod session_actions;
pub mod session_control;
pub mod session_end;
pub mod session_history;
pub mod session_notes;
pub mod session_return;
pub mod settings_backup;
#[cfg(any(debug_assertions, test))]
mod soak_fault;
pub mod stall_watch;
pub mod state;
pub mod steam;
pub mod steam_account;
pub mod steamgriddb;
pub mod stream;
pub mod stream_focus;

/// Reads a Windows display output's DPI scale in percent (e.g. `100`, `150`, `200`).
pub fn display_scale(output: &str) -> anyhow::Result<u32> {
    butterpollo_win_display::display::output_scale(output)
}
pub mod stream_notice;
pub mod stream_tips;
pub mod telemetry;
#[cfg(any(test, feature = "test-support"))]
pub mod test_log;
pub mod timing_record;
pub mod timing_report;
pub mod tls;
pub mod updater;
pub mod usb_doctor;
pub mod usb_forward;
pub mod usb_notice;
pub mod usb_setup;
pub mod user_switch;
pub mod video_send;
pub mod wake;
pub mod wake_relay;
pub mod web_sessions;
pub mod webhooks;
pub mod webrtc_bridge;
pub mod win_bridge;
pub mod workstation;
