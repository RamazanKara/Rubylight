// Paired-device permissions and the editable form of a device's settings.
import { showField, storeField } from '../../lib/stream-units';
import { joinNames } from '../../lib/i18n';
import type { Tristate } from '../TristateField.svelte';
import { PERM, PERM_ALL, type AccessDuration, type Client } from '../../lib/api';
import { joinsCoop, storedCoopJoin } from '../../lib/coop-view';
import { VIRTUAL_DISPLAY_KEYS, layerValues } from '../library/earlier-overrides';
import { grantsValue, readGrants, type FolderGrants } from '../../lib/shared-folders';
import { SETTING as STREAM_PRESET, presets } from '../../lib/stream-presets';
import { virtualDisplayLayouts, VIRTUAL_DISPLAY_MODES } from '../../lib/virtual-display';
import { macHost, windowsHost } from '../../lib/platform';
import { linuxGamepad } from '../../lib/schema/linux';
import { macSettings } from '../../lib/schema/macos';
import { settings as basicSettings } from '../../lib/schema/basics';
import { settings as displaySettings } from '../../lib/schema/display';
import { settings as extensionSettings } from '../../lib/schema/extensions';
import { settings as videoSettings } from '../../lib/schema/video';

/** `detail` says what the device can then do, where the label alone leaves it open; the editor shows it after the label. */
export const PERMISSION_GROUPS: { name: string; items: { bit: number; label: string; detail?: string }[] }[] = [
  {
    name: 'Apps',
    items: [
      { bit: PERM.LIST_APPS, label: 'List apps' },
      { bit: PERM.VIEW_STREAMS, label: 'View streams', detail: 'open the stream of a game that is already running' },
      { bit: PERM.LAUNCH_APPS, label: 'Launch apps' },
    ],
  },
  {
    name: 'Input',
    items: [
      { bit: PERM.CONTROLLER, label: 'Controllers' },
      { bit: PERM.TOUCH, label: 'Touch' },
      { bit: PERM.PEN, label: 'Pen' },
      { bit: PERM.MOUSE, label: 'Mouse' },
      { bit: PERM.KEYBOARD, label: 'Keyboard' },
    ],
  },
  {
    name: 'Other',
    items: [
      { bit: PERM.CLIPBOARD_WRITE, label: 'Write to the clipboard', detail: 'what the device copies lands on this PC’s clipboard' },
      { bit: PERM.CLIPBOARD_READ, label: 'Read the clipboard', detail: 'the device receives what is copied on this PC' },
      { bit: PERM.FILE_UPLOAD, label: 'Upload files', detail: 'send files to this PC’s transfer folder, while File transfer is on in Settings' },
      { bit: PERM.FILE_DOWNLOAD, label: 'Download files', detail: 'fetch files from this PC’s transfer folder, while File transfer is on in Settings' },
      { bit: PERM.SERVER_CMD, label: 'PC commands', detail: 'run the commands set up in Settings and in the running app, from the stream menu' },
    ],
  },
];

/** "List apps, Mouse, Keyboard" for a tooltip. */
export function grantedLabels(perm: number): string {
  return PERMISSION_GROUPS.flatMap((group) => group.items)
    .filter((item) => (perm & item.bit) === item.bit)
    .map((item) => item.label)
    .join(', ');
}

export { VIRTUAL_DISPLAY_MODES };
export const VIRTUAL_DISPLAY_LAYOUTS = virtualDisplayLayouts('device');

export interface CommandRow {
  /** Keeps each row's inputs in place when another row is removed. */
  key: number;
  cmd: string;
  elevated: boolean;
}

