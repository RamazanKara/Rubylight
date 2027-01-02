import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { heroGame, lastPlayed, readyCopy, pairedCopy } = await server.ssrLoadModule('/src/components/overview/now-playing.ts');
const { gameAccess, gameStep } = await server.ssrLoadModule('/src/components/overview/game-readiness.ts');
const { knownDevices, newlyPaired } = await server.ssrLoadModule('/src/components/devices/paired.ts');
const { applyFix, fixes } = await server.ssrLoadModule('/src/lib/host-fixes.svelte.ts');
const { problems } = await server.ssrLoadModule('/src/lib/host-readiness.ts');
const { dismiss, toasts } = await server.ssrLoadModule('/src/lib/feedback.svelte.ts');
const { session } = await server.ssrLoadModule('/src/lib/session.svelte.ts');

const source = (path) => readFileSync(new URL(`./src/${path}`, import.meta.url), 'utf8').replace(/\s+/g, ' ');
const apps = [
  { uuid: 'desktop', name: 'Desktop' },
  { uuid: 'portal', name: 'Portal 2', 'steam-id': '620', 'last-played': 1_700_000_000 },
  { uuid: 'hades', name: 'Hades II', 'playnite-id': 'h', 'last-played': 1_750_000_000 },
  { uuid: 'never', name: 'Never played', 'steam-id': '440' },
];

test('the hero shows the game that runs, else the one the stores last saw played', () => {
  assert.equal(lastPlayed(apps)?.name, 'Hades II');
  assert.equal(lastPlayed([apps[0], apps[3]]), null);
  assert.deepEqual(heroGame(apps, { appRunning: false }), { app: apps[2], name: 'Hades II', state: 'last' });
  // By uuid when the host names it: two apps may share a name.
  const running = { appRunning: true, paused: false, appName: 'Portal 2', app: { name: 'Portal 2', id: 2, uuid: 'portal' } };
  assert.deepEqual(heroGame(apps, running), { app: apps[1], name: 'Portal 2', state: 'running' });
  assert.equal(heroGame(apps, { ...running, paused: true }).state, 'paused');
  // An app no longer in the library still shows by its name.
  assert.deepEqual(heroGame(apps, { appRunning: true, paused: false, appName: 'Gone', app: { name: 'Gone', id: 9, uuid: null } }),
    { app: null, name: 'Gone', state: 'running' });
  assert.equal(heroGame([], { appRunning: false }), null);
});

test('game guidance checks enabled launch rights independently of pairing and Work access', () => {
  const tv = { enabled: true, perm: 0x03000000, grant: { view: true, control: true } };
  const handheld = { enabled: true, perm: 0x071f1f00 };
  const browser = { ...handheld, webrtc: { clientId: 'player' } };
  assert.equal(gameAccess([]), 'missing');
  assert.equal(gameAccess([{ ...handheld, enabled: false }]), 'disabled');
  assert.equal(gameAccess([tv, { ...handheld, enabled: false }]), 'restricted');
  assert.equal(gameAccess([tv, browser]), 'browser');
  assert.equal(gameAccess([browser, handheld]), 'ready');
  assert.equal(gameStep(null, null), null);
  assert.equal(gameStep('ready', apps), null);
  assert.equal(gameStep('ready', []).href, '/library');
  assert.equal(gameStep('ready', [{ 'not-installed': true }]).heading, 'No installed games');
  assert.equal(gameStep('restricted', apps).href, '/devices?view=paired');
  assert.equal(gameStep('unknown', apps).href, '/devices?view=paired');
  assert.equal(gameStep('browser', apps).href, '/devices?pair=qr');
  assert.equal(gameStep('missing', apps).href, '/devices?pair=qr');
});

