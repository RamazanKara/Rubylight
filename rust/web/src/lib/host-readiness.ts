import { linuxHost, windowsHost, macHost, posixHost } from './platform';
import { joinNames } from './i18n';
import type { Metadata, PowerStatus } from './api';

export type Tone = 'neutral' | 'ok' | 'warn' | 'danger';

/** What a fix button does on a click; `host-fixes.svelte.ts` makes the call. */
export type Fix =
  /** Applies the adapter changes `GET /api/power` listed, as the Power panel's Apply does. */
  | { kind: 'wake'; label: string; changes: string[]; previous: number | null }
  /** Saves settings that apply at once. */
  | { kind: 'settings'; label: string; values: Record<string, string | boolean>; done: string }
  /** Uses again what a warning says is left out since the graphics driver crashed. */
  | { kind: 'retry'; label: string; code: string }
  /** Has setup set a virtual driver (gamepad or display) up again. */
  | { kind: 'driver'; driver?: 'gamepad' | 'display'; label: string }
  /** Lets this host through Windows Firewall again. */
  | { kind: 'firewall'; label: string };

export interface Check {
  /** Stable: the key of its row and of its fix while that runs. */
  id: string;
  title: string;
  tone: Tone;
  /** Beside the title; empty for what is only good to know. */
  state: string;
  /** Home's title while this is the problem it leads with. */
  headline: string;
  /** One line: what the PC found. */
  text: string;
  /** What to do about a problem no button can solve. */
  help?: string;
  /** The host's own text, shown as is behind Details. */
  detail?: string;
  /** Where its settings are, and that link's label. */
  href?: string;
  settings?: string;
  /** Nothing streams until it's solved, so it comes before pairing a device. */
  blocking?: boolean;
  fix?: Fix;
  /** A host warning's code: dismissed rather than fixed. */
  warning?: string;
}

/** A fix that saves settings which apply at once. */
const setting = (label: string, values: Record<string, string | boolean>, done: string): Fix => ({ kind: 'settings', label, values, done });

const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;

const CAPTURE: Record<string, string> = {
  'idd-push': 'Direct driver push',
  wgc: linuxHost ? 'Desktop compositor' : 'Windows Graphics Capture',
  dxgi: 'Desktop Duplication',
  ddx: 'Desktop Duplication',
  amd: 'AMD Direct Capture',
};

const ENCODER_HELP = macHost
  ? undefined
  : 'Check Video encoder and Graphics card in Encoder settings: Automatic suits most PCs. If both are right, update or reinstall the graphics driver.';

function encoder(meta: Metadata): Check {
  const base = { id: 'encoder', title: 'Video encoder', href: '/settings/picture', settings: 'Encoder settings' };
  const status = meta.encoder_status;
  const warning = meta.warnings?.find((warning) => warning.code === 'video_encoder');
  const pause = meta.warnings?.find((item) => item.code === 'encoder_crash_amd');
  if (pause && warning?.message === pause.message) {
    return {
      ...base, tone: 'danger', state: 'Paused', blocking: true,
      headline: 'AMD video is paused', text: pause.message,
      fix: { kind: 'retry', label: 'Try again', code: pause.code },
    };
  }
  if (warning) {
    return {
      ...base, tone: 'danger', state: 'Retrying', blocking: true,
      headline: 'The video encoder can’t start',
      text: 'The video encoder could not start. Rubylight keeps retrying.',
      help: ENCODER_HELP,
      detail: warning.message,
    };
  }
  if (status.state === 'checking') {
    return { ...base, tone: 'neutral', state: 'Checking', headline: 'Checking the encoder', text: 'Testing which codecs the graphics card can encode.' };
  }
  const codecs = [
    status.h264 && 'H.264',
    status.hevc && 'HEVC',
    status.av1 && 'AV1',
    status.pyrowave && 'PyroWave',
  ].filter((codec): codec is string => Boolean(codec));
  if (status.state === 'failed' || !codecs.length) {
    return {
      ...base,
      tone: 'danger',
      state: 'Unavailable',
      blocking: true,
      headline: 'No video encoder',
      text: 'No video encoder available. Rubylight keeps retrying.',
      help: ENCODER_HELP,
    };
  }
  const full = yuv444(status.yuv444);
  if (!status.h264) {
    return {
      ...base,
      tone: 'warn',
      state: 'Limited',
      headline: 'Some devices can’t stream',
      text: `Encodes ${joinNames(codecs)}.${full} Devices that only decode H.264 can't stream.`,
    };
  }
  return { ...base, tone: 'ok', state: 'Ready', headline: 'Ready', text: `Encodes ${joinNames(codecs)}.${full}` };
}