/** The editor's state. An empty string means "use the host setting". */
export interface Draft {
  name: string;
  enabled: boolean;
  access_duration: AccessDuration | 'current';
  perm: number;
  output_name_override: string;
  /** WIDTHxHEIGHTxREFRESH, empty for the mode the device asks for. */
  display_mode: string;
  always_use_virtual_display: boolean;
  /** Keep the resolution picked in Windows during a stream for the next one. */
  remember_display_mode: boolean;
  /** The resolution kept that way, WIDTHxHEIGHT; shown, not edited. */
  remembered_resolution: string;
  /** The Windows scale kept the same way, in percent; shown, not edited. */
  remembered_scale: string;
  background_stream: boolean;
  virtual_display_mode: string;
  /** The mode as the device keeps it among its overrides, which counts while it has none of its own. */
  nested_display?: { mode: string; stored: Record<string, unknown> };
  virtual_display_layout: string;
  /** The layout field was picked in the editor, so the host never learns over it. */
  virtual_display_layout_set_by_user: boolean;
  /** The app or host layout a layout learned from a stream replaced; empty for a layout the user picked or none. */
  virtual_display_layout_learned_over: string;
  prefer_10bit_sdr: Tristate;
  hdr_profile: string;
  allow_client_commands: boolean;
  /** The controls use an empty string for "follow the host". */
  stream_preset: string;
  display: Record<DisplayOverride, string>;
  gamepad: string;
  ltr_frames: string;
  audio: Record<AudioOverride, Tristate>;
  audio_sink: string;
  couch: Record<CouchOverride, string> & { couch_menu: Tristate };
  /** Original types and spellings for the controls above, including values this editor cannot show. */
  stored_overrides: Readonly<Record<string, unknown>>;
  /** Everything else, including the settings edited in the override cascade. */
  other_overrides: Record<string, unknown>;
  /** A top-level phase lock predates config_overrides and must not reappear after Reset. */
  legacyPhaseLock?: { value: unknown; nested: unknown };
  /** Lets the device change Radeon settings and quit games; off unless granted here. */
  host_control: boolean;
  /** Lets the device approve new devices and nothing else; the first device paired gets it, others only here. */
  pairing_approve: boolean;
  /** Lets the device put the host to sleep while it is idle; off unless granted here. */
  allow_sleep: boolean;
  /** Lets the device restart and shut down the host while it is idle; off unless granted here. */
  allow_restart_shutdown: boolean;
  /** Lets the device attach its USB devices to the host; off unless granted here. */
  /** The owner's yes or no; null follows Keyboard and Mouse ({@link usesUsb}). */
  allow_usb: boolean | null;
  /** Not sent: whether the device follows them at all (`Client::is_own_device`). */
  own_device: boolean;
  /** "Can join co-op games" as stored: null while it follows Launch apps (see joinsCoop). */
  coop_join: boolean | null;
  /** Read or write by shared folder id; a folder not named here is not shared with the device. */
  shared_folders: FolderGrants;
  do: CommandRow[];
  undo: CommandRow[];
}

/** Settings files written by older consoles hold "true" and "0" as often as booleans. */
function flag(value: unknown): boolean | null {
  if (value === true || value === 1 || value === 'true' || value === '1') return true;
  if (value === false || value === 0 || value === 'false' || value === '0') return false;
  return null;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value.trim() : '';
}

function choice(value: unknown, allowed: { value: string }[]): string {
  const wanted = text(value).toLowerCase();
  return allowed.some((option) => option.value === wanted) ? wanted : '';
}

/** The host reads WIDTHxHEIGHTxREFRESH, with up to three decimals in the refresh. */
export function validDisplayMode(value: string): boolean {
  if (value.trim() === '') return true;
  const match = /^\s*(\d{1,5})[xX](\d{1,5})[xX](\d{1,4}(?:\.\d{1,3})?)\s*$/.exec(storeField('display_mode', value));
  if (!match) return false;
  const [width, height, rate] = [Number(match[1]), Number(match[2]), Number(match[3])];
  return width >= 1 && width <= 16384 && height >= 1 && height <= 16384 && rate >= 1 && rate <= 1000;
}

let nextKey = 1;

