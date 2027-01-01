import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('https://192.168.6.69:47991/play/');
globalThis.window = new EventTarget();

let server;
let render;
let playPicture;
let gamepadLoop;
let workLib;
let guestLib;
let statsLib;
let PlayDock;
let PlayStatsCapsule;
let PrivacyCurtainControl;
let LiveCommandStage;
let AssistantCard;

before(async () => {
  server = await createTestServer();
  ({ render } = await server.ssrLoadModule('svelte/server'));
  playPicture = await server.ssrLoadModule('/src/play/play-picture.ts');
  gamepadLoop = await server.ssrLoadModule('/src/lib/webrtc/gamepad-loop.ts');
  workLib = await server.ssrLoadModule('/src/lib/webrtc/work.ts');
  guestLib = await server.ssrLoadModule('/src/lib/webrtc/guest.ts');
  statsLib = await server.ssrLoadModule('/src/lib/webrtc/stats.ts');
  PlayDock = (await server.ssrLoadModule('/src/play/PlayDock.svelte')).default;
  PlayStatsCapsule = (await server.ssrLoadModule('/src/play/PlayStatsCapsule.svelte')).default;
  PrivacyCurtainControl = (await server.ssrLoadModule('/src/components/overview/PrivacyCurtainControl.svelte')).default;
  LiveCommandStage = (await server.ssrLoadModule('/src/components/overview/LiveCommandStage.svelte')).default;
  AssistantCard = (await server.ssrLoadModule('/src/components/settings/AssistantCard.svelte')).default;
});

after(() => server?.close());

const src = (rel) => readFileSync(new URL(rel, import.meta.url), 'utf8');

function memoryStorage() {
  const map = new Map();
  return {
    map,
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => map.set(k, String(v)),
    removeItem: (k) => map.delete(k),
  };
}

// ---------- 1. Live Privacy Curtain Control ----------

