// Adapt the generated catalog at its boundary. Stored keys and accepted spellings stay
// the same on both hosts, including the vendor names used by existing clients.
import type { Option, Setting } from '../settings-types';
import { read, type Values } from './rules.gen';

/** A Steam that runs already starts games with its own environment, not the one the host passes. */
export const LIMITER_LAUNCH_OPTION = 'RUBYLIGHT_LIMITER=1 %command%';

export const linuxWindowHint = 'Blank while waiting for the window or when minimized. You can show the desktop on focus loss or close.';

const windowsOnly = new Set([
  'voice_chat_exclusion', 'voice_chat_apps',
  'microphone_device', 'install_steam_audio_drivers', 'virtual_display_d3d12', 'virtual_display_sizes', 'hdr_dynamic_metadata',
  'virtual_display_hdr_calibration', 'vulkan_hdr_layer', 'nvidia_virtual_display_vsync', 'capture_window_frame',
  'rtss_install_path', 'rtss_frame_limit_type', 'capture_gpu_priority', 'quicksync_d3d12_conversion',
  'keyboard_mode', 'mouse_mode', 'ds4_back_as_touchpad_click', 'sdl_gamepad_compatibility',
  'background_mode', 'nucleus_path', 'nucleus_coop_players', 'lossless_scaling_path',
  'library_microsoft_enabled', 'microsoft_exclude_games', 'library_battlenet_enabled', 'battlenet_exclude_games',
  'library_ea_enabled', 'ea_exclude_games', 'library_ubisoft_enabled', 'ubisoft_exclude_games',
]);

// Hidden on other hosts, like the private Gamescope display.
export const linuxOnly = (key: string): boolean => key.startsWith('gamescope') || key === 'stream_gpu_priority';

// The Linux NVENC backend consumes these options. AMF's controls do not apply to VA-API.
const nvenc = new Set(['nvenc_preset', 'nvenc_twopass', 'nvenc_split_encode', 'nvenc_vbv_increase']);

export function linuxGamepad({ value }: Option): boolean {
  return !value.startsWith('vigem_') && value !== 'xinput_x360';
}

function supported({ key }: Setting): boolean {
  if (key.startsWith('nvenc_')) return nvenc.has(key);
  return !windowsOnly.has(key) && !key.startsWith('amd_') && !key.startsWith('rtx_') && !key.startsWith('playnite_');
}

function options(setting: Setting, adjust: (items: Option[]) => Option[]): Setting['control'] {
  const { control } = setting;
  return control.kind === 'select' ? { ...control, options: adjust(control.options) } : control;
}

const software = (values: Values) => read(values, 'encoder', 'auto').toLowerCase() === 'software';