export function commandRow(cmd = '', elevated = false): CommandRow {
  return { key: nextKey++, cmd, elevated };
}

function commandRows(value: unknown): CommandRow[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((entry: unknown) => {
    if (!entry || typeof entry !== 'object') return [];
    const { cmd, elevated } = entry as { cmd?: unknown; elevated?: unknown };
    const command = text(cmd);
    return command ? [commandRow(command, flag(elevated) === true)] : [];
  });
}

/** A saved preset name as an id the select offers; a name that is not a preset stays as written. */
function savedPreset(value: unknown): string {
  const name = text(value);
  const id = name.replace(/^"+|"+$/g, '').trim().toLowerCase().replace(/[- ]/g, '_');
  return presets.some((preset) => preset.id === id) ? id : name;
}

/** The display settings the device page sets for the device alone, in its config overrides. */
export const DISPLAY_OVERRIDES = ['dd_rotation_option', 'dd_manual_rotation', 'dd_virtual_display_scale'] as const;
export type DisplayOverride = (typeof DISPLAY_OVERRIDES)[number];

const hostSettings = [...displaySettings, ...extensionSettings];
/** The choices each display override offers, as the host settings offer them. */
export const DISPLAY_OVERRIDE_OPTIONS = Object.fromEntries(
  DISPLAY_OVERRIDES.map((key) => {
    const control = [...(macHost ? macSettings(hostSettings) : []), ...hostSettings].find((setting) => setting.key === key)?.control;
    if (control?.kind !== 'select') throw new Error(`${key} is not a select setting`);
    return [key, control.options.map(({ value, label }) => ({ value, label }))];
  }),
) as Record<DisplayOverride, { value: string; label: string }[]>;

/** The boolean sound options a device sets for itself, in its config overrides. */
export const AUDIO_OVERRIDES = [
  'stream_audio',
  'play_audio_on_pc',
  'audio_night_mode',
  'audio_headphone_surround',
] as const;
export type AudioOverride = (typeof AUDIO_OVERRIDES)[number];

/** A stored sound override as its select shows it: as the host reads it, a boolean or its word. */
function shownAudio(value: unknown): Tristate {
  const on = flag(value);
  return on === null ? '' : on ? 'on' : 'off';
}

/** The couch menu options a device sets for itself, in its config overrides (`override_allowed` in overrides.rs). */
export const COUCH_OVERRIDES = [
  'couch_menu',
  'couch_menu_open_with',
  'couch_menu_controller_chord',
  'couch_menu_hold_ms',
  'couch_menu_corner_hold_ms',
  'couch_menu_keyboard_chord',
  'couch_menu_text_scale',
] as const;
export type CouchOverride = (typeof COUCH_OVERRIDES)[number];

/** The hold times the host accepts, in milliseconds, as the host settings state them. */
export const COUCH_HOLD_RANGE = { couch_menu_hold_ms: [300, 3000], couch_menu_corner_hold_ms: [500, 3000] } as const;

function couchControl(key: CouchOverride) {
  const control = basicSettings.find((setting) => setting.key === key)?.control;
  if (!control) throw new Error(`${key} is not a setting`);
  return control;
}

/** The keyboard chords the host offers. */
const keyboardChord = couchControl('couch_menu_keyboard_chord');
if (keyboardChord.kind !== 'select') throw new Error('couch_menu_keyboard_chord is not a select setting');
export const COUCH_KEYBOARD_CHORDS = keyboardChord.options.map(({ value, label }) => ({ value, label }));

/** The couch-menu text scales the host offers. */
const textScale = couchControl('couch_menu_text_scale');
if (textScale.kind !== 'select') throw new Error('couch_menu_text_scale is not a select setting');
export const COUCH_TEXT_SCALES = textScale.options.map(({ value, label }) => ({ value, label }));