/** The native YUV 4:4:4 modes as a sentence, empty when there are none. */
function yuv444(modes: string[] | undefined): string {
  const names = (modes ?? []).map((mode) => mode.replace(/ 4:4:4$/, ''));
  return names.length ? ` YUV 4:4:4 in ${joinNames(names)}.` : '';
}

/** Monitors Windows lists as on. */
const monitors = (meta: Metadata) => meta.capture_status.displays?.length ?? 0;

function virtualDisplay(meta: Metadata): Check {
  const base = { id: 'virtual-display', title: 'Virtual display', href: '/settings/picture', settings: 'Display settings' };
  const driver = meta.virtual_display;
  const on = meta.capture_status.virtual_display_configured;
  const detail = driver.reason || undefined;
  if (meta.capture_status.game_mode) {
    return {
      ...base, tone: 'neutral', state: 'Off', headline: 'Off',
      text: 'Game Mode has none. Streams show the PC’s own screen, as people at the PC see it. The setting counts in Desktop Mode.',
    };
  }
  if (driver.ready) {
    return on
      ? { ...base, tone: 'ok', state: 'Ready', headline: 'Ready', text: 'Streams use a virtual display.' }
      : { ...base, tone: 'neutral', state: 'Off', headline: 'Off', text: macHost ? 'Streams use a physical display.' : 'The driver is ready. Streams use a physical display.' };
  }
  if (driver.capable) {
    return {
      ...base, tone: 'warn', state: 'Not ready', headline: 'The virtual display isn’t ready',
      text: "The driver is installed but isn't ready yet.", detail,
    };
  }
  if (on) {
    // With a monitor on, one click streams it instead; without one nothing streams.
    const monitor = monitors(meta) > 0;
    return {
      ...base,
      tone: 'danger',
      state: 'Unavailable',
      blocking: !monitor,
      headline: 'The virtual display can’t open',
      text: "It's turned on, but the driver can't be opened.",
      ...(monitor
        ? { fix: setting('Stream a monitor instead', { virtual_display_mode: 'disabled' }, 'Streams use a monitor.') }
        : { help: 'Turn on a monitor to stream it instead, or restart this PC in case its display driver is still being installed.' }),
      detail,
    };
  }
  return { ...base, tone: 'neutral', state: 'Off', headline: 'Off', text: 'Not available. Streams use a physical display.', detail };
}

function audio(meta: Metadata): Check {
  const base = { id: 'audio', title: 'Audio', href: '/settings/sound', settings: 'Audio settings' };
  if (!meta.audio_enabled) {
    return { ...base, tone: 'neutral', state: 'Off', headline: 'Off', text: 'Audio streaming is turned off. Streams have no sound.' };
  }
  if (meta.audio_error) {
    return { ...base, tone: 'danger', state: 'Error', headline: 'No sound on streams', text: "Audio outputs can't be read.", detail: meta.audio_error };
  }
  const sinks = meta.audio_sinks ?? [];
  if (!sinks.length) {
    return { ...base, tone: 'warn', state: 'No output', headline: 'No sound on streams', text: 'No audio output was found on this PC. Turn on a speaker, headphones or a screen with sound.' };
  }
  const fallback = sinks.find((sink) => sink.default);
  const name = fallback ? fallback.name || fallback.description : '';
  return {
    ...base,
    tone: 'ok',
    state: 'Ready',
    headline: 'Ready',
    text: `${plural(sinks.length, 'output', 'outputs')} found.${name ? ` Default is ${name}.` : ''}`,
  };
}