test('api.privacyCurtain exposes status, setMode and dismiss endpoints with live stage and DisplaysPanel UI', () => {
  const apiSrc = src('./src/lib/api.ts');
  assert.match(apiSrc, /privacyCurtain:\s*\{[\s\S]*?'\/api\/privacy-curtain'[\s\S]*?'\/api\/privacy-curtain\/mode'[\s\S]*?'\/api\/privacy-curtain\/dismiss'/);

  // Hidden when null or neither active nor toggleable.
  assert.equal(render(PrivacyCurtainControl, { props: { curtain: null } }).body.replace(/<!--[\s\S]*?-->/g, '').trim(), '');
  assert.equal(
    render(PrivacyCurtainControl, {
      props: {
        curtain: { status: true, mode: 'off', active: false, emergency_dismissed: false, can_toggle: false, monitors_covered: 0 },
      },
    }).body.replace(/<!--[\s\S]*?-->/g, '').trim(),
    '',
  );

  // Toggleable off state shows Off / Blank / Poster without emergency Dismiss.
  const idleHtml = render(PrivacyCurtainControl, {
    props: {
      curtain: { status: true, mode: 'off', active: false, emergency_dismissed: false, can_toggle: true, monitors_covered: 0 },
    },
  }).body;
  assert.match(idleHtml, /aria-label="Privacy curtain"/);
  for (const label of ['Off', 'Blank', 'Poster']) assert.ok(idleHtml.includes(`>${label}<`), label);
  assert.doesNotMatch(idleHtml, />Dismiss</);

  // Active state shows emergency Dismiss and covered display count.
  const activeCurtain = { status: true, mode: 'blank', active: true, emergency_dismissed: false, can_toggle: true, monitors_covered: 2 };
  const shortcutHtml = (dismiss_shortcut) => render(PrivacyCurtainControl, {
    props: { curtain: { ...activeCurtain, dismiss_shortcut } },
  }).body;
  assert.match(shortcutHtml('Ctrl+Alt+Shift+Esc'), /Ctrl\+Alt\+Shift\+Esc/);
  assert.match(shortcutHtml(null), /End the stream to dismiss the curtain/);
  assert.doesNotMatch(shortcutHtml(undefined), /End the stream|Ctrl\+Alt/);
  const partial = { ...activeCurtain, monitors_covered: 1, monitors_total: 2, coverage_complete: false };
  const partialHtml = render(PrivacyCurtainControl, { props: { curtain: partial } }).body;
  assert.match(partialHtml, /Monitors covered 1\/2/);
  assert.doesNotMatch(partialHtml, /aria-pressed="true"/);
  const activeHtml = render(PrivacyCurtainControl, { props: { curtain: activeCurtain } }).body;
  assert.match(activeHtml, /2 displays/);
  assert.match(activeHtml, />Dismiss</);

  // LiveCommandStage mounts PrivacyCurtainControl with zero backdrop-filter.
  const stageStream = {
    uuid: 'pixel', device_name: 'Pixel 9', role: 'stream', state: 'RUNNING', encoder: 'amf', warnings: [],
    width: 1920, height: 1080, fps: 60, video_format: 1, hdr: false, vrr: false, encoder_bitrate_kbps: 20_000,
    pyrowave_minimum_kbps: null, pyrowave_recommended_kbps: null, audio_channels: 2, frames_sent: 10, bytes_sent: 10,
    idr_requests: 0, uptime_seconds: 60,
    performance: {
      fps: 60, bitrate_mbps: 18, encode_mean_ms: 2, encode_p95_ms: 2.5, encode_p99_ms: 3,
      host_processing_mean_ms: 3, host_processing_p95_ms: 4, host_processing_p99_ms: 5, host_processing_max_ms: 6,
      frame_age_mean_ms: 1, frame_age_p95_ms: 2, present_to_send_mean_ms: 3, send_interval_p99_ms: 8, sample_frames: 60,
      history: [],
    },
  };
  const stageHtml = render(LiveCommandStage, {
    props: { streams: [stageStream], curtain: activeCurtain, ondisconnect() {} },
  }).body;
  assert.match(stageHtml, /aria-label="Privacy curtain"/);
  assert.match(stageHtml, />Dismiss</);

  const curtainSrc = src('./src/components/overview/PrivacyCurtainControl.svelte');
  const curtainNoComments = curtainSrc.replace(/\/\*[\s\S]*?\*\/|<!--[\s\S]*?-->|^\s*\/\/.*$/gm, '');
  assert.doesNotMatch(curtainNoComments, /backdrop-filter|blur\(/i);
  // Its buttons keep the console's 44 px target from the shared button rule and shrink none of it.
  assert.match(src('./src/styles/base.css'), /button \{\s*min-width: var\(--control-height\);\s*min-height: var\(--control-height\);\s*\}/);
  for (const rule of curtainSrc.match(/\.curtain-pill[^{}]*\{[^}]*\}/g)) assert.doesNotMatch(rule, /height:|width:/);

  const displaysSrc = src('./src/components/maintenance/DisplaysPanel.svelte');
  assert.match(displaysSrc, /api\.privacyCurtain\.status\(\)/);
  assert.match(displaysSrc, /api\.privacyCurtain\.dismiss\(\)/);
  assert.match(displaysSrc, /Dismiss privacy curtain/);
});

// ---------- 2. /play Resolution & Frame Rate Picker + Volume & /guest Volume + Stats ----------

test('/play size/rate helpers derive 720p-4K & 30-120 fps options and persist to CHOICE_KEY', () => {
  const options = [
    { codec: 'hevc', width: 1280, height: 720, frameRates: [30, 60, 120], bitrateKbps: 10_000 },
    { codec: 'hevc', width: 1920, height: 1080, frameRates: [30, 60, 120], bitrateKbps: 20_000 },
    { codec: 'hevc', width: 2560, height: 1440, frameRates: [30, 60, 120], bitrateKbps: 35_000 },
    { codec: 'hevc', width: 3840, height: 2160, frameRates: [30, 60], bitrateKbps: 60_000 },
    { codec: 'h264', width: 1920, height: 1080, frameRates: [30, 60], bitrateKbps: 20_000 },
  ];

  const sizes = playPicture.sizeOptionsFor(options, 'hevc');
  assert.deepEqual(sizes.map((s) => s.label), ['1280 × 720', '1920 × 1080', '2560 × 1440', '3840 × 2160']);
  assert.deepEqual(sizes.map((s) => s.id), ['1280x720', '1920x1080', '2560x1440', '3840x2160']);

  const rates1080 = playPicture.rateOptionsFor(options, { codec: 'hevc', width: 1920, height: 1080, fps: 60 });
  assert.deepEqual(rates1080, [
    { fps: 30, label: '30 fps' },
    { fps: 60, label: '60 fps' },
    { fps: 120, label: '120 fps' },
  ]);

  // Moving from 1080p120 to 4K drops cleanly to 4K60 (highest <= 120).
  const switched4k = playPicture.chooseSize(options, { codec: 'hevc', width: 1920, height: 1080, fps: 120 }, 3840, 2160);
  assert.deepEqual(switched4k, { codec: 'hevc', width: 3840, height: 2160, fps: 60 });

  // Rate switch keeps active resolution and codec.
  const switched120 = playPicture.chooseRate(options, { codec: 'hevc', width: 2560, height: 1440, fps: 60 }, 120);
  assert.deepEqual(switched120, { codec: 'hevc', width: 2560, height: 1440, fps: 120 });

  // Persistence round-trip to CHOICE_KEY and corrupt-entry rejection.
  const store = memoryStorage();
  assert.equal(playPicture.CHOICE_KEY, 'rubylight.play.picture');
  playPicture.saveChoice(switched120, store);
  assert.deepEqual(playPicture.loadSavedChoice(store), switched120);
  store.setItem(playPicture.CHOICE_KEY, '{invalid');
  assert.equal(playPicture.loadSavedChoice(store), null);
  store.setItem(playPicture.CHOICE_KEY, JSON.stringify({ codec: 'vp9', width: 1920, height: 1080, fps: 60 }));
  assert.equal(playPicture.loadSavedChoice(store), null);

  // Volume clamping & stepping.
  assert.equal(playPicture.stepVolume(0.5, 0.05), 0.55);
  assert.equal(playPicture.stepVolume(0.02, -0.05), 0);
  assert.equal(playPicture.stepVolume(0.98, 0.05), 1);

  // PlayDock renders TV/D-pad-navigable Resolution, Frame rate, Codec pills and Volume slider.
  const dockHtml = render(PlayDock, {
    props: {
      title: 'Skybound',
      picture: 'HEVC · 1440p120',
      codecs: [{ id: 'hevc', name: 'HEVC' }, { id: 'av1', name: 'AV1' }],
      codec: 'hevc',
      sizes,
      size: '2560x1440',
      rates: rates1080,
      rate: 120,
      muted: false,
      volume: 0.75,
      stats: true,
      fullscreen: false,
      canFullscreen: true,
      source: 'xbox',
      onresume() {},
      oncodec() {},
      onsize() {},
      onrate() {},
      onvolume() {},
      onfullscreen() {},
      onmute() {},
      onstats() {},
      ondisconnect() {},
      onquit() {},
    },
  }).body;
  assert.match(dockHtml, /aria-label="Resolution"/);
  assert.match(dockHtml, /aria-label="Frame rate"/);
  assert.match(dockHtml, />1280 × 720</);
  assert.match(dockHtml, />1920 × 1080</);
  assert.match(dockHtml, />2560 × 1440</);
  assert.match(dockHtml, />3840 × 2160</);
  assert.match(dockHtml, />30 fps</);
  assert.match(dockHtml, />120 fps</);
  assert.match(dockHtml, /type="range"[^>]*data-nav[^>]*aria-label="Stream volume"/);
  assert.match(dockHtml, /75%/);
});

test('/guest exposes Volume slider synchronized with Mute, Stats toggle using PlayStatsCapsule, and GuestStream.stats()', async () => {
  const guestSrc = src('./src/guest/Guest.svelte');
  assert.match(guestSrc, /import PlayStatsCapsule from '\.\.\/play\/PlayStatsCapsule\.svelte'/);
  assert.match(guestSrc, /import \{[^}]*readStats[^}]*formatStreamDiagnostics|import \{[^}]*formatStreamDiagnostics[^}]*readStats/);
  assert.match(guestSrc, /<PlayStatsCapsule \{stats\} codec=\{codecLabel\}[^>]*\/>/);
  assert.match(guestSrc, /type="range"[\s\S]*?aria-label="Stream volume"/);
  assert.match(guestSrc, /onclick=\{toggleStats\}>Stats</);
  assert.match(guestSrc, /Copy diagnostics/);
  assert.doesNotMatch(guestSrc, /backdrop-filter/);

  // GuestStream.stats() delegates to pc.getStats() when live and returns null when closed.
  const fakeReport = new Map([['v', { type: 'inbound-rtp', kind: 'video' }]]);
  const stream = Object.create(guestLib.GuestStream.prototype);
  Object.assign(stream, { over: false, pc: { getStats: async () => fakeReport } });
  assert.equal(await stream.stats(), fakeReport);
  stream.over = true;
  assert.equal(await stream.stats(), null);
});