/** Every non-empty combination of the ways to open the menu, in the host's order, as the select offers them. */
const openWith = couchControl('couch_menu_open_with');
if (openWith.kind !== 'flags') throw new Error('couch_menu_open_with is not a flags setting');
export const COUCH_OPEN_WITH_OPTIONS: { value: string; label: string }[] = Array.from(
  { length: 2 ** openWith.options.length - 1 },
  (_, index) => {
    const picked = openWith.options.filter((_option, bit) => ((index + 1) >> bit) & 1);
    return { value: picked.map((option) => option.value).join(','), label: joinNames(picked.map((option) => option.label)) };
  },
);

/** Whether a hold time is empty (the host's) or a whole number of milliseconds in the host's range. */
export function validCouchHold(key: keyof typeof COUCH_HOLD_RANGE, value: string): boolean {
  if (value.trim() === '') return true;
  const [min, max] = COUCH_HOLD_RANGE[key];
  return /^\d{1,4}$/.test(value.trim()) && Number(value) >= min && Number(value) <= max;
}

/** A stored couch menu override as its control shows it: the menu switch as on or off, the rest as written. */
function shownCouch(key: CouchOverride, value: unknown): string {
  if (key === 'couch_menu') return shownAudio(value);
  if (value === undefined || value === null) return '';
  return typeof value === 'string' ? value.trim() : String(value);
}

function editedCouch(key: CouchOverride, value: string): string | number | boolean {
  const trimmed = value.trim();
  if (!trimmed) return '';
  if (key === 'couch_menu') return trimmed === 'on';
  if (key === 'couch_menu_hold_ms' || key === 'couch_menu_corner_hold_ms') {
    return validCouchHold(key, trimmed) ? Number(trimmed) : '';
  }
  return trimmed;
}

/** A stored display override as its select shows it: a number as written, a choice in lower case. */
function shownDisplay(value: unknown): string {
  return typeof value === 'number' ? String(value) : text(value).toLowerCase();
}

/**
 * The controller type a device sets for itself, in place of the host's (issue #68): Automatic
 * cannot tell a client that reports no controller type, such as a Switch running Moonlight.
 */
const gamepadSetting = basicSettings.find((setting) => setting.key === 'gamepad');
if (gamepadSetting?.control.kind !== 'select') throw new Error('gamepad is not a select setting');
export const GAMEPAD_OPTIONS = gamepadSetting.control.options.filter((option) => windowsHost || linuxGamepad(option));

/** A stored controller type as the select shows it: another host's name as the type it means. */
function shownGamepad(value: unknown): string {
  const name = text(value);
  return gamepadSetting?.aliases?.spellings?.[name] ?? name;
}

/**
 * The long-term reference frames a device sets for itself (issue #73): a Moonlight client on a
 * decoder that freezes on them can take 0 while every other device keeps the host's value.
 */
const ltrSetting = videoSettings.find((setting) => setting.key === 'amd_ltr_frames');
if (ltrSetting?.control.kind !== 'number') throw new Error('amd_ltr_frames is not a number setting');
const { min: ltrMin = 0, max: ltrMax = 0 } = ltrSetting.control;
export const LTR_FRAME_OPTIONS = Array.from({ length: ltrMax - ltrMin + 1 }, (_, index) => {
  const frames = ltrMin + index;
  return { value: String(frames), label: frames === 0 ? 'Off' : String(frames) };
});

/** Stored frames as the select shows them: anything but a choice as written, so the editor flags it. */
function shownLtrFrames(value: unknown): string {
  if (value === undefined) return '';
  return typeof value === 'string' ? value.trim() : String(value);
}

export function deviceLayer(client: Client): Record<string, unknown> {
  const stored = client.config_overrides;
  const values = layerValues(stored && typeof stored === 'object' && !Array.isArray(stored) ? (stored as Record<string, unknown>) : null);
  // The host reads the device's own field first.
  const mode = choice(client.virtual_display_mode, VIRTUAL_DISPLAY_MODES);
  if (mode) values.virtual_display_mode = mode;
  if ((values.phase_lock == null || values.phase_lock === '') && client.phase_lock != null && client.phase_lock !== '') {
    values.phase_lock = client.phase_lock;
  }
  return values;
}

