/**
 * The override cascade: which layer decides a stream setting for one game on one device.
 *
 * The host reads the layers in this order (`effective_config` in stream/config.rs): its own
 * settings, then the device's, then the game's, then the game's block for the device. A later
 * layer wins, so the chain reads winner first: game on device, game, device, host. The keys are
 * the ones the catalog marks `override_allowed` (rust/core/config/settings.toml).
 */
import { showField, storeField } from '../../lib/stream-units';
import { linuxHost } from '../../lib/platform';
import { schema } from '../../lib/settings-schema';
import type { Setting } from '../../lib/settings-types';
import { accountText, steamAccounts } from '../../lib/steam-accounts.svelte';
import { OVERRIDE_ALLOWED } from '../../lib/schema/overrides.gen';
import { automaticNumbers, choice, numberError, sameValue, textError, toBoolean, toNumber, toText, withUnit } from '../settings/values';

export type LayerId = 'pair' | 'app' | 'device' | 'host';

export interface Layer {
  id: LayerId;
  /** As a row names it: "This game", "Steam Deck". */
  name: string;
  /** The layer's stored overrides; the host's settings for the host. `null` while they are not read. */
  values: Readonly<Record<string, unknown>> | null | undefined;
}

export interface CascadeGroup {
  id: string;
  title: string;
  keys: readonly string[];
}

/** The stream settings a device or a game on a device can set for itself, by topic. */
export const CASCADE_GROUPS: readonly CascadeGroup[] = [
  {
    id: 'display',
    title: 'Display',
    keys: [
      ...(linuxHost ? ['gamescope'] : []),
      'dd_resolution_option',
      'dd_manual_resolution',
      'dd_refresh_rate_option',
      'dd_manual_refresh_rate',
      'dd_hdr_option',
      'virtual_display_mode',
      'virtual_display_refresh',
    ],
  },
  {
    id: 'hdr',
    title: 'HDR and RTX HDR',
    keys: [
      'hdr_peak_brightness',
      'hdr_picture',
      'rtx_hdr',
      'rtx_hdr_sdr_brightness',
      'rtx_hdr_contrast',
      'rtx_hdr_saturation',
      'rtx_hdr_middle_gray',
    ],
  },
  {
    id: 'stream',
    title: 'Stream and codec',
    keys: [
      'max_bitrate',
      'fec_percentage',
      'hevc_mode',
      'av1_mode',
      'phase_lock',
      'minimum_fps_target',
      'frame_limiter_enable',
      'frame_limiter_fps_limit',
    ],
  },
  { id: 'sound', title: 'Sound', keys: ['play_audio_on_pc', 'audio_capture_mode', 'virtual_sink', 'stream_mic'] },
  { id: 'input', title: 'Input', keys: ['mouse_mode', 'controller', 'dualsense_rumble', 'steam_stick_touch_threshold', 'sdl_gamepad_compatibility', 'back_grip_l4', 'back_grip_r4', 'back_grip_l5', 'back_grip_r5'] },
  { id: 'steam', title: 'Steam', keys: ['steam_account', ...(linuxHost ? ['gamescope_steam_profile'] : [])] },
];

export const CASCADE_KEYS: readonly string[] = CASCADE_GROUPS.flatMap((group) => group.keys);

const overridable: ReadonlySet<string> = new Set(OVERRIDE_ALLOWED);
const byKey = new Map(schema.settings.map((setting) => [setting.key, setting]));

/** The catalog's setting for a cascade key; `undefined` for a key the host does not let a layer override. */
export function cascadeSetting(key: string): Setting | undefined {
  return overridable.has(key) ? byKey.get(key) : undefined;
}

/** Whether a layer sets the value: the host skips an absent, null or empty override (`apply_overrides`). */
export const isSet = (value: unknown): boolean => value !== undefined && value !== null && value !== '';

export interface Resolved {
  /** The layer that decides. */
  layer: Layer;
  value: unknown;
  /** The host decides, and its settings are not read yet. */
  unknown: boolean;
}

/** Which layer decides `setting` among `layers` (winner first; the host, if listed, always has a value). */
export function resolve(setting: Setting, layers: readonly Layer[]): Resolved {
  const layer = layers.find((known) => known.id === 'host' || isSet(known.values?.[setting.key])) ?? layers[layers.length - 1]!;
  const stored = layer.values?.[setting.key];
  const host = layer.id === 'host';
  const fallback = automaticNumbers.has(setting.key) ? null : setting.default;
  return { layer, value: host && !isSet(stored) ? fallback : stored, unknown: host && layer.values === null };
}

/** A stored value in words: an option's label, On or Off, a number with its unit. */
export function shown(setting: Setting, value: unknown): string {
  const { control } = setting;
  // An empty host default and an explicit zero both request automatic refresh.
  // Clearing an override still inherits the next layer in resolve().
  if (setting.key === 'minimum_fps_target' && setting.defaultText && (value === '' || toNumber(value) === 0)) {
    return setting.defaultText;
  }
  if (control.kind === 'steam-account') return accountText(toText(value).trim(), steamAccounts.list);
  if (!isSet(value)) return automaticNumbers.has(setting.key) ? setting.defaultText ?? 'Not set' : 'Not set';
  if (control.kind === 'toggle') {
    const on = toBoolean(value);
    return on === null ? toText(value) : on ? 'On' : 'Off';
  }
  if (control.kind === 'select') {
    const text = choice(setting, toText(value));
    return control.options.find((option) => option.value === text)?.label ?? text;
  }
  if (control.kind === 'number') {
    if (setting.defaultText && !automaticNumbers.has(setting.key) && sameValue(value, setting.default)) return setting.defaultText;
    const number = toNumber(value);
    if (number === null) return toText(value);
    return control.presets?.find((preset) => preset.value === number)?.label ?? withUnit(Number(showField(setting.key, String(number))), control.unit);
  }
  const text = toText(value).trim();
  const choiceName = control.kind === 'text' && control.presets?.find((preset) => preset.value === text)?.label;
  if (choiceName) return choiceName;
  const shown = showField(setting.key, text);
  return setting.key === 'packet_pacing' && toNumber(text) !== null ? `${shown} Mbps` : shown;
}

/** A layer's stored value as its control holds it: `''` is "not set here". */
export function controlText(setting: Setting, value: unknown): string {
  if (!isSet(value)) return '';
  if (setting.control.kind === 'toggle') {
    const on = toBoolean(value);
    return on === null ? toText(value) : on ? 'on' : 'off';
  }
  if (setting.control.kind === 'select') return choice(setting, toText(value));
  return showField(setting.key, toText(value));
}

/** What a control's text stores; `undefined` clears the layer's value, so the next layer decides. */
export function storedValue(setting: Setting, text: string): string | number | boolean | undefined {
  const value = storeField(setting.key, text.trim());
  if (value === '') return undefined;
  if (setting.control.kind === 'toggle') return value === 'on';
  if (setting.control.kind === 'number') return toNumber(value) ?? undefined;
  return value;
}

/** Why a typed number or text value is not one the host takes, or `''`. */
export function rangeError(setting: Setting, text: string): string {
  if (setting.control.kind === 'number') return numberError(setting, text);
  if (setting.control.kind === 'text') return textError(setting, text);
  return '';
}

/** How many of `keys` the layer sets. */
export function setCount(keys: readonly string[], values: Readonly<Record<string, unknown>> | null | undefined): number {
  return keys.filter((key) => isSet(values?.[key])).length;
}