// ---------- 3. On-demand rAF Gamepad Polling & Idle Stop ----------

test('gamepad loop helpers and Play/Guest stop rAF cleanly when no pads (or Back key) are active', () => {
  assert.equal(gamepadLoop.countConnectedPads({ getGamepads: () => [] }), 0);
  assert.equal(gamepadLoop.countConnectedPads({ getGamepads: () => [null, null] }), 0);
  assert.equal(gamepadLoop.countConnectedPads({ getGamepads: () => [null, { index: 1 }, null, { index: 3 }] }), 2);
  assert.equal(gamepadLoop.countConnectedPads({ getGamepads: () => { throw new Error('blocked'); } }), 0);

  assert.equal(gamepadLoop.shouldPollGamepadLoop(0, false), false);
  assert.equal(gamepadLoop.shouldPollGamepadLoop(1, false), true);
  assert.equal(gamepadLoop.shouldPollGamepadLoop(0, true), true);

  // Play.svelte: no unconditional rAF in onMount; tracks gamepadconnected/disconnected + backKey.
  const playSrc = src('./src/play/Play.svelte');
  const playMount = playSrc.slice(playSrc.indexOf('onMount(() => {'), playSrc.indexOf('onDestroy(() => {'));
  assert.doesNotMatch(playMount, /requestAnimationFrame/, 'Play onMount must not start rAF unconditionally');
  assert.match(playMount, /connectedPads = countConnectedPads\(\);[\s\S]*?syncLoop\(\);/);
  assert.match(playSrc, /ongamepadconnected=\{onGamepadConnected\}/);
  assert.match(playSrc, /ongamepaddisconnected=\{onGamepadDisconnected\}/);
  assert.match(playSrc, /if \(gone \|\| !shouldPollGamepadLoop\(connectedPads, backKey\)\) return;/);
  const playDisconnect = playSrc.slice(playSrc.indexOf('function onGamepadDisconnected()'), playSrc.indexOf('function loop('));
  assert.match(playDisconnect, /pollPads\(pads, now/);
  assert.match(playDisconnect, /syncLoop\(\);/);

  // Guest.svelte: checks connectedPads before starting rAF and emits one release pass on disconnect.
  const guestSrc = src('./src/guest/Guest.svelte');
  assert.match(guestSrc, /ongamepadconnected=\{onGamepadConnected\}/);
  assert.match(guestSrc, /ongamepaddisconnected=\{onGamepadDisconnected\}/);
  assert.match(guestSrc, /if \(gone \|\| stream !== live \|\| connectedPads <= 0\) return;/);
  const guestDisconnect = guestSrc.slice(guestSrc.indexOf('function onGamepadDisconnected()'), guestSrc.indexOf('const syncPointerLock'));
  assert.match(guestDisconnect, /pollPads\(navigator\.getGamepads\?\.\(\) \?\? \[\]/);
  assert.match(guestDisconnect, /syncPadLoop\?\.\(\);/);
});

// ---------- 4. Web /work/ Bug Fixes ----------

test('/work hides Fallback to HEVC and refreshes live stream softly via keyframe', () => {
  const workSrc = src('./src/work/Work.svelte');
  assert.doesNotMatch(workSrc, /handleFallbackHevc|onfallbackhevc/);
  assert.doesNotMatch(workSrc, /canFallbackHevc/);

  // Retry stream uses live keyframe request; without a live stream the visit signs in again, and a
  // visit that has ended asks for a new code. It never replays a spent grant via attachWorkstation.
  const retryBody = workSrc.slice(workSrc.indexOf('function handleRetryStream()'), workSrc.indexOf('function handleResetDisplay()'));
  assert.match(retryBody, /stream\?\.isSignallingLive\(\)/);
  assert.match(retryBody, /stream\.requestKeyframe\(\)/);
  assert.doesNotMatch(retryBody, /attachWorkstation/);
  assert.match(retryBody, /return;\s+\}\s+retryVisit\(\);/);
  const visitBody = workSrc.slice(workSrc.indexOf('async function retryVisit()'), workSrc.indexOf('function handleRetryStream()'));
  assert.match(visitBody, /if \(retryBlocked\) return;/);
  assert.match(visitBody, /if \(!saved\) \{\s+returning = null;\s+phase = 'auth';/);

  // WorkStream.requestKeyframe sends {"type":"request-keyframe"} over open control channel without closing.
  const sent = [];
  const fakeStream = Object.create(workLib.WorkStream.prototype);
  Object.assign(fakeStream, {
    closed: false,
    sig: { closed: false },
    control: { readyState: 'open', send: (msg) => sent.push(JSON.parse(msg)) },
  });
  assert.equal(fakeStream.isSignallingLive(), true);
  assert.equal(fakeStream.requestKeyframe(), true);
  assert.deepEqual(sent, [{ type: 'request-keyframe' }]);
  fakeStream.sig.closed = true;
  assert.equal(fakeStream.isSignallingLive(), false);
  assert.equal(fakeStream.requestKeyframe(), false);
});

// ---------- 5. MCP Computer Use Setup Card ----------

test('the AI assistant page keeps live safety controls beside local setup', () => {
  const card = agent => render(AssistantCard, { props: { initial: {
    requests: true, enabled: true, local: true, agent, activity: [], proposals: [], devices: [],
    setup: { cursor: 'cursor://anysphere.cursor-deeplink/mcp/install?name=rubylight', vscode: 'vscode:mcp/install?local', codex:'codex', claude_code:'claude', other:'helper' },
  } } }).body.replace(/<!--[\s\S]*?-->/g, '');
  const active = card({ enabled:true, active: true, hotkey:'Ctrl+Alt+Esc', takeover_hotkey_registered:true, remaining_seconds:103 });
  for (const word of ['Pause','Take over','Using the separate display','Ctrl+Alt+Esc','Cursor','VS Code','Claude Code','Codex','Other']) assert.ok(active.includes(word), word);
  assert.doesNotMatch(active, /Reset|--dev|--http|token|password|192\.168\.|mcpServers/i);
  assert.match(card({ killed:true }), /Reset/);
  assert.match(card({ enabled:true, hotkey:'F11', takeover_hotkey_registered:false }), /Restore Ctrl\+Alt\+Esc/);
  assert.match(card({ enabled:true, hotkey:'Ctrl+Alt+Esc', takeover_hotkey_registered:false }), /Screen control is blocked/);
});

test('/play splits userMuted vs autoMuted so manual mute survives renegotiation and never shows autoplay banner', () => {
  const initial = { userMuted: false, autoMuted: false, volume: 1, lastNonZeroVolume: 1 };

  // Browser autoplay block sets autoMuted=true and shows banner; key/click unmute clears it.
  const blocked = playPicture.resolveStartAudioState(initial, true);
  assert.equal(blocked.autoMuted, true);
  assert.equal(blocked.userMuted, false);
  assert.equal(playPicture.isEffectivelyMuted(blocked), true);
  assert.equal(playPicture.showAutoplayMutedBanner(blocked), true);

  const unmuted = playPicture.applyAutoplayUnmute(blocked);
  assert.equal(unmuted.autoMuted, false);
  assert.equal(playPicture.isEffectivelyMuted(unmuted), false);
  assert.equal(playPicture.showAutoplayMutedBanner(unmuted), false);

  // Manual toggleMute sets userMuted=true, clears autoMuted, hides autoplay banner, and ignores key/click unmute().
  const manuallyMuted = playPicture.applyToggleMute(unmuted);
  assert.equal(manuallyMuted.userMuted, true);
  assert.equal(manuallyMuted.autoMuted, false);
  assert.equal(playPicture.isEffectivelyMuted(manuallyMuted), true);
  assert.equal(playPicture.showAutoplayMutedBanner(manuallyMuted), false);
  assert.deepEqual(playPicture.applyAutoplayUnmute(manuallyMuted), manuallyMuted);

  // Renegotiating codec/resolution/FPS with gesture/activation preserves userMuted=true!
  const afterRenegotiate = playPicture.resolveStartAudioState(manuallyMuted, false);
  assert.equal(afterRenegotiate.userMuted, true);
  assert.equal(afterRenegotiate.autoMuted, false);
  assert.equal(playPicture.isEffectivelyMuted(afterRenegotiate), true);

  // Clicking Sound while autoplay-muted unmutes directly instead of turning into manual mute.
  const toggledFromAutoplay = playPicture.applyToggleMute(blocked);
  assert.equal(toggledFromAutoplay.userMuted, false);
  assert.equal(toggledFromAutoplay.autoMuted, false);

  // Adjusting volume always clears autoMuted; volume=0 sets userMuted=true and hides autoplay banner.
  const volZero = playPicture.applySetVolume(blocked, 0);
  assert.equal(volZero.userMuted, true);
  assert.equal(volZero.autoMuted, false);
  assert.equal(playPicture.showAutoplayMutedBanner(volZero), false);
  const volHalf = playPicture.applySetVolume(volZero, 0.5);
  assert.equal(volHalf.userMuted, false);
  assert.equal(volHalf.autoMuted, false);
  assert.equal(volHalf.volume, 0.5);

  const playSrc = src('./src/play/Play.svelte');
  assert.match(playSrc, /let userMuted = \$state\(false\);/);
  assert.match(playSrc, /let autoMuted = \$state\(false\);/);
  assert.match(playSrc, /opened\.onmuted = \(\) => \{[\s\S]*?autoMuted = true;/);
  assert.match(playSrc, /\{#if showAutoplayBanner\}[\s\S]*?Sound is off\. Press a key or click to hear it\./);
  assert.doesNotMatch(playSrc, /\{#if muted\}[\s\S]*?Sound is off\. Press a key or click to hear it\./);
});

test('/play Recommended quality reset clears saved override, recalculates default, and renegotiates', () => {
  const store = memoryStorage();
  const custom = { codec: 'h264', width: 1280, height: 720, fps: 30 };
  playPicture.saveChoice(custom, store);
  assert.deepEqual(playPicture.loadSavedChoice(store), custom);
  playPicture.clearSavedChoice(store);
  assert.equal(playPicture.loadSavedChoice(store), null);
  assert.equal(playPicture.choicesEqual(custom, { ...custom }), true);
  assert.equal(playPicture.choicesEqual(custom, { ...custom, fps: 60 }), false);

  const dockHtml = render(PlayDock, {
    props: {
      title: 'Skybound',
      picture: 'H.264 · 720p30',
      codecs: [{ id: 'av1', name: 'AV1' }, { id: 'h264', name: 'H.264' }],
      codec: 'h264',
      recommended: false,
      recommendedPicture: 'AV1 · 1080p60',
      muted: false,
      stats: false,
      fullscreen: false,
      canFullscreen: true,
      source: 'xbox',
      onresume() {},
      oncodec() {},
      onrecommended() {},
      oncopydiagnostics() {},
      onfullscreen() {},
      onmute() {},
      onstats() {},
      ondisconnect() {},
      onquit() {},
    },
  }).body;
  assert.match(dockHtml, /aria-label="Picture quality reset"/);
  assert.match(dockHtml, /Recommended \(AV1 · 1080p60\)/);
  assert.match(dockHtml, /Copy diagnostics/);

  const playSrc = src('./src/play/Play.svelte');
  const resetBody = playSrc.slice(playSrc.indexOf('async function resetToRecommended()'), playSrc.indexOf('async function switchCodec('));
  assert.match(resetBody, /clearSavedChoice\(\);/);
  assert.match(resetBody, /hardwareCodecs\(receivable\)/);
  assert.match(resetBody, /defaultChoice\(options, preferred\)/);
  assert.match(resetBody, /await renegotiate\(\);/);
});

test('1-click Copy diagnostics formats metrics cleanly with ZERO IDs, tokens, or credentials in /play and /guest', () => {
  const full = statsLib.formatStreamDiagnostics({
    stats: {
      fps: 59.9,
      mbps: 18.44,
      rttMs: 4.3,
      codec: 'H265',
      width: 1920,
      height: 1080,
      lossPercent: 0.2,
      jitterMs: 1.5,
      decodeMs: 3.1,
      framesDropped: 0,
      chroma: null,
      refreshHz: 60,
    },
    codec: 'HEVC',
    width: 1920,
    height: 1080,
    fps: 60,
  });
  assert.equal(
    full,
    'Rubylight stream diagnostics | Stream: HEVC 1920 × 1080 @ 60 fps | fps: 60 | Bitrate: 18.4 Mbps | RTT: 4 ms | Loss: 0.2% | Decode: 3.1 ms | Dropped: 0',
  );
  assert.doesNotMatch(full, /token|secret|clientId|sessionId|192\.168|http/i);

  const sparse = statsLib.formatStreamDiagnostics({
    stats: null,
    codec: 'h264',
    width: 1280,
    height: 720,
    fps: 30,
  });
  assert.equal(
    sparse,
    'Rubylight stream diagnostics | Stream: H.264 1280 × 720 @ 30 fps | fps: – | Bitrate: – Mbps | RTT: – ms',
  );

  const capsuleHtml = render(PlayStatsCapsule, {
    props: { stats: null, codec: 'HEVC · 1080p60', oncopy: () => true },
  }).body;
  assert.match(capsuleHtml, /Copy diagnostics/);
  const capsuleSrc = src('./src/play/PlayStatsCapsule.svelte');
  assert.doesNotMatch(capsuleSrc, /backdrop-filter/);

  const playSrc = src('./src/play/Play.svelte');
  const guestSrc = src('./src/guest/Guest.svelte');
  assert.match(playSrc, /formatStreamDiagnostics\(/);
  assert.match(playSrc, /<PlayStatsCapsule \{stats\} codec=\{picture\} oncopy=\{copyDiagnostics\} \/>/);
  assert.match(guestSrc, /formatStreamDiagnostics\(/);
  assert.match(guestSrc, /<PlayStatsCapsule \{stats\} codec=\{codecLabel\} oncopy=\{copyDiagnostics\} \/>/);
});