export function toDraft(client: Client): Draft {
  const sdr = flag(client.prefer_10bit_sdr);
  const other = deviceLayer(client);
  const stored: Record<string, unknown> = {};
  for (const key of [...DISPLAY_OVERRIDES, ...AUDIO_OVERRIDES, STREAM_PRESET]) {
    if (key in other) stored[key] = other[key];
    delete other[key];
  }
  // These controls treat null as absent. Sending it back would delete the host's own setting.
  for (const key of [...COUCH_OVERRIDES, 'audio_sink', 'gamepad', 'amd_ltr_frames']) {
    if (other[key] != null) stored[key] = other[key];
    delete other[key];
  }
  const mode = choice(other.virtual_display_mode, VIRTUAL_DISPLAY_MODES);
  delete other.virtual_display_mode;
  const nested = Object.entries((client.config_overrides as Record<string, unknown> | null | undefined) ?? {}).filter(([key]) => VIRTUAL_DISPLAY_KEYS.includes(key));
  return {
    name: client.name,
    access_duration: client.access_end || client.access_ended ? 'current' : 'never',
    enabled: flag(client.enabled) !== false,
    perm: client.perm & PERM_ALL,
    output_name_override: text(client.output_name_override),
    display_mode: showField('display_mode', text(client.display_mode)),
    always_use_virtual_display: flag(client.always_use_virtual_display) === true,
    remember_display_mode: flag(client.remember_display_mode) === true,
    remembered_resolution: text(client.remembered_resolution),
    remembered_scale: typeof client.remembered_scale === 'number' ? String(client.remembered_scale) : '',
    background_stream: flag(client.background_stream) === true,
    virtual_display_mode: mode,
    ...(nested.length && !choice(client.virtual_display_mode, VIRTUAL_DISPLAY_MODES)
      ? { nested_display: { mode, stored: Object.fromEntries(nested) } }
      : {}),
    virtual_display_layout: choice(client.virtual_display_layout, VIRTUAL_DISPLAY_LAYOUTS),
    virtual_display_layout_set_by_user: flag(client.virtual_display_layout_set_by_user) === true,
    virtual_display_layout_learned_over: text(client.virtual_display_layout_learned_over),
    prefer_10bit_sdr: sdr === null ? '' : sdr ? 'on' : 'off',
    hdr_profile: text(client.hdr_profile),
    allow_client_commands: flag(client.allow_client_commands) !== false,
    stream_preset: savedPreset(stored[STREAM_PRESET]),
    display: Object.fromEntries(DISPLAY_OVERRIDES.map((key) => [key, shownDisplay(stored[key])])) as Draft['display'],
    gamepad: shownGamepad(stored.gamepad),
    ltr_frames: shownLtrFrames(stored.amd_ltr_frames),
    audio: Object.fromEntries(AUDIO_OVERRIDES.map((key) => [key, shownAudio(stored[key])])) as Draft['audio'],
    audio_sink: text(stored.audio_sink),
    couch: Object.fromEntries(COUCH_OVERRIDES.map((key) => [key, shownCouch(key, stored[key])])) as Draft['couch'],
    stored_overrides: stored,
    other_overrides: other,
    legacyPhaseLock: client.phase_lock == null || client.phase_lock === '' ? undefined : {
      value: client.phase_lock, nested: (client.config_overrides as Record<string, unknown> | null)?.phase_lock,
    },
    // As the host reads it: only true and "true" are on, so 1 and "yes" stay off.
    host_control: client.host_control === true || client.host_control === 'true',
    // Only a JSON true counts (Client::allows_pairing_approve).
    pairing_approve: client.pairing_approve === true,
    // Only a JSON true counts, as in Vibepollo.
    allow_sleep: client.allow_sleep === true,
    // Only a JSON true counts (Client::allows_restart_shutdown); no role grants it.
    allow_restart_shutdown: client.allow_restart_shutdown === true,
    // As the host reads it (Client::usb_answer): only a JSON true is a yes.
    allow_usb: client.allow_usb == null ? null : client.allow_usb === true,
    own_device: client.own_device === true,
    coop_join: storedCoopJoin(client.coop_join),
    shared_folders: readGrants(client.shared_folders),
    do: commandRows(client.do),
    undo: commandRows(client.undo),
  };
}