function capture(meta: Metadata): Check {
  const base = { id: 'capture', title: 'Screen capture', href: '/settings/picture', settings: 'Video settings' };
  const status = meta.capture_status;
  const backend = status.configured_backend || 'auto';
  const method = backend === 'auto'
    ? 'Rubylight picks the capture method by itself.'
    : windowsHost && backend === 'idd-push'
      ? `Prefers ${CAPTURE[backend]} on Rubylight virtual displays, with Windows capture as fallback.`
      : `Uses ${CAPTURE[backend] ?? 'the configured capture method'}.`;
  if (status.error) {
    return {
      ...base, tone: 'danger', state: 'Error', blocking: true, headline: 'Displays can’t be read',
      text: posixHost ? 'The desktop did not list any displays.' : "Windows didn't list this PC's displays.", detail: status.error,
    };
  }
  if (status.permission) {
    return { ...base, tone: 'danger', state: 'Not allowed', blocking: true, headline: 'macOS doesn’t allow streaming yet', text: status.permission };
  }
  const displays = monitors(meta);
  if (displays && status.game_mode) {
    return {
      ...base, tone: 'ok', state: 'Ready', headline: 'Ready',
      text: 'Streams Game Mode at the display’s own resolution, without HDR or a mouse pointer. Touch and pen act as a mouse. It shows what Steam starts. For everything else, switch to Desktop Mode.',
    };
  }
  if (displays) {
    return { ...base, tone: 'ok', state: 'Ready', headline: 'Ready', text: `${method} ${plural(displays, 'display', 'displays')} found.` };
  }
  if (status.virtual_display_configured && meta.virtual_display.ready) {
    return { ...base, tone: 'ok', state: 'Ready', headline: 'Ready', text: `${method} No monitor is on; streams use the virtual display.` };
  }
  // The driver is ready but streams are set to use a monitor: one click streams the virtual display.
  const virtual = meta.virtual_display.ready && !status.virtual_display_configured;
  return {
    ...base,
    tone: 'warn',
    state: 'No display',
    blocking: true,
    headline: 'No display to stream',
    text: 'No active display was found.',
    ...(virtual
      ? { fix: setting('Use a virtual display', { virtual_display_mode: 'per_client' }, 'Streams use a virtual display.') }
      : { help: 'Turn on a monitor or set up a virtual display.' }),
  };
}

/**
 * Whether devices can wake this PC, from the adapter `/serverinfo` reports. Only a state
 * one click changes shows here; the rest is the Power panel's (Settings).
 */
export function wakeCheck(power: PowerStatus): Check | null {
  const target = power.wake.targets.find((target) => target.mac === power.wake.primary);
  if (!target) return null;
  const base = { id: 'wake', title: 'Wake from a device', href: '/settings/pc#sleep-and-wake', settings: 'Wake settings' };
  if (target.state === 'ready') {
    return { ...base, tone: 'ok', state: 'Ready', headline: 'Ready', text: 'Devices can wake this PC from sleep.' };
  }
  const changes = power.fix.changes ?? [];
  if (target.state !== 'needs_setup' || !changes.length || power.fix.running) return null;
  return {
    ...base,
    tone: 'warn',
    state: 'Off',
    headline: 'Devices can’t wake this PC',
    text: 'A wake setting of its network adapter is off. Turning it on restarts the adapter for a few seconds.',
    fix: { kind: 'wake', label: 'Turn on', changes, previous: power.fix.last?.at ?? null },
  };
}

interface HostWarning {
  code: string;
  title: string;
  /** The host's own text. */
  message: string;
}

/**
 * Warnings that only report something: what Rubylight changed, or does without. Streams work,
 * so they are good to know and never a problem. The tray stays "Ready" for the same ones
 * (`FOR_INFORMATION` in `host_warnings.rs`).
 */
const NOTES = new Set([
  'host_crashed', 'encoder_crash_focus', 'encoder_crash_codec', 'settings_retired', 'nvidia_limiter_retired',
  'display_layout_learned', 'codec_support', 'pyrowave_check', 'automatic_gpu', 'games_uncapped', 'network_cover',
  'firewall_part', 'gamescope_older', 'hook_timed_out',
]);