test('a paired Home says where a game starts: the device, and this PC by name', () => {
  const plain = (text) => text.replace(/\u00a0/g, ' ');
  assert.equal(plain(readyCopy('Gaming PC')), 'Open Nightjar or Moonlight on your device and choose Gaming PC to play.');
  // The PC's name stays whole at a line break.
  assert.match(readyCopy('Gaming PC'), /Gaming\u00a0PC/);
  assert.equal(plain(readyCopy('  ')), 'Open Nightjar or Moonlight on your device and choose this PC to play.');
  assert.equal(plain(pairedCopy('Pixel 9', 'Gaming PC')), 'Open Nightjar or Moonlight on Pixel 9 and choose Gaming PC to play.');
  const overview = source('pages/Overview.svelte');
  // The idle hero and the just-paired one both name the way in, from one helper.
  assert.match(overview, /if \(paired\) return readyCopy\(metadata\?\.host_name\);/);
  assert.match(overview, /welcomed \? pairedCopy\(welcomed\.name, metadata\?\.host_name\)/);
});

test('while a device streams, Home puts its health below PC and connection status using the existing poll', () => {
  const overview = source('pages/Overview.svelte');
  assert.match(overview, /poll\(refreshSessions, 2000\)/);
  assert.match(overview, /const staged = \$derived\(lead === 'live' && streams\.length > 0\);/);
  assert.match(overview, /aria-label="PC status".*\{#if staged\}\s*<LiveCommandStage label="Live stream" \{streams\} \{game\} \{status\} stale=\{Boolean\(sessionsError\)\}/);
  assert.doesNotMatch(overview, /Active sessions|Connected devices|idleConnected/);
  const stage = source('components/overview/LiveCommandStage.svelte');
  assert.match(stage, /<span>\{network.label\}<\/span>.*\{network.now\}/);
  assert.match(stage, /<span>Host processing<\/span>/);
  // The stage holds every stream's row and Quit game, so Home shows neither a second time.
  assert.match(overview, /\{#if streams\.length && !staged\}/);
  assert.match(overview, /\{#if status\?\.appRunning && !staged\}<RunningApp/);
});

test('a device that pairs while the panel is open is the new one, never one already there', () => {
  const pixel = { uuid: 'pixel', name: 'Pixel 9' };
  const tv = { uuid: 'tv', name: 'TV' };
  assert.equal(newlyPaired(null, [pixel]), null, 'the first list is what was there');
  const known = knownDevices([tv]);
  assert.equal(newlyPaired(known, [tv]), null);
  assert.equal(newlyPaired(known, [tv, pixel]), pixel);
  assert.equal(newlyPaired(known, []), null);
  const panel = source('components/devices/PairPanel.svelte');
  // Home has no device poll of its own: the panel polls as often as Devices does, which hands it its list.
  assert.match(panel, /if \(clients !== undefined\) return; return poll\(loadClients, 5000\)/);
  assert.match(source('pages/Devices.svelte'), /<PairPanel \{clients\} onrefresh=\{load\} \/>/);
  assert.match(source('pages/Devices.svelte'), /poll\(\(\) => Promise\.all\(\[load\(\), loadUsb\(\)\]\), 5000\)/);
  // The device gets a confirmation card only after the list changes.
  assert.match(panel, /const added = newlyPaired\(known, current\);/);
  assert.match(panel, /<Button onclick=\{pairAnother\}>Pair another device<\/Button>/);
});

test('pairing leads an unpaired Home, the access choice waits for a second device, and pairing off offers only to allow it', () => {
  const panel = source('components/devices/PairPanel.svelte');
  assert.match(panel, /choosing = \$derived\(\(session\.metadata\?\.paired_devices \?\? 0\) > 0 && !pairingOff\)/);
  // What the device may do comes before the ways to let it in, and only while pairing is on.
  assert.match(panel, /\{:else if pairingOff\}[\s\S]*?\{:else\}\s*\{#if choosing\}\s*<details class="access">[\s\S]*?\{#if selected === 'pin'\}\{@render pinWay\(\)\}/);
  assert.doesNotMatch(panel, /class="step"|Type the PIN it shows here|Open the app on your device/);
  // Pairing off: the button that allows it, and no code or PIN to try. A code is only locked while the
  // settings file turns QR pairing off.
  assert.match(panel, /\{:else if pairingOff\}\s*<div class="allow">[\s\S]*?\{@render unlock\(\)\}\s*<\/div>\s*\{:else\}/);
  assert.match(panel, /\{#if !welcome && !pairingOff && selected === 'qr'\}\s*<section class="way qr-way"[\s\S]*?<QrPairing \{period\} access=\{granted\} first=\{firstDevice\} lock=\{qrOff \? unlock : undefined\}/);
  // A code keeps what it was made with, so the first device's rule needs a code of its own, also once
  // every device was unpaired while an older code showed.
  assert.match(panel, /const gone = \[\.\.\.\(known \?\? \[\]\)\]\.some\([\s\S]*?if \(gone\) refreshMetadata\(\)/);
  // The first device gets everything whatever was chosen, so only a choice on the page is sent.
  assert.match(panel, /granted = \$derived<Access>\(choosing \? access : 'play'\)/);
  assert.match(panel, /<PendingRequest \{request\} access=\{granted\}/);
  assert.match(panel, /<OtpPairing access=\{granted\} first=\{firstDevice\} \/>/);
  assert.match(source('components/devices/QrPairing.svelte'), /void access; void period; void first; untrack/);
  const qr = source('components/devices/QrPairing.svelte');
  // Locked, no code is asked for: a code made while pairing is off would expire unused.
  assert.match(qr, /if \(!inView \|\| !pageShown \|\| lock\) return;/);
  // Devices turns pairing on with its own button and goes straight to the code.
  const devices = source('pages/Devices.svelte');
  assert.match(devices, /onclick=\{allowPairing\}>Allow pairing<\/Button>/);
  assert.match(devices, /await refreshMetadata\(\);\s*await showPairing\(\);/);
  const overview = source('pages/Overview.svelte');
  // The checks below Home's top leave its problem out, so the PC's own words stand there.
  assert.match(overview, /heroProblem\?\.detail[^\n]*<p class="reason">\{heroProblem\.detail\}<\/p>/);
  assert.match(overview, /firstRun = \$derived\(Boolean\(metadata\) && !unavailable && !live && !top\?\.blocking && \(!paired \|\| welcomed !== undefined\)\)/);
  assert.match(overview, /<PairPanel bare onpaired=\{\(client\) => \(welcomed = client\)\}>\s*\{#snippet intro\(\)\}/);
  // Launchers sync by themselves: Home has no Add games, and leads immediately with the hero stage.
  assert.match(overview, /<h1 class="visually-hidden">Home<\/h1>/);
  assert.doesNotMatch(overview, /Add games|Choose a game in your streaming app/);
});

/** Answers the console's requests in order; each answer is [path, body] or [path, body, status]. */
function serve(answers) {
  const sent = [];
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    if (String(url).endsWith('/api/csrf-token')) return new Response('{"csrf_token":"t"}', { status: 200 });
    sent.push([init?.method ?? 'GET', String(url), init?.body ? JSON.parse(init.body) : undefined]);
    const [path, body, status = 200] = answers.shift() ?? ['', { error: 'unexpected' }, 500];
    assert.ok(String(url).includes(path), `${url} answered as ${path}`);
    return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
  };
  return { sent, restore: () => (globalThis.fetch = realFetch) };
}

const metadata = {
  paired_devices: 1, warnings: [],
  encoder_status: { state: 'ready', h264: true },
  virtual_display: { capable: true, ready: true, reason: '' },
  capture_status: { virtual_display_configured: false, displays: [], error: null },
  audio_enabled: false,
};

test('a settings fix saves exactly its keys on the click, silently', async () => {
  const [check] = problems(metadata);
  assert.equal(check.fix.label, 'Use a virtual display');
  const { sent, restore } = serve([
    ['/api/config', { status: true, restart_required: true, warning: null }],
    ['/api/metadata', { ...metadata, capture_status: { ...metadata.capture_status, virtual_display_configured: true } }],
  ]);
  let after = 'not called';
  const toastCount = toasts.length;
  try {
    await applyFix(check, (power) => (after = power));
  } finally {
    restore();
  }
  assert.deepEqual(sent[0], ['PATCH', '/api/config', { virtual_display_mode: 'per_client' }]);
  assert.equal(session.metadata.capture_status.virtual_display_configured, true);
  assert.equal(after, null);
  assert.equal(fixes.running, '');
  // Success toasts were dropped: the fix is silent, and only a failure is told.
  assert.equal(toasts.length, toastCount);
});

test('the firewall fix asks the host once, names the rules it turned off and says why Windows still blocks it', async () => {
  const rule = { code: 'firewall_rules', message: 'Windows Firewall rule "x" blocks incoming connections to the host.' };
  const blocked = { ...metadata, warnings: [rule] };
  const check = problems(blocked).find((found) => found.fix?.kind === 'firewall');
  const allowed = serve([['/api/firewall/allow', { status: true, turned_off: ['butterpollo.exe', 'x'] }], ['/api/metadata', { ...blocked, warnings: [] }]]);
  try {
    await applyFix(check);
  } finally {
    allowed.restore();
  }
  assert.deepEqual(allowed.sent.map(([method, url]) => `${method} ${url}`), ['POST /api/firewall/allow', 'GET /api/metadata']);
  assert.equal(session.metadata.warnings.length, 0);
  // Whoever wants a rule back finds it by its name, so the notice waits to be read.
  assert.equal(toasts.at(-1).message, 'Turned off in Windows Firewall: butterpollo.exe, x');
  assert.equal(toasts.at(-1).ms, 0);
  const count = toasts.length;
  const only = serve([['/api/firewall/allow', { status: true, turned_off: [] }], ['/api/metadata', { ...blocked, warnings: [] }]]);
  try {
    await applyFix(check);
  } finally {
    only.restore();
  }
  assert.equal(toasts.length, count, 'the warning is gone: that says it');
  const refused = serve([['/api/firewall/allow', { status: false, error: 'A rule of your company blocks it.' }, 409]]);
  try {
    await applyFix(check);
  } finally {
    refused.restore();
  }
  const said = JSON.stringify(toasts.at(-1));
  assert.match(said, /Windows Firewall still blocks Rubylight/);
  assert.match(said, /A rule of your company blocks it/);
  assert.equal(fixes.running, '');
});

test('the driver fix asks setup once, waits for its result and says only what is left to do', async () => {
  const gone = { code: 'gamepad_driver_broken', message: 'The virtual gamepad driver is missing.' };
  const running = { status: true, repairing: true, works: false, last: null };
  const ended = (last) => ({ status: true, repairing: false, works: !last?.error, last });
  const fixing = { ...metadata, warnings: [gone], capture_status: { ...metadata.capture_status, displays: [{ name: 'D1' }] } };
  const [check] = problems(fixing);
  assert.equal(check.fix.kind, 'driver');
  const realSetTimeout = globalThis.setTimeout;
  const run = async (answers) => {
    const { sent, restore } = serve(answers);
    const count = toasts.length;
    globalThis.setTimeout = (cb, ms, ...args) => realSetTimeout(cb, ms === 2000 ? 0 : ms, ...args);
    try {
      await applyFix(check);
    } finally {
      globalThis.setTimeout = realSetTimeout;
      restore();
    }
    assert.equal(fixes.running, '');
    return { sent, said: toasts.slice(count).map((toast) => JSON.stringify(toast)).join() };
  };
  const repair = ['/api/gamepad-driver/repair', { status: true }, 202];
  const done = await run([repair, ['/api/gamepad-driver', running], ['/api/gamepad-driver', ended({ at: 1, restart: false, error: null })], ['/api/metadata', { ...fixing, warnings: [] }]]);
  assert.deepEqual(done.sent.map(([method, url]) => `${method} ${url}`), [
    'POST /api/gamepad-driver/repair', 'GET /api/gamepad-driver', 'GET /api/gamepad-driver', 'GET /api/metadata',
  ]);
  assert.equal(done.said, '', 'the notice is gone: that says it');
  assert.equal(session.metadata.warnings.length, 0);
  const failed = await run([repair, ['/api/gamepad-driver', ended({ at: 2, restart: false, error: 'Signature refused.' })], ['/api/metadata', fixing]]);
  assert.match(failed.said, /could not be set up: Signature refused\./);
  const restart = await run([repair, ['/api/gamepad-driver', ended({ at: 3, restart: true, error: null })], ['/api/metadata', fixing]]);
  assert.match(restart.said, /Restart Windows to finish/);
  // Refused, as while something streams: the host's reason, and nothing is waited for.
  const refused = await run([['/api/gamepad-driver/repair', { status: false, error: 'Phone is streaming from this PC.' }, 409]]);
  assert.equal(refused.sent.length, 1);
  assert.match(refused.said, /was not set up/);
  assert.match(refused.said, /Phone is streaming from this PC\./);
});

test('the virtual display driver fix asks setup once and clears the warning when done', async () => {
  while (toasts.length) dismiss(toasts[0].id);
  const behind = { code: 'display_driver_not_updated', message: 'Run setup again.' };
  const running = { status: true, repairing: true, works: false, last: null };
  const ended = (last) => ({ status: true, repairing: false, works: !last?.error, last });
  const fixing = { ...metadata, warnings: [behind], capture_status: { ...metadata.capture_status, displays: [{ name: 'D1' }] } };
  const [check] = problems(fixing);
  assert.deepEqual(check.fix, { kind: 'driver', driver: 'display', label: 'Set up again' });
  const realSetTimeout = globalThis.setTimeout;
  const run = async (answers) => {
    const { sent, restore } = serve(answers);
    const count = toasts.length;
    globalThis.setTimeout = (cb, ms, ...args) => realSetTimeout(cb, ms === 2000 ? 0 : ms, ...args);
    try {
      await applyFix(check);
    } finally {
      globalThis.setTimeout = realSetTimeout;
      restore();
    }
    assert.equal(fixes.running, '');
    return { sent, said: toasts.slice(count).map((toast) => JSON.stringify(toast)).join() };
  };
  const repair = ['/api/display-driver/repair', { status: true }, 202];
  const done = await run([repair, ['/api/display-driver', running], ['/api/display-driver', ended({ at: 1, restart: false, error: null })], ['/api/metadata', { ...fixing, warnings: [] }]]);
  assert.deepEqual(done.sent.map(([method, url]) => `${method} ${url}`), [
    'POST /api/display-driver/repair', 'GET /api/display-driver', 'GET /api/display-driver', 'GET /api/metadata',
  ]);
  assert.equal(done.said, '');
  const failed = await run([repair, ['/api/display-driver', ended({ at: 2, restart: false, error: 'pnputil failed' })], ['/api/metadata', fixing]]);
  assert.match(failed.said, /The virtual display driver could not be set up: pnputil failed/);
  const restart = await run([repair, ['/api/display-driver', ended({ at: 3, restart: true, error: null })], ['/api/metadata', fixing]]);
  assert.match(restart.said, /The virtual display driver is set up\. Restart Windows to finish\./);
});

test('the wake fix applies the listed changes, waits for the host’s result and hands back the new status', async () => {
  const status = (running, last, state = 'needs_setup') => ({
    status: true,
    wake: { primary: 'aa', targets: [{ mac: 'aa', kind: 'ethernet', connected: true, route: true, broadcasts: [], state, checks: [] }],
      system: { sleep: 's3', modern_standby: false, hibernate: false, fast_startup: 'off', shutdown_wake: 'unknown' } },
    idle_sleep: { state: 'off', minutes: 0, reason: null, remaining_seconds: null },
    last_sleep: null,
    fix: { running, changes: running || state === 'ready' ? [] : ['Realtek: allow this device to wake the computer'], skipped: [], error: null,
      fast_startup_off_offered: true, last },
  });
  const [check] = problems({ ...metadata, capture_status: { ...metadata.capture_status, displays: [{ name: 'D1' }] } }, status(false, { at: 5, errors: [] }));
  assert.equal(check.id, 'wake');
  const { sent, restore } = serve([
    ['/api/power/wake/fix', { status: true, changes: ['Realtek: allow this device to wake the computer'], skipped: [] }, 202],
    ['/api/power', status(false, { at: 9, errors: [] }, 'ready')],
  ]);
  let after = null;
  const toastCount = toasts.length;
  const realSetTimeout = globalThis.setTimeout;
  globalThis.setTimeout = (cb, ms, ...args) => realSetTimeout(cb, ms === 2000 ? 0 : ms, ...args);
  try {
    await applyFix(check, (power) => (after = power));
  } finally {
    globalThis.setTimeout = realSetTimeout;
    restore();
  }
  // Fast Startup stays a choice of its own, in Wake settings.
  assert.deepEqual(sent[0], ['POST', '/api/power/wake/fix', { changes: ['Realtek: allow this device to wake the computer'], fast_startup_off: false }]);
  assert.equal(after.wake.targets[0].state, 'ready');
  // A wake fix that lands is silent now; only a still-running or failed one is told.
  assert.equal(toasts.length, toastCount);
  // The hero and diagnostics use the same confirmation, exercised in Console.browser.cjs.
  for (const name of ['pages/Overview.svelte', 'components/overview/HostReadiness.svelte']) {
    assert.match(source(name), /<ReviewFix /);
    assert.doesNotMatch(source(name), /applyFix\(/);
  }
});

test('a console that loses the host shows Cannot connect over the page and comes back by itself', async () => {
  const { heartbeat, unreachable } = await server.ssrLoadModule('/src/lib/session.svelte.ts');
  const { ApiError, TimeoutError } = await server.ssrLoadModule('/src/lib/api.ts');
  // No answer at all is the host gone; a refusal is an answer.
  assert.equal(unreachable(new TypeError('Failed to fetch')), true);
  assert.equal(unreachable(new TimeoutError(20_000)), true);
  assert.equal(unreachable(new ApiError(500, 'boom')), false);
  assert.equal(unreachable(new ApiError(401, 'signed out')), false);
  const before = { state: session.state, metadata: session.metadata, pending: session.pending, live: session.live, guestStatus: session.guestStatus };
  session.state = 'signed-in';
  const realFetch = globalThis.fetch;
  globalThis.fetch = async () => { throw new TypeError('Failed to fetch'); };
  try {
    // The pairing poll and the sign-in check both go unanswered: the page stays, under the notice.
    await heartbeat();
    assert.equal(session.state, 'signed-in');
    assert.equal(session.reconnecting, true);
    assert.equal(session.error, 'Failed to fetch');
    await heartbeat();
    assert.equal(session.reconnecting, true);
  } finally {
    globalThis.fetch = realFetch;
  }
  // The host is back: the next poll finds the sign-in and the notice goes.
  const { sent, restore } = serve([
    ['/api/auth/status', { credentials_configured: true, authenticated: true }],
    ['/api/metadata', metadata],
    ['/api/clients/pending', { status: true, requests: [] }],
    ['/api/session/status', { activeSessions: 1, appRunning: true, appName: 'Portal 2' }],
    ['/api/session-guests', { status: true, running: true, game: 'Portal 2', owner: 'Living Room TV', default_permission: 'play', waiting: [], guests: [] }],
  ]);
  try {
    await heartbeat();
    for (let wait = 0; wait < 50 && (sent.length < 5 || !session.live || !session.guestStatus); wait++) await new Promise((resolve) => setTimeout(resolve, 1));
  } finally {
    restore();
  }
  assert.equal(session.reconnecting, false);
  assert.equal(session.state, 'signed-in');
  assert.equal(session.error, '');
  // The command bar's live badge and guest banner are asked for with the rest, so they are right as soon as the host is back.
  assert.deepEqual(sent.map(([, url]) => url), ['/api/auth/status', '/api/metadata', '/api/clients/pending', '/api/session/status', '/api/session-guests']);
  assert.deepEqual(session.live, { streams: 1, app: 'Portal 2' });
  // The shell covers the page instead of replacing it, so unsaved edits survive the outage.
  const app = source('App.svelte');
  assert.match(app, /return poll\(heartbeat, 3000\);/);
  assert.match(app, /\{#if session\.reconnecting\}<div class="reconnecting">\{@render cannotConnect\(\)\}<\/div>\{\/if\}/);
  assert.match(app, /<div class="shell"[^>]* inert=\{session\.reconnecting\}/);
  Object.assign(session, before);
});