/**
 * The layout a stream learned for this device, as its label, while the host's layout still
 * lets it apply: the host ignores a learned layout once the app or host layout it replaced
 * changes, so the page must not say the device still uses it.
 */
export function learnedLayoutLabel(draft: Draft, hostLayout: string): string {
  const over = draft.virtual_display_layout_learned_over;
  if (!over || !draft.virtual_display_layout || draft.virtual_display_layout_set_by_user) return '';
  // An empty host layout is a console that has not read the setting yet: say nothing about a
  // difference it cannot know.
  if (hostLayout && over !== hostLayout) return '';
  return (
    VIRTUAL_DISPLAY_LAYOUTS.find((layout) => layout.value === draft.virtual_display_layout)?.label ??
    draft.virtual_display_layout
  );
}

type Command = { cmd: string; elevated: boolean };
export type Changes = Record<
  string,
  string | number | boolean | null | Command[] | Record<string, unknown>
>;

function commands(rows: CommandRow[]): Command[] {
  return rows.filter((row) => row.cmd.trim()).map((row) => ({ cmd: row.cmd.trim(), elevated: row.elevated }));
}

const keepsNestedDisplay = (draft: Draft) => draft.nested_display?.mode === draft.virtual_display_mode;

/** Keep an untouched control's original value, even if its select cannot represent it. */
function overrides(draft: Draft): Record<string, unknown> | null {
  const next = { ...draft.other_overrides };
  const legacy = draft.legacyPhaseLock;
  if (legacy && next.phase_lock === legacy.value && (legacy.nested == null || legacy.nested === '')) {
    if (legacy.nested === undefined) delete next.phase_lock;
    else next.phase_lock = legacy.nested;
  }

  const stored = draft.stored_overrides;
  function put(key: string, value: string, original: string, edited: string | number | boolean = value) {
    if (key in stored && value === original) next[key] = stored[key];
    else if (value !== '' && edited !== '') next[key] = edited;
  }

  for (const key of DISPLAY_OVERRIDES) {
    const value = draft.display[key];
    put(key, value, shownDisplay(stored[key]), key === 'dd_rotation_option' ? value : Number(value));
  }
  for (const key of AUDIO_OVERRIDES) {
    const value = draft.audio[key];
    put(key, value, shownAudio(stored[key]), value === 'on');
  }
  put('audio_sink', draft.audio_sink, text(stored.audio_sink), draft.audio_sink.trim());
  for (const key of COUCH_OVERRIDES) {
    const value = draft.couch[key];
    put(key, value, shownCouch(key, stored[key]), editedCouch(key, value));
  }
  put('gamepad', draft.gamepad, shownGamepad(stored.gamepad));
  put('amd_ltr_frames', draft.ltr_frames, shownLtrFrames(stored.amd_ltr_frames), Number(draft.ltr_frames));
  put(STREAM_PRESET, draft.stream_preset, savedPreset(stored[STREAM_PRESET]));
  if (keepsNestedDisplay(draft)) Object.assign(next, draft.nested_display?.stored);
  return Object.keys(next).length > 0 ? next : null;
}