const WARNING_TITLES: Record<string, string> = {
  settings_retired: 'Settings replaced',
  nvidia_limiter_retired: 'NVIDIA frame limiter setting removed',
  display_layout_learned: 'Device display layout updated',
  codec_support: 'Codecs missing',
  automatic_gpu: 'Rubylight picked the graphics card',
  network_cover: 'A cover can’t be shown',
  dsu_server_port: 'Emulators get no controller motion',
  steamgriddb_key_refused: 'SteamGridDB refused the API key',
  settings_restore: 'The settings restore failed',
  game_settings_unwatched: 'Check a game’s settings',
  games_uncapped: 'No frame limiter for games',
  pyrowave_check: 'Codecs missing',
  firewall_blocked: posixHost ? 'A firewall blocks Rubylight' : 'Windows Firewall blocks Rubylight',
  firewall_rules: 'Windows Firewall blocks Rubylight',
  firewall_part: 'A firewall rule blocks some connections',
  webrtc_server: 'Browser streaming can’t start',
  update_failed: 'The automatic update failed',
  gamescope_older: 'Rubylight Gamescope is an older version',
  hook_timed_out: 'A program before the game took too long',
  display_driver_not_updated: 'The virtual display driver is not set up for this version',
  gamepad_driver_not_updated: 'The virtual gamepad driver is not set up for this version',
  windows_restart: 'Restart Windows to finish setup',
  gamepad_driver_broken: 'Controllers don’t work in games',
  gamepad_driver_waits: 'Controllers don’t work in games',
  gamepad_xbox_unseen: 'Games can’t see the controller type',
  gamepad_xbox_unseen_setup: 'Games can’t see the controller type',
  service_restart_limit: 'Rubylight had stopped',
  host_crashed: 'Rubylight had crashed',
  guest_port: 'Guest links don’t work',
  native_port: 'Nightjar’s own connection can’t start',
  work_encoder: 'The second desktop uses the processor',
  encoder_crash_focus: 'Static area sharpening is off',
  encoder_crash_codec: 'A codec is left out',
  encoder_crash_amd: 'AMD video is paused',
};

/** Where a warning's setting is, or what there is to know about it. */
const WARNING_LINKS: Record<string, { href: string; settings: string }> = {
  host_crashed: { href: '/troubleshoot#crashes', settings: 'Crash reports' },
  webrtc_server: { href: '/settings/network?setting=webrtc_port', settings: 'WebRTC signaling port' },
  guest_port: { href: '/settings/network?setting=webrtc_port', settings: 'WebRTC signaling port' },
  native_port: { href: '/settings/network?setting=port', settings: 'Base port' },
  automatic_gpu: { href: '/settings/picture?setting=adapter_name', settings: 'Graphics card' },
  dsu_server_port: { href: '/settings/sound?setting=dsu_server_port', settings: 'Motion server port' },
  steamgriddb_key_refused: { href: '/settings/games?setting=steamgriddb_api_key', settings: 'SteamGridDB API key' },
  update_failed: { href: '/settings/pc#updates', settings: 'Updates' },
  gamescope_older: { href: '/settings/pc#updates', settings: 'Updates' },
  settings_restore: { href: '/troubleshoot#backup', settings: 'Settings backup' },
  work_encoder: { href: '/workstations', settings: 'Second desktop' },
};

/** No device gets through to this PC, so pairing one can wait. */
const UNREACHABLE = new Set(['firewall_blocked', 'firewall_rules']);

/** The host's warnings beyond the checks: each shown until it's dismissed. */
export function hostWarnings(metadata: Metadata): HostWarning[] {
  return (metadata.warnings ?? [])
    // The encoder check shows this one, and it clears itself on recovery.
    .filter((warning) => warning.code !== 'video_encoder')
    .map((warning) => ({ ...warning, title: WARNING_TITLES[warning.code] ?? 'Rubylight warning' }));
}

/** A dismissed warning stays hidden until its text changes: the key it's hidden by. */
export const warningKey = (warning: { code: string; message: string }) => `${warning.code}\n${warning.message}`;

/** The checks; with the wake status, also whether devices can wake this PC. */
export function hostChecks(metadata: Metadata, power?: PowerStatus | null): Check[] {
  const wake = power && !macHost ? wakeCheck(power) : null;
  const checks = [encoder(metadata), virtualDisplay(metadata), audio(metadata), capture(metadata)];
  if (macHost && metadata.capture_status.input_denied) {
    checks.push({
      id: 'accessibility', title: 'Input', tone: 'warn', state: 'Not allowed', headline: 'Input devices',
      text: 'Check that Rubylight is allowed in System Settings, Privacy & Security, Accessibility.',
    });
  }
  return wake ? [...checks, wake] : checks;
}

export const isProblem = (check: Check) => check.tone === 'warn' || check.tone === 'danger';

/** Ranks a problem: what stops every stream, then what one click fixes, then the rest, host warnings last. */
const rank = (check: Check) => (check.blocking ? 0 : check.fix ? 1 : check.warning ? 3 : 2);

