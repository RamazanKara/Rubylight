// The sentences the host itself sends to the console: refusals, warnings, advice. Read from the
// Rust sources, so nobody keeps a second list. The console matches a message by its English
// pattern (`hostText` in src/lib/i18n.ts); one that is not found stays English.
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

/** `rust/build.ps1` builds the console in a copy of this folder and says where the sources are. */
const RUST = process.env.RUBYLIGHT_RUST_SOURCES || fileURLToPath(new URL('../../', import.meta.url));

/** Where the words of the console's API come from. Nightjar's API and log lines are not shown here. */
const PLACES = [
  'host/native/src/play.rs',
  'host/web/src/web.rs', 'host/web/src/web', 'host/stream/src/web_sessions.rs',
  'host/webrtc/src/guests.rs', 'host/webrtc/src/guests', 'host/webrtc/src/workstation.rs',
  'host/webrtc/src/session/actor.rs', 'host/webrtc/src/server',
  'host/stream/src/nucleus', 'host/stream/src/steam.rs', 'host/stream/src/steam_account.rs', 'host/stream/src/playnite.rs', 'host/stream/src/playnite',
  'host/stream/src/updater.rs', 'host/stream/src/updater', 'host/stream/src/usb_doctor.rs', 'host/stream/src/usb_setup.rs', 'windows/io/src/usbip_doctor.rs', 'host/stream/src/telemetry.rs', 'host/stream/src/stream/dvr.rs',
  'host/stream/src/stream/game_audio.rs', 'host/stream/src/stream/game_audio', 'host/stream/src/display_session/mode_report.rs', 'host/stream/src/display_session/virtual_dd.rs',
  'core/session/src/multiclient.rs', 'core/session/src/session/link.rs', 'core/session/src/session/pacing.rs',
  'core/session/src/native/doctor.rs', 'core/media-policy/src/nvidia_enhance.rs', 'core/media-policy/src/enhancement_cost.rs',
  'host/stream/src/host_warnings.rs', 'host/stream/src/internet_play.rs', 'host/stream/src/internet_play', 'host/stream/src/steamgriddb/choices.rs',
  'host/stream/src/invites.rs', 'host/stream/src/state/library_file.rs', 'host/stream/src/session_actions.rs', 'host/stream/src/nvidia_component.rs', 'host/stream/src/gamepad_driver.rs',
  'host/stream/src/gamepad_driver/linux.rs', 'host/stream/src/gamescope.rs',
  'linux/io/src/process/boot.rs', 'linux/io/src/input/vgamepad.rs', 'linux/io/src/usbip_doctor.rs', 'linux/io/src/limiter.rs',
  'linux/io/src/workstation/supervisor/setup.rs',
  'host/stream/src/radeon_session.rs', 'host/stream/src/settings_backup.rs', 'host/stream/src/wake_relay.rs',
  'host/stream/src/webhooks.rs', 'host/stream/src/dvr_store.rs', 'host/stream/src/dvr_store', 'host/stream/src/quick_suspend.rs',
  'host/stream/src/workstation',
  'host/web/src/card_hdr.rs', 'host/stream/src/stream_tips.rs', 'host/stream/src/state/graphics_check.rs',
  '../client/protocol/native-api/src/mcp_ipc/assist/proposals.rs',
  '../client/protocol/traverse/src/overlay/messages.rs',
  'windows/io/src/audio_route/microphone/check.rs', 'windows/io/src/audio_route/microphone/usb.rs',
  'windows/io/src/firewall.rs', 'linux/io/src/firewall.rs', 'mac/io/src/firewall.rs',
  'windows/io/src/nucleus/session.rs', 'windows/io/src/nucleus/session/launch.rs',
  'windows/io/src/split_games.rs', 'windows/io/src/split_games/helper.rs',
  'host/stream/src/process/split_games.rs',
  'core/config/src', 'core/session/src/split_games.rs', 'core/session/src/log_analysis.rs', 'core/session/src/usbip_doctor.rs', 'core/session/src/quick_suspend',
  'core/session/src/settings_backup.rs', 'core/session/src/settings_backup', 'core/session/src/device_overrides.rs',
  'core/session/src/library', 'core/session/src/invites.rs', 'core/session/src/nucleus', 'core/session/src/wake',
  'core/session/src/steam/accounts/switch.rs', 'core/session/src/workstation', 'core/session/src/session_state.rs', 'core/session/src/hub_sync.rs',
  'core/media-policy/src/nvidia_component.rs', 'core/media-policy/src/encoder_gpu.rs', 'core/media-policy/src/radeon_profile.rs',
  'core/media-policy/src/quick_sync.rs', 'core/media-policy/src/nvenc_444.rs',
  'core/media-policy/src/display_swap_chain.rs', 'core/media-policy/src/display_conversion.rs',
];
/** Where the warnings under a stream and on the start page are raised, beside texts for logs and other apps. */
const WARNINGS = [
  'core/input-policy/src/unseen_pads.rs',
  'linux/graphics/src/encoder/interrupted/messages.rs',
  'core/media-policy/src/audio_dsp/mod.rs', 'core/media-policy/src/display_policy.rs', 'host/src/server.rs',
  'host/stream/src/controller_sessions.rs', 'host/stream/src/dsu.rs', 'host/stream/src/game_settings.rs', 'host/stream/src/hub_store.rs',
  'host/stream/src/mic.rs', 'host/stream/src/mic/usb.rs', 'host/stream/src/launch.rs', 'host/stream/src/launch/bitrate.rs', 'host/stream/src/launch/negotiate.rs', 'host/stream/src/launch/steps.rs',
  'host/gamestream/src/nvhttp/launch.rs', 'host/gamestream/src/nvhttp/launch_steps.rs', 'host/stream/src/process.rs', 'host/stream/src/nvidia_enhance.rs', 'host/stream/src/process/launch.rs',
  'host/stream/src/remote_display.rs', 'host/gamestream/src/rtsp_server.rs', 'host/stream/src/session_control.rs', 'host/stream/src/session_history.rs',
  'host/stream/src/state/codec_probe.rs', 'host/stream/src/state/encoder_starts.rs', 'host/stream/src/steamgriddb.rs', 'host/stream/src/stream/app_window.rs',
  'host/stream/src/stream/audio.rs', 'host/stream/src/stream/audio_haptics.rs', 'host/stream/src/stream/audio_sink.rs',
  'host/stream/src/stream/background.rs', 'host/stream/src/stream/capture.rs', 'host/stream/src/stream/capture_worker.rs',
  'host/stream/src/stream/clipboard_sync.rs', 'host/stream/src/stream/clipboard_sync/watch.rs', 'host/stream/src/stream/config.rs',
  'host/stream/src/stream/control/audio.rs', 'host/stream/src/stream/control/input.rs', 'host/stream/src/stream/control/isolated.rs', 'host/stream/src/stream/control/peer.rs',
  'host/stream/src/stream/hdr.rs', 'host/stream/src/stream/hdr_picture.rs', 'host/stream/src/stream/keyboard_layout.rs',
  'host/stream/src/stream/video.rs', 'host/stream/src/stream/video/run/encode.rs', 'host/stream/src/stream/video/setup.rs',
  'host/webrtc/src/input.rs', 'host/webrtc/src/input/sink.rs', 'host/webrtc/src/server.rs',
  'mac/io/src/audio_route.rs', 'mac/io/src/input/gamepads.rs',
  'windows/io/src/input/administrator.rs', 'windows/io/src/input/gamepads/attach.rs', 'windows/io/src/input/mouse_removal.rs', 'windows/io/src/input/virtual_route.rs', 'windows/io/src/nucleus/pads.rs',
];
/** Details of drivers and protocols stay in English: whoever acts on them searches for these words. */
const DRIVER_TALK = /\b(NaN|FEC|PyroWave|WGC|RTSP|Dolby|HLG|negotiated|FFmpeg's|Rebuilding capture|Capturing with|Windows Graphics Capture sent)\b/;
/** Parts of a sentence that a warning is put together from. */
const PARTS = new RegExp(`^(${[
  /the controller does not work until it does|the controller arrives as a Switch Pro controller instead/,
  /an? (DualSense|DualShock 4|Xbox controller)(, (which has|on which) .*)?|, (which keeps|without) its gyro/,
  /the Steam Controller|the controller with the on-screen Steam Controller controls/,
  /neither the Rubylight VHF input driver nor .*|(it|the virtual touchpad) could not be plugged in: \{error\}/,
  /\{SYSTEM\} (kept taking the main screen back|refused to make the virtual display the main screen again)/,
  /did not finish within 120 seconds|could not start \(\{error\}\)|ended with exit code \{code\}/,
  /Audio capture interrupted .*|Stream ended: \{error\}|DualSense USB attachment failed; .*|Controller setup has not finished: \{value\}|The encoder check failed: \{cause\}|sending silence until .*|reopening audio capture .*|Switch 2 Pro Controller unavailable .*|, or choose \{got\}| of \{value\}|Game \{value\}\. \{text\}/,
].map((part) => part.source).join('|')})$`);
const SKIP = /nucleus\/fake\.rs$|workstation\/session_rate\.rs$/;
/** Mostly names of games: only what ends as a sentence counts. */
const NAMES = /library\/battlenet\.rs$/;
/** Written into the co-op helper's own files or searched in its answers, or into the graphics card check's report, which is English for whoever reads it, or cut out of setup's answer. */
const NOT_SHOWN = /^(Use XInput Index|ProtoInput failed to \w+ inject|Written by Rubylight for streaming.*|\{MARKER\} .*|You stopped it\.|It made way for a stream\..*|Rubylight was checking this PC's encoders\..*|Mandatory ASLR|The virtual gamepad driver could not be set up:|The Rubylight service tries again within a day|Player \{value\}'s game instance)$/;
/** Answers no page shows: to a request none of them makes, to an API token, and the refusals of a start that only Nightjar and Moonlight get. */
const FOR_CLIENTS = new RegExp(`^(${[
  /CSRF token required|(POST|GET) required|Use GET or POST\.|Messages must be text|Unknown assistant action\./,
  /The (Work (permissions )?)?request is too large\.|Invalid Work permissions request\.|The setup check takes no body\./,
  /Playnite game ID and cover key are required|(Workstations|AI troubleshooting) requires a signed-in console\.|Sign in to the console to open this PC to guests\./,
  /Authenticate or pair first|This connection is already authenticated|Cannot authenticate while a pairing request is pending/,
  /Pairing over the unencrypted WebSocket needs .*|Reconnect and pair again: .*/,
  /This will close the active stream but leave .*|This device already has a Remote Input or Remote Monitor session\. .*|Remote (?:Input|Monitor) is off on this PC\. .*/,
  /Remote Input or Remote Monitor is running\. .*|An app is already running\. .*|The previous stream is still closing\. .*/,
].map((part) => part.source).join('|')})$`);
/** Only Windows shows it, in its list of what keeps the PC awake. */
const FOR_WINDOWS = /^Somebody uses the second desktop on this PC from a device$/;
/** Macros, and `.expect(…)`. A plain `error(…)` is an answer: `error(StatusCode::NOT_FOUND, "There is no such clip.")`. */
const LOGGED = /(?:\b(?:trace|debug|info|warn|error|trace_span|debug_span|info_span|println|eprintln|assert|assert_eq|assert_ne|debug_assert|debug_assert_eq|panic|unreachable|todo)!|\bexpect)\s*\($/;

/** Throws where a listed file is gone: its sentences would stay English and nobody would notice. */
function files(path) {
  if (statSync(path).isFile()) return [path];
  return readdirSync(path).sort().flatMap((name) => files(join(path, name)));
}

/** `{ key, file, line, kind: 'host' }` for every sentence. */
export function hostTexts() {
  return (known ??= read());
}

let known = null;

function read() {
  const found = [];
  for (const place of PLACES) {
    for (const path of files(join(RUST, place))) {
      const file = relative(RUST, path).replaceAll('\\', '/');
      if (!file.endsWith('.rs') || SKIP.test(file) || /\/(tests?|[^/]*_tests?)(\.rs$|\/)/.test(file)) continue;
      for (const text of sentences(readFileSync(path, 'utf8'))) {
        if (!NAMES.test(file) || text.key.endsWith('.')) found.push({ ...text, file, kind: 'host' });
      }
    }
  }
  for (const place of WARNINGS) {
    for (const text of sentences(readFileSync(join(RUST, place), 'utf8'))) {
      if (isWarning(text.key)) found.push({ ...text, file: place, kind: 'host' });
    }
  }
  return found;
}

/** Long enough to say what is wrong; the short ones there are names, states and answers to other apps. */
const isWarning = (key) => !DRIVER_TALK.test(key) && (PARTS.test(key) || key.endsWith('.') || (key.match(/\p{L}[\p{L}’'-]*/gu)?.length ?? 0) >= 9);

/** The sentences in one Rust source, outside comments, tests and log calls. */
export function sentences(source) {
  const out = [];
  const calls = [];
  // `all: &[…]` and `any: &[…]` are what the log analysis searches for, not what it says.
  const lists = [];
  let line = 1;
  let at = 0;
  let depth = 0;
  let testsAt = -1;
  const step = (to) => {
    for (; at < to; at++) if (source[at] === '\n') line++;
  };
  while (at < source.length) {
    const rest = source.slice(at, at + 12);
    if (rest.startsWith('//')) {
      const end = source.indexOf('\n', at);
      step(end < 0 ? source.length : end);
    } else if (rest.startsWith('/*')) {
      const end = source.indexOf('*/', at);
      step(end < 0 ? source.length : end + 2);
    } else if (/^#\[cfg\(te/.test(rest)) {
      if (/^#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))? )?mod \w+ \{/.test(source.slice(at, at + 300)) && testsAt < 0) testsAt = depth;
      step(at + 1);
    } else if (/^r#*"/.test(rest)) {
      const open = rest.match(/^r(#*)"/);
      const start = at + open[0].length;
      const end = source.indexOf(`"${open[1]}`, start);
      add(source.slice(start, end));
      step(end + 1 + open[1].length);
    } else if (rest[0] === '"') {
      let end = at + 1;
      while (source[end] !== '"') end += source[end] === '\\' ? 2 : 1;
      add(unescape(source.slice(at + 1, end)));
      step(end + 1);
    } else if (/^'(\\.|[^\\'])'/.test(rest)) {
      step(at + (rest[1] === '\\' ? 4 : 3));
    } else {
      const char = rest[0];
      if (char === '(') calls.push(LOGGED.test(source.slice(Math.max(0, at - 40), at + 1)));
      else if (char === ')') calls.pop();
      else if (char === '[') lists.push(/\b(all|any)\s*:\s*&\s*$/.test(source.slice(Math.max(0, at - 24), at)));
      else if (char === ']') lists.pop();
      else if (char === '{') depth++;
      else if (char === '}' && --depth === testsAt) testsAt = -1;
      step(at + 1);
    }
  }
  return out;

  function add(raw) {
    if (testsAt >= 0 || calls.includes(true) || lists.includes(true)) return;
    const key = pattern(raw);
    if (isSentence(key) || PARTS.test(key)) out.push({ key, line });
  }
}

const unescape = (text) => text
  .replace(/\\\r?\n\s*/g, '')
  .replace(/\\n/g, '\n').replace(/\\t/g, '\t').replace(/\\"/g, '"').replace(/\\'/g, "'")
  .replace(/\\u\{([0-9a-fA-F]+)\}/g, (_, code) => String.fromCodePoint(Number.parseInt(code, 16)))
  .replace(/\\\\/g, '\\');

/** `format!`'s placeholders under plain names: `{gpu:?}` is `{gpu}`, the first `{}` is `{value}`. */
function pattern(text) {
  const named = new Set([...text.matchAll(/\{([a-z_]\w*)/gi)].map((match) => camel(match[1])));
  let n = 0;
  const next = () => {
    for (;;) {
      const name = `value${n++ ? n : ''}`;
      if (!named.has(name)) return name;
    }
  };
  return text.replace(/\{\{|\}\}/g, (pair) => (pair === '{{' ? '\u0001' : '\u0002'))
    .replace(/\{(\w*)(?::[^}]*)?\}/g, (_, name) => (/^[a-z_]\w*$/i.test(name) ? `{${camel(name)}}` : `{${next()}}`))
    .replaceAll('\u0001', '{').replaceAll('\u0002', '}');
}

const camel = (name) => name.replace(/_+(\w)/g, (_, next) => next.toUpperCase());

/** Something to read: starts like a sentence and has at least three words, or two and no code signs. */
export function isSentence(text) {
  const value = text.trim();
  if (!/\s/.test(value) || NOT_SHOWN.test(value) || FOR_CLIENTS.test(value) || FOR_WINDOWS.test(value)) return false;
  if (!/^[“"{]?[\p{Lu}{]/u.test(value) || /\\0$|^[A-Z]:\\|\.pdf$|[<>]\w|::|=>|\b\w+=\S|;\s*$|^[A-Z0-9_ ]+$|\\\\|^SELECT |^HK|\{$/.test(value) || /\n\s*\n/.test(value)) return false;
  const plain = value.replace(/\{[^}]*\}/g, ' ');
  // "{adapter}: wake on magic packet": a change the host names for a device.
  if (/^\{\w+\}: \p{Ll}/u.test(value)) return true;
  const count = plain.match(/\p{L}[\p{L}’'-]+/gu)?.length ?? 0;
  if (!/^[“"]?\p{Lu}/u.test(value) && !/[.!?]$/.test(value)) return false;
  return count >= 3 || (count === 2 && /^[\p{L} ’'-]+[.!?]?$/u.test(plain));
}