/** The draft as the host stores it: null clears a per-device setting. */
function serialise(draft: Draft): Changes {
  return {
    name: draft.name.trim(),
    enabled: draft.enabled,
    access_duration: draft.access_duration,
    perm: draft.perm,
    output_name_override: draft.output_name_override || null,
    display_mode: storeField('display_mode', draft.display_mode.trim()) || null,
    always_use_virtual_display: draft.always_use_virtual_display,
    remember_display_mode: draft.remember_display_mode,
    // Turning it off forgets the kept resolution and scale.
    ...(draft.remember_display_mode ? {} : { remembered_resolution: null, remembered_scale: null }),
    background_stream: draft.background_stream,
    virtual_display_mode: keepsNestedDisplay(draft) ? null : draft.virtual_display_mode || null,
    virtual_display_layout: draft.virtual_display_layout || null,
    // Only a layout the user picked is theirs; one the host learned from a stream is not.
    virtual_display_layout_set_by_user: draft.virtual_display_layout && draft.virtual_display_layout_set_by_user ? true : null,
    prefer_10bit_sdr: draft.prefer_10bit_sdr === '' ? null : draft.prefer_10bit_sdr === 'on',
    hdr_profile: draft.hdr_profile || null,
    allow_client_commands: draft.allow_client_commands,
    config_overrides: overrides(draft),
    // The host takes only a boolean or null here; null removes the grant.
    host_control: draft.host_control ? true : null,
    pairing_approve: draft.pairing_approve ? true : null,
    allow_sleep: draft.allow_sleep ? true : null,
    allow_restart_shutdown: draft.allow_restart_shutdown ? true : null,
    // The owner's no is kept too: without an answer the device follows Keyboard and Mouse.
    allow_usb: draft.allow_usb,
    // null follows Launch apps; false keeps a device that launches apps out.
    coop_join: draft.coop_join,
    // null removes every grant.
    shared_folders: grantsValue(draft.shared_folders),
    // The host rejects a null command list, so an empty list is sent instead.
    do: commands(draft.do),
    undo: commands(draft.undo),
  };
}

/** Whether the device may use USB devices on this PC, as the host decides (Client::allows_usb). */
export function usesUsb(draft: Pick<Draft, 'perm' | 'allow_usb' | 'own_device'>): boolean {
  const both = PERM.KEYBOARD | PERM.MOUSE;
  const types = (draft.perm & both) === both;
  return draft.own_device ? draft.allow_usb ?? types : draft.allow_usb === true && types;
}

/** Whether `after` takes a folder away or leaves only reading where `before` could write. */
export function losesFolderAccess(before: FolderGrants, after: FolderGrants): boolean {
  return Object.entries(before).some(([id, access]) => !Object.hasOwn(after, id) || (access === 'write' && after[id] === 'read'));
}

/**
 * Whether saving ends the device's running stream. The host does that only when
 * the device is turned off, loses a permission bit, loses USB devices (its attached ones go
 * with the stream) or loses access to a shared folder; other edits, including Host control,
 * apply from the next request or stream.
 */
export function savingEndsStream(connected: boolean, before: Draft, after: Draft): boolean {
  return (
    connected &&
    ((before.enabled && !after.enabled) ||
      (before.perm & ~after.perm) !== 0 ||
      (usesUsb(before) && !usesUsb(after)) ||
      (joinsCoop(before.perm, before.coop_join) && !joinsCoop(after.perm, after.coop_join)) ||
      losesFolderAccess(before.shared_folders, after.shared_folders))
  );
}

/** Only the keys whose stored value would change. */
export function changes(before: Draft, after: Draft): Changes {
  const old = serialise(before);
  const changed: Changes = Object.fromEntries(
    Object.entries(serialise(after)).filter(([key, value]) => JSON.stringify(value) !== JSON.stringify(old[key])),
  );
  if (before.legacyPhaseLock && before.other_overrides.phase_lock !== after.other_overrides.phase_lock) {
    changed.phase_lock = null;
  }
  return changed;
}