/** Every host warning not dismissed, as a row with its button; `dismissed` holds `warningKey`s. */
function warned(metadata: Metadata, dismissed: string[] = []): Check[] {
  return hostWarnings(metadata)
    .filter((warning) => warning.code !== 'encoder_crash_amd'
      || !metadata.warnings?.some((item) => item.code === 'video_encoder' && item.message === warning.message))
    .filter((warning) => !dismissed.includes(warningKey(warning)))
    .map((warning): Check => ({
      id: `warning:${warning.code}`,
      title: warning.title,
      ...(NOTES.has(warning.code) ? { tone: 'neutral', state: '' } as const : { tone: 'warn', state: 'Warning' } as const),
      headline: warning.title,
      text: warning.message,
      // Hidden, nothing would lead back to what is left out: such a warning has only its fix.
      ...(warning.code.startsWith('encoder_crash_')
        ? { fix: { kind: 'retry', label: 'Try again', code: warning.code } satisfies Fix }
        : { warning: warning.code }),
      ...(warning.code === 'gamepad_driver_broken'
        ? { fix: { kind: 'driver', label: 'Set up again' } satisfies Fix }
        : {}),
      ...(warning.code === 'gamepad_driver_not_updated'
        ? { fix: { kind: 'driver', label: 'Repair' } satisfies Fix }
        : {}),
      ...(warning.code === 'display_driver_not_updated'
        ? { fix: { kind: 'driver', driver: 'display', label: 'Repair' } satisfies Fix }
        : {}),
      ...(warning.code === 'gamepad_xbox_unseen'
        ? { fix: setting('Use Xbox 360 (works without focus)', { gamepad: 'xinput_x360' }, 'Controllers play as Xbox 360 (works without focus).') }
        : {}),
      ...WARNING_LINKS[warning.code],
      ...(warning.code === 'firewall_rules' ? { fix: { kind: 'firewall', label: 'Allow Rubylight' } satisfies Fix } : {}),
      ...(UNREACHABLE.has(warning.code) ? { blocking: true } : {}),
    }));
}

/** What needs a look, the one Home leads with first. */
export function problems(metadata: Metadata, power?: PowerStatus | null, dismissed?: string[]): Check[] {
  // Array sort is stable: equal ranks keep the checks' order.
  return [...hostChecks(metadata, power), ...warned(metadata, dismissed)].filter(isProblem).sort((a, b) => rank(a) - rank(b));
}

/** What is good to know and no problem. */
export const notes = (metadata: Metadata, dismissed?: string[]) => warned(metadata, dismissed).filter((check) => !isProblem(check));

/** The warning that `key` or its codec is left out since the graphics driver crashed, for the setting's own row. */
export function leftOut(metadata: Metadata | null | undefined, key: string): Check | undefined {
  const codec = { hevc_mode: 'HEVC', av1_mode: 'AV1' }[key];
  if (!metadata || (!codec && key !== 'encoder_focus')) return undefined;
  const id = codec ? 'warning:encoder_crash_codec' : 'warning:encoder_crash_focus';
  return warned(metadata).find((check) => check.id === id && (!codec || check.text.includes(codec)));
}

/** Whether Home lists the checks on its own: a check that warns, or a host warning not yet dismissed. */
export function needsAttention(metadata: Metadata, power?: PowerStatus | null): boolean {
  return problems(metadata, power).length > 0;
}

/** What Home's top leads with. */
export type Lead = 'unavailable' | 'checking' | 'live' | 'blocked' | 'pair' | 'problem' | 'ready';

/**
 * A stream in progress first; then what stops every stream; then pairing the first
 * device, which a problem that only limits streams never pushes down; then that problem.
 */
export function homeLead(state: {
  /** The PC's state could not be read. */
  unavailable: boolean;
  /** Details, streams and the running app have loaded. */
  loaded: boolean;
  live: boolean;
  paired: boolean;
  /** The encoder check still runs. */
  probing: boolean;
  /** The first of `problems`. */
  top: Check | undefined;
}): Lead {
  if (state.unavailable) return 'unavailable';
  if (!state.loaded) return 'checking';
  if (state.live) return 'live';
  if (state.top?.blocking) return 'blocked';
  if (!state.paired) return 'pair';
  if (state.top) return 'problem';
  return state.probing ? 'checking' : 'ready';
}