function adapt(setting: Setting): Setting {
  if (nvenc.has(setting.key) && setting.visibleWhen) {
    const visible = setting.visibleWhen;
    return { ...setting, visibleWhen: (values) => !software(values) && visible(values) };
  }
  switch (setting.key) {
    case 'updates':
      return {
        ...setting,
        details: 'Off disables automatic checks; Check now still works anytime. Automatic installation needs a release package and runs after one minute with no active streams or launched apps.',
      };
    case 'encoder_focus':
      return {
        ...setting, visibleWhen: software, details: 'Requires the software encoder and 8-bit H.264.',
        inactiveHint: 'Requires the software encoder and 8-bit H.264.',
      };
    case 'pairing_pin_popup':
      return {
        ...setting, details: 'Requires SDL 3. The prompt stays closed during streams and for requests over the internet.',
      };
    case 'encoder':
      return {
        ...setting,
        description: 'Automatic uses the selected GPU. Choose Software to encode on the CPU.',
        details: 'AMD and Intel use VA-API. NVIDIA uses NVENC. A stream fails if its encoder is unavailable.',
        control: options(setting, (items) => [
          ...items.map((item) => {
            if (item.value === 'amf') return { ...item, label: 'AMD (VA-API)' };
            if (item.value === 'qsv') return { ...item, label: 'Intel (VA-API)' };
            return item;
          }),
          { value: 'software', label: 'Software (CPU)' },
        ]),
      };
    case 'adapter_pnp_id':
      return { ...setting, description: 'PCI address used to distinguish identical graphics cards.', control: { kind: 'text', placeholder: 'PCI\\0000:03:00.0', mono: true } };
    case 'capture':
      return {
        ...setting,
        description: 'Automatic uses direct capture on supported virtual displays and the desktop compositor elsewhere.',
        details: 'Desktop capture uses Wayland or PipeWire. Your desktop may ask which screen to share.',
        control: options(setting, (items) => items
          .filter(({ value }) => value !== 'ddx' && value !== 'amd')
          .map((item) => item.value === 'wgc' ? { ...item, label: 'Desktop compositor' } : item)),
      };
    case 'capture_window_exe':
      return {
        ...setting, description: 'Match windows from this executable name (useful when started by a launcher). Leave empty for any process started by the app.',
        control: { kind: 'text', mono: true },
      };
    case 'capture_window':
      return { ...setting, details: linuxWindowHint };
    case 'capture_window_closed':
      return { ...setting, default: 'end' };
    case 'virtual_display_mode':
      return {
        ...setting, defaultText: 'One per device when available',
        details: 'Virtual displays need a compatible compositor or the Rubylight display driver.',
        control: options(setting, (items) => items.map((item) => item.value === '' ? { ...item, label: 'Automatic' } : item)),
      };
    case 'virtual_display_refresh':
      return { ...setting, default: 'enabled', description: 'Choose a multiple of the stream rate, a fixed refresh rate, or Off to match the stream.' };
    case 'frame_limiter_enable':
      return {
        ...setting, description: 'Limit Vulkan games to the stream rate. Also works with Vulkan games running through Proton.',
        details: 'Install the Rubylight Vulkan layer before starting the game. If a game has its own frame limit, put DISABLE_RUBYLIGHT_LIMITER=1 before %command% in its launch options instead.',
        paste: {
          text: 'If Steam was already open, games may start without the limit. Put this into the game’s launch options in Steam:',
          value: LIMITER_LAUNCH_OPTION,
        },
        control: options(setting, (items) => items.map((item) => item.value === 'off' ? { ...item, label: 'Off' } : item)),
      };
    case 'hdr_picture':
      return {
        ...setting, description: 'Follow the desktop’s HDR signal. Select HDR10 only for games that send HDR10 without identifying it.',
        details: undefined, cautionWhen: undefined,
        control: options(setting, (items) => items.map((item) => item.value === 'windows' ? { ...item, label: 'Automatic' } : item)),
      };
    case 'dd_hdr_option':
      return { ...setting, label: 'Desktop HDR mode', description: 'Turn HDR on or off on a compatible display while streaming.', details: undefined };
    case 'dd_virtual_display_scale':
      return { ...setting, description: 'Text and app scaling on the virtual display.', details: undefined, hostGated: () => 'Not available on this PC' };
    case 'remove_remote_monitor':
      return { ...setting, description: 'Choose when to remove a remote monitor from the desktop.', details: undefined };
    case 'sunshine_name':
      return { ...setting, description: 'The name devices see. Leave blank to use the computer name.', defaultText: 'Computer name' };
    case 'mcp_spectator_virtual_display':
      return {
        ...setting, label: 'Require a separate display for MCP',
        description: 'Linux cannot isolate an MCP display. Keep this on to block control, or turn it off to allow requests on your signed-in desktop.',
      };
    case 'system_tray':
      return { ...setting, description: 'Show Rubylight in the system tray.' };
    case 'lock_on_last_disconnect':
      return { ...setting, description: 'Lock the PC ten seconds after the last device disconnects.', details: undefined };
    case 'privacy_curtain_mode':
      return {
        ...setting, description: 'Cover physical monitors outside the stream. Captured or mirrored screens stay visible.',
        details: 'Requires X11 or a Wayland compositor with layer shell support. The shortcut needs permission to read input devices.',
      };
    case 'privacy_curtain_image':
      return { ...setting, control: { kind: 'text', mono: true, browse: 'file' } };
    case 'file_transfer_dir':
      return { ...setting, description: 'Folder for uploads and downloads. Leave blank to use Downloads/Rubylight.', control: { kind: 'text', mono: true, browse: 'directory' } };
    case 'audio_sink':
      return { ...setting, description: 'Playback device to capture when PC audio stays on or virtual speakers are off.' };
    case 'virtual_sink':
      return { ...setting, description: 'Virtual speakers that keep the PC silent during a stream. Automatic creates a PipeWire output.' };
    case 'audio_sink_capture_only':
      return { ...setting, description: 'Capture the chosen audio output without changing the default playback device.' };
    case 'auto_capture_sink':
      return { ...setting, description: 'Follow the default playback device when it changes during a stream.' };
    case 'keep_sink_default':
      return { ...setting, description: 'Switch back to virtual speakers if another app changes the default playback device.' };
    case 'stream_mic':
      return { ...setting, details: 'Select Rubylight’s virtual microphone in apps that use a fixed input.' };
    case 'usb_forwarding':
      return { ...setting, description: 'Your devices can use a wheel, stick or drive plugged into them on this PC while they stream. This needs the USB/IP driver of your system; Troubleshoot shows how.' };
    case 'gamepad':
      return {
        ...setting, description: 'Choose the controller a game sees. Automatic uses the device’s controller type.',
        details: 'Xbox controllers use uinput. Other virtual controllers use UHID or USB/IP.',
        control: options(setting, (items) => items.filter(linuxGamepad)),
      };
    case 'key_rightalt_to_key_win':
      return { ...setting, label: 'Right Alt as Super key', description: 'Use the right Alt key as the Super key.' };
    case 'native_pen_touch':
      return { ...setting, description: 'Send pen and touchscreen input directly to the desktop.' };
    case 'native_touchpad':
      return { ...setting, description: 'Forward touchpad contacts for scrolling and gestures. Turn off to emulate a mouse.', details: undefined };
    case 'touch_mode':
      return { ...setting, description: 'Send touch input directly or emulate a mouse or trackpad.' };
    case 'library_rom_profiles':
      return { ...setting, description: 'Scan ROM folders and add matching games to your library.' };
    case 'library_local_folders':
      return { ...setting, description: 'Folders containing one game per subfolder. Rubylight also finds games in Lutris, Bottles and the desktop menu.', control: { kind: 'list' } };
    case 'library_epic_enabled':
    case 'library_gog_enabled':
      return { ...setting, description: 'Sync games installed through Heroic Games Launcher.', details: undefined };
    case 'guest_permission':
      return { ...setting, description: 'Default input access for guests. Full input lets a guest control the PC.' };
    case 'audio_capture_mode':
    case 'adapter_name':
    case 'clipboard_image':
    case 'dd_rotation_option':
    case 'dscp_tagging':
    case 'file_transfer':
    case 'hdr_peak_brightness':
    case 'launch_curtain':
    case 'library_auto_sync':
    case 'library_sync_all_installed':
    case 'prefer_sdr_10bit':
    case 'shared_folders':
    case 'steam_account':
    case 'steam_deck_controller':
    case 'stream_preset':
      return { ...setting, details: undefined };
    default:
      return setting;
  }
}

export function linuxSettings(settings: Setting[]): Setting[] {
  return settings.filter(supported).map(adapt);
}
