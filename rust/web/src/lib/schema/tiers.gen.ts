// Generated from rust/core/config/settings.toml by tools/generated_docs.py; do not edit by hand.
import type { Setting } from '../settings-types';

export interface MainSection {
  id: string;
  title: string;
  description: string;
  keys: readonly string[];
}

export const MAIN_SECTIONS: readonly MainSection[] = [
  {
    id: 'smoothness',
    title: 'Smoothness',
    description: 'Balance delay and picture quality as the connection changes.',
    keys: ['stream_preset', 'bitrate_adaptation'],
  },
  {
    id: 'picture',
    title: 'Picture',
    description: 'Choose a display, resolution and HDR behavior.',
    keys: ['virtual_display_mode', 'virtual_display_layout', 'dd_resolution_option', 'dd_hdr_option'],
  },
  {
    id: 'sound',
    title: 'Sound',
    description: 'Send sound to the device and choose whether it can use a microphone.',
    keys: ['stream_audio', 'stream_mic'],
  },
  {
    id: 'controls',
    title: 'Controls',
    description: 'Choose how devices can control this PC.',
    keys: ['controller', 'keyboard', 'mouse'],
  },
];

export const UPDATE_KEYS: readonly string[] = ['updates'];
export const MAIN_KEYS: readonly string[] = MAIN_SECTIONS.flatMap((section) => section.keys);
export const MAIN_BUDGET = 12;

export const ALWAYS_ON: readonly string[] = [];
export const DIAGNOSTICS: readonly string[] = [];
export const AUTOMATIC_KEYS: ReadonlySet<string> = new Set(['fec_percentage', 'packet_pacing', 'virtual_sink', 'auto_capture_sink', 'keyboard_layout', 'keyboard_mode', 'mouse_mode', 'steam_stick_touch_threshold', 'sdl_gamepad_compatibility', 'auto_dualsense_features', 'couch_menu_text_scale', 'dd_virtual_display_scale', 'virtual_display_d3d12', 'dd_config_revert_delay', 'fallback_mode', 'frame_limiter_fps_limit', 'rtss_frame_limit_type', 'amd_peak_bitrate_ratio', 'amd_vbv_buffer_frames', 'amd_max_frame_size', 'amd_preanalysis', 'amd_vbaq', 'amd_high_motion_quality_boost', 'amd_smart_access_video', 'amd_split_frame', 'amd_av1_latency_mode', 'amd_av1_screen_content', 'amd_av1_tiles', 'nvenc_twopass', 'nvenc_spatial_aq', 'nvenc_temporal_aq', 'nvenc_vbv_increase', 'nvenc_split_encode']);
export const DEBUG_GROUP = 'Debug switches';
export const ORIGIN_CATEGORY: Readonly<Record<string, Setting['category']>> = {  };

export const TRAILING_GROUPS: ReadonlySet<string> = new Set(['Key remapping', 'AMD AMF', 'NVIDIA NVENC', 'RTSS', 'Ports and addresses', 'Console']);
export const FOLDED_GROUPS: ReadonlySet<string> = new Set(['Updates', 'Sleep and wake', 'Privacy', 'Tray', 'Hardware metrics', 'Stream tips', 'Resolution and refresh rate', 'HDR', 'RTX HDR', 'Codecs', 'Bitrate and network', 'Frame pacing', 'Frame limiter', 'RTX Video enhancement', 'Capture', 'After a stream', 'Remote monitors', 'Stream DVR and clips', 'Voice chat', 'Audio devices', 'Virtual speakers', 'Keyboard', 'Mouse, pen and touch', 'Controllers', 'Couch menu', 'Steam Deck and back grips', 'USB devices', 'Library sync', 'Steam options', 'Epic Games options', 'Battle.net options', 'Microsoft Store and Xbox options', 'EA app options', 'Ubisoft Connect options', 'GOG options', 'Playnite', 'Game folders', 'ROM folders', 'Covers', 'Play together', 'Lossless Scaling', 'Commands around every app', 'Commands from devices', 'Streams', 'WebRTC', 'File transfer', 'Shared folders', 'Clipboard']);
export const GAMES_PAGE_KEYS: readonly string[] = ['steam_enabled', 'steam_include_tools', 'steam_include_shortcuts', 'steam_exclude_games', 'library_epic_enabled', 'epic_exclude_games', 'library_battlenet_enabled', 'battlenet_exclude_games', 'library_microsoft_enabled', 'microsoft_exclude_games', 'library_ea_enabled', 'ea_exclude_games', 'library_ubisoft_enabled', 'ubisoft_exclude_games', 'library_gog_enabled', 'gog_exclude_games'];
export const GAMES_PAGE_KEY_SET: ReadonlySet<string> = new Set(GAMES_PAGE_KEYS);
