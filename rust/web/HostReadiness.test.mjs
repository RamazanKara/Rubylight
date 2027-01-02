import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readFileSync } from 'node:fs';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { default: HostReadiness } = await server.ssrLoadModule('/src/components/overview/HostReadiness.svelte');
const { render } = await server.ssrLoadModule('svelte/server');
const { default: LeftOutNote } = await server.ssrLoadModule('/src/components/settings/LeftOutNote.svelte');
const { needsAttention, leftOut, notes, problems, homeLead, hostWarnings, wakeCheck, hostChecks } = await server.ssrLoadModule('/src/lib/host-readiness.ts');
const metadata = {
  encoder_status: { state: 'failed', h264: false, hevc: false, av1: false, pyrowave: false },
  warnings: [{ code: 'video_encoder', message: 'No video encoder available: AMF error 1. Retrying.' }],
  virtual_display: { capable: false, ready: false, reason: '' },
  capture_status: { virtual_display_configured: false, displays: [], error: null },
  audio_enabled: false,
};
const html = (changes = {}) => render(HostReadiness, {
  props: { metadata: { ...metadata, ...changes }, noted: notes({ ...metadata, ...changes }), error: null, checking: false, onrecheck: () => {} },
}).body;

test('a host warning alone makes Home show the checks and the warning', () => {
  const healthy = {
    ...metadata,
    warnings: [],
    encoder_status: { ...metadata.encoder_status, state: 'ready', h264: true, hevc: true },
    virtual_display: { capable: true, ready: true, reason: '' },
    capture_status: { virtual_display_configured: true, displays: [{ name: 'Display 1' }], error: null },
    audio_enabled: true,
    audio_sinks: [{ name: 'Speakers', description: 'Speakers', default: true }],
  };
  assert.equal(needsAttention(healthy), false);
  const firewall = { code: 'firewall_blocked', message: 'Windows Firewall rule "x" blocks incoming connections to the host.' };
  assert.equal(needsAttention({ ...healthy, warnings: [firewall] }), true);
  // Home lists the problems the hero doesn't name, ranked as the hero ranks them.
  const overview = readFileSync(new URL('./src/pages/Overview.svelte', import.meta.url), 'utf8');
  assert.match(overview, /found = \$derived\(metadata \? problems\(metadata, wakePower, fixes\.dismissed\)/);
  assert.match(overview, /showChecks = \$derived\(detailsOpen \|\| found\.length > \(heroProblem \? 1 : 0\) \|\| noted\.length > 0\)/);
});

test('host readiness shows the probe error even while a retry is running', () => {
  for (const state of ['failed', 'checking']) {
    const result = html({ encoder_status: { ...metadata.encoder_status, state } });
    assert.match(result, /No video encoder available: AMF error 1\. Retrying\./);
    assert.match(result, /Check Video encoder and Graphics card in Encoder settings/);
    assert.match(result, /href="\/settings\/expert\?setting=encoder"/);
    assert.doesNotMatch(result, /restart the host|Testing which codecs/);
  }
});

test('host readiness clears the warning when encoders recover', () => {
  const result = html({ warnings: [], encoder_status: { ...metadata.encoder_status, state: 'ready', h264: true } });
  assert.doesNotMatch(result, /No video encoder available|Retrying/);
  assert.match(result, /Encodes H\.264\./);
});

test('host readiness names the YUV 4:4:4 modes the encoder check found', () => {
  const ready = { ...metadata.encoder_status, state: 'ready', h264: true, hevc: true, av1: true };
  const full = html({ warnings: [], encoder_status: { ...ready, yuv444: ['H.264 4:4:4', 'HEVC 4:4:4', 'HEVC 10-bit 4:4:4'] } });
  assert.match(full, /Encodes H\.264, HEVC, and AV1\. YUV 4:4:4 in H\.264, HEVC, and HEVC 10-bit\./);
  for (const yuv444 of [[], undefined]) {
    const plain = html({ warnings: [], encoder_status: { ...ready, yuv444 } });
    assert.match(plain, /Encodes H\.264, HEVC, and AV1\./);
    assert.doesNotMatch(plain, /4:4:4/);
  }
});

test('host readiness escapes driver errors', () => {
  const result = html({ warnings: [{ code: 'video_encoder', message: 'No video encoder available: <script>alert(1)</script>. Retrying.' }] });
  assert.match(result, /&lt;script/);
  assert.doesNotMatch(result, /<script>alert/);
});

test('host readiness names driver push and explains its display scope without claiming it is active', () => {
  const capture_status = { ...metadata.capture_status, configured_backend: 'idd-push', displays: [{ name: 'DISPLAY1' }] };
  const result = html({ capture_status });
  assert.match(result, /Prefers Direct driver push on Rubylight virtual displays/);
  assert.match(result, /Windows capture as fallback/);
  assert.doesNotMatch(result, /Uses the configured capture method/);
});

test('host readiness writes notes in the text face and opens them only for problems', () => {
  const reason = 'Only the Rubylight service may open the virtual display driver.';
  const healthy = { warnings: [], encoder_status: { ...metadata.encoder_status, state: 'ready', h264: true } };
  const off = html({ ...healthy, virtual_display: { capable: false, ready: false, reason } });
  assert.match(off, new RegExp(`<p class="detail[^"]*">${reason}</p>`));
  assert.doesNotMatch(off, /class="[^"]*\bmono\b/);
  assert.doesNotMatch(off, /<details open/);
  const broken = html({
    ...healthy,
    virtual_display: { capable: false, ready: false, reason },
    capture_status: { ...metadata.capture_status, virtual_display_configured: true },
  });
  assert.match(broken, /<details open[^>]*>\s*<summary[^>]*>Details<\/summary>\s*<p class="detail[^"]*">Only the Rubylight/);
  assert.match(broken, /Turn on a monitor to stream it instead/);
});

test('host readiness lists the host warnings with a way to dismiss each', () => {
  const healthy = {
    encoder_status: { ...metadata.encoder_status, state: 'ready', h264: true },
    capture_status: { ...metadata.capture_status, displays: [{ name: 'DISPLAY1' }] },
  };
  const result = html({
    ...healthy,
    warnings: [
      { code: 'video_encoder', message: 'No video encoder available: AMF error 1. Retrying.' },
      { code: 'settings_retired', message: 'Replaced settings from Apollo: <encoder>.' },
      { code: 'firewall_blocked', message: 'Windows Firewall rule "butterpollo.exe" blocks incoming connections to the host.' },
    ],
  });
  assert.match(result, /Settings replaced/);
  assert.match(result, /Replaced settings from Apollo: &lt;encoder>\./);
  assert.match(result, /Windows Firewall blocks Rubylight/);
  assert.equal(result.match(/>Dismiss</g)?.length, 2, 'the encoder warning stays with its check');
  assert.match(result, /Needs attention/);
  const quiet = html({ ...healthy, warnings: [] });
  assert.doesNotMatch(quiet, /Dismiss|Needs attention|Good to know/);
});

test('what the tray stays Ready for is good to know: Home says Ready and lists it calmly', () => {
  // The same codes as the host's: tray and console never disagree on whether something is wrong.
  const host = (path) => readFileSync(new URL(`../host/stream/src/${path}`, import.meta.url), 'utf8');
  const sources = host('host_warnings.rs') + host('state/encoder_starts.rs');
  const names = /const FOR_INFORMATION: \[&str; \d+\] = \[([^\]]+)\]/.exec(sources)[1].split(',').map((name) => name.trim()).filter(Boolean);
  const codes = names.map((name) => name.startsWith('"') ? JSON.parse(name) : new RegExp(`const ${name}: &str =\\s*"([a-z_]+)"`).exec(sources)[1]);
  assert.ok(codes.length > 9 && codes.includes('games_uncapped') && codes.includes('network_cover'), codes.join());
  const noted = { ...ready, warnings: codes.map((code) => ({ code, message: `About ${code}.` })) };
  assert.deepEqual(problems(noted), []);
  assert.deepEqual(notes(noted).map((note) => note.warning ?? note.fix.code).sort(), [...codes].sort());
  assert.equal(needsAttention(noted), false);
  const lead = (metadata) => homeLead({ unavailable: false, loaded: true, live: false, paired: true, probing: false, top: problems(metadata)[0] });
  assert.equal(lead(noted), 'ready');
  // One that is dismissed is gone until its text changes, as any warning.
  assert.equal(notes(noted, ['games_uncapped\nAbout games_uncapped.']).length, codes.length - 1);
  for (const compact of [true, false]) {
    const shown = render(HostReadiness, { props: { metadata: noted, noted: notes(noted), error: null, checking: false, onrecheck() {}, compact } }).body;
    assert.match(shown, /Good to know/);
    assert.match(shown, /No frame limiter for games/);
    assert.doesNotMatch(shown, /Needs attention|Rubylight warning/);
    // No amber: a row says what it is about and how to put it away.
    assert.doesNotMatch(shown, /class="[^"]*\bwarning\b/);
    assert.equal(shown.match(/>Dismiss</g).length, codes.filter((code) => !code.startsWith('encoder_crash_')).length);
    assert.equal(shown.match(/Try again/g).length, 2, 'what a driver crash left out keeps its button');
  }
  // A problem beside them leads and stays amber.
  const both = { ...noted, audio_sinks: [] };
  assert.deepEqual(problems(both).map((check) => check.id), ['audio']);
  const mixed = render(HostReadiness, { props: { metadata: both, noted: notes(both), error: null, checking: false, onrecheck() {}, compact: true } }).body;
  assert.ok(mixed.indexOf('Needs attention') < mixed.indexOf('Good to know') && mixed.includes('Needs attention'));
  // Nobody's first look at Rubylight: with no device paired yet, Home has one thing to say.
  const overview = readFileSync(new URL('./src/pages/Overview.svelte', import.meta.url), 'utf8');
  assert.match(overview, /noted = \$derived\(metadata && \(paired \|\| detailsOpen\) \? notes\(metadata, fixes\.dismissed\) : \[\]\)/);
});

test('every warning of the PC has a title of its own', () => {
  const codes = ['automatic_gpu', 'network_cover', 'dsu_server_port', 'steamgriddb_key_refused', 'settings_restore', 'game_settings_unwatched'];
  for (const { code, title } of hostWarnings({ warnings: codes.map((code) => ({ code, message: 'x' })) })) assert.notEqual(title, 'Rubylight warning', code);
});

test('a crash of an earlier run is named, leads to its report and can be dismissed', () => {
  const crashed = { code: 'host_crashed', message: 'Rubylight crashed in nvwgf2umx.dll and was started again. If this comes back, download the support bundle under Help and report it.' };
  const [found] = notes({ ...ready, warnings: [crashed] });
  assert.equal(found.headline, 'Rubylight had crashed');
  assert.equal(found.href, '/troubleshoot#crashes');
  assert.equal(found.warning, 'host_crashed');
  assert.equal(found.fix, undefined);
  const shown = html({ ...ready, warnings: [crashed] });
  assert.match(shown, /crashed in nvwgf2umx\.dll/);
  assert.match(shown, /href="\/troubleshoot#crashes"/);
  assert.match(shown, />Crash reports</);
  assert.match(shown, />Dismiss</);
  // Where it was is on the page it leads to.
  const panel = readFileSync(new URL('./src/components/maintenance/CrashPanel.svelte', import.meta.url), 'utf8');
  for (const field of ['place?.module', 'place.offset', 'place.module_version', 'place?.code']) assert.ok(panel.includes(`crash.${field}`), field);
});

test('a firewall rule in the way is solved by a click where the host may change it, else the text says how', () => {
  const rule = { code: 'firewall_rules', message: 'Windows Firewall rule "butterpollo.exe" blocks incoming connections to the host.' };
  const [found] = problems({ ...ready, warnings: [rule] });
  assert.equal(found.headline, 'Windows Firewall blocks Rubylight');
  assert.deepEqual(found.fix, { kind: 'firewall', label: 'Allow Rubylight' });
  const shown = html({ ...ready, warnings: [rule] });
  assert.match(shown, /Allow Rubylight/);
  assert.match(shown, />Dismiss</);
  const [blocked] = problems({ ...ready, warnings: [{ ...rule, code: 'firewall_blocked' }] });
  assert.equal(blocked.headline, found.headline);
  assert.equal(blocked.fix, undefined);
});

test('a firewall rule for some connections only is named without a button, and Home stays ready', () => {
  const part = { code: 'firewall_part', message: 'Windows Firewall rule "No TV" blocks some connections that streams need.' };
  const noted = { ...ready, warnings: [part] };
  assert.deepEqual(problems(noted), []);
  assert.equal(needsAttention(noted), false);
  const [found] = notes(noted);
  assert.equal(found.headline, 'A firewall rule blocks some connections');
  assert.equal(found.fix, undefined);
  const shown = html(noted);
  assert.match(shown, /"No TV" blocks some connections/);
  assert.match(shown, />Dismiss</);
  assert.doesNotMatch(shown, /Allow Rubylight|Needs attention/);
});

test('a gamepad driver that is gone is set up again by a click, one that waits for Windows is not', () => {
  const gone = { code: 'gamepad_driver_broken', message: "The virtual gamepad driver is missing on this PC, so controllers don't work in games." };
  const [found] = problems({ ...ready, warnings: [gone] });
  assert.equal(found.headline, 'Controllers don’t work in games');
  assert.deepEqual(found.fix, { kind: 'driver', label: 'Set up again' });
  // Who plays with mouse and keyboard may hide it.
  assert.equal(found.warning, 'gamepad_driver_broken');
  const shown = html({ ...ready, warnings: [gone] });
  assert.match(shown, /is missing on this PC/);
  assert.match(shown, /Set up again/);
  assert.match(shown, />Dismiss</);
  const [waits] = problems({ ...ready, warnings: [{ code: 'gamepad_driver_waits', message: 'Windows has to restart.' }] });
  assert.equal(waits.headline, 'Controllers don’t work in games');
  assert.equal(waits.fix, undefined);
});

test('a controller type this Windows can’t show to games is replaced by a click', () => {
  const unseen = { code: 'gamepad_xbox_unseen', message: 'This Windows has no driver for them.' };
  const [found] = problems({ ...ready, warnings: [unseen] });
  assert.equal(found.headline, 'Games can’t see the controller type');
  assert.equal(found.fix.kind, 'settings');
  assert.deepEqual(found.fix.values, { gamepad: 'xinput_x360' });
  assert.match(html({ ...ready, warnings: [unseen] }), /Use Xbox 360 \(works without focus\)/);
  // An older gamepad driver doesn't have that type: setup first, and no click that breaks every stream.
  const [older] = problems({ ...ready, warnings: [{ code: 'gamepad_xbox_unseen_setup', message: 'Run Rubylight setup again.' }] });
  assert.equal(older.headline, found.headline);
  assert.equal(older.fix, undefined);
});

test('a driver that stayed behind after an update has its own title, and Updates claims no plain success', async () => {
  const { hostWarnings } = await server.ssrLoadModule('/src/lib/host-readiness.ts');
  const warnings = ['display_driver_not_updated', 'gamepad_driver_not_updated'].map((code) => ({ code, message: 'Run setup again.' }));
  assert.deepEqual(hostWarnings({ warnings }).map((warning) => warning.title), [
    'The virtual display driver is not set up for this version',
    'The virtual gamepad driver is not set up for this version',
  ]);
  const panel = readFileSync(new URL('./src/components/maintenance/UpdatesPanel.svelte', import.meta.url), 'utf8');
  const behind = panel.indexOf("{#if lastInstall.phase === 'installed' && driversFailed}");
  assert.ok(behind > 0 && behind < panel.indexOf('successfully.'));
  // Null or gone once every driver is repaired.
  assert.match(panel, /driversFailed = \$derived\(Boolean\(lastInstall\?\.drivers_failed\)\)/);
  // The Repair button is right beside the warning; no text sends players to GitHub Releases.
  const driverBlock = panel.slice(behind, panel.indexOf("{:else if lastInstall.phase === 'installed'}"));
  assert.doesNotMatch(driverBlock, /release page/i);
  assert.match(driverBlock, /driverRepairChecks|driverRepairs/);
  const [gamepadBehind] = problems({ ...ready, warnings: [{ code: 'gamepad_driver_not_updated', message: 'Run setup again.' }] });
  assert.deepEqual(gamepadBehind.fix, { kind: 'driver', label: 'Repair' });
  const [displayBehind] = problems({ ...ready, warnings: [{ code: 'display_driver_not_updated', message: 'Run setup again.' }] });
  assert.deepEqual(displayBehind.fix, { kind: 'driver', driver: 'display', label: 'Repair' });
});

test('actionable host warnings link straight to their settings or troubleshoot page', () => {
  const linked = [
    ['dsu_server_port', '/settings/sound?setting=dsu_server_port', 'Motion server port'],
    ['steamgriddb_key_refused', '/settings/games?setting=steamgriddb_api_key', 'SteamGridDB API key'],
    ['guest_port', '/settings/network?setting=webrtc_port', 'WebRTC signaling port'],
    ['update_failed', '/settings/pc#updates', 'Updates'],
    ['settings_restore', '/troubleshoot#backup', 'Settings backup'],
    ['work_encoder', '/workstations', 'Second desktop'],
  ];
  for (const [code, href, settings] of linked) {
    const [found] = problems({ ...ready, warnings: [{ code, message: 'Warning.' }] });
    assert.equal(found.href, href, code);
    assert.equal(found.settings, settings, code);
  }
  const [gamescope] = notes({ ...ready, warnings: [{ code: 'gamescope_older', message: 'Older.' }] });
  assert.equal(gamescope.href, '/settings/pc#updates');
  assert.equal(gamescope.settings, 'Updates');
});

// A PC whose checks all pass, for the tests below to break one thing at a time.
const ready = {
  paired_devices: 1,
  warnings: [],
  encoder_status: { state: 'ready', h264: true, hevc: true, av1: false, pyrowave: false },
  virtual_display: { capable: true, ready: true, reason: '' },
  capture_status: { virtual_display_configured: true, displays: [{ name: 'DISPLAY1' }], error: null },
  audio_enabled: true,
  audio_sinks: [{ name: 'Speakers', description: 'Speakers', default: true }],
};
const wake = (state, changes = ['Realtek: allow this device to wake the computer'], running = false) => ({
  wake: { primary: 'aa', targets: [{ mac: 'aa', kind: 'ethernet', connected: true, route: true, broadcasts: [], state, checks: [] }],
    system: { sleep: 's3', modern_standby: false, hibernate: false, fast_startup: 'off', shutdown_wake: 'unknown' } },
  idle_sleep: { state: 'off', minutes: 0, reason: null, remaining_seconds: null },
  last_sleep: null,
  fix: { running, changes, skipped: [], error: null, fast_startup_off_offered: false, last: { at: 41, errors: [] } },
});

test('the checks list only problems, each with its fix, and fold what is fine into one line', () => {
  const result = render(HostReadiness, { props: {
    metadata: { ...ready, audio_sinks: [] }, power: wake('needs_setup'), error: null, checking: false, onrecheck: () => {},
  } }).body;
  assert.match(result, /Needs attention/);
  assert.doesNotMatch(result, /items? needs? attention\./, 'the title says it once');
  assert.match(result, />Turn on wake</);
  assert.match(result, /No audio output was found on this PC\./);
  // Speakers to connect is no instruction a button could follow: Audio settings is the way.
  assert.doesNotMatch(result, /Connect speakers or headphones/);
  assert.match(result, /href="\/settings\/sound\?setting=audio_sink"/);
  assert.match(result, /<details[^>]*>\s*<summary[^>]*><span class="ok-dot[^"]*" aria-hidden="true"><\/span>3 checks ready<\/summary>/);
  const fine = render(HostReadiness, { props: { metadata: ready, power: wake('ready'), error: null, checking: false, onrecheck: () => {} } }).body;
  assert.match(fine, />Checks</);
  assert.match(fine, /This PC passed its streaming checks\./);
  assert.doesNotMatch(fine, /Needs attention|checks ready|>Turn on</);
  assert.match(fine, /Devices can wake this PC from sleep\./);
});

test('inline limitations keep their actions and stale metadata never offers a fix', () => {
  const props = { metadata: { ...ready, audio_sinks: [] }, power: wake('needs_setup'), error: null, checking: false, onrecheck() {} };
  const compact = render(HostReadiness, { props: { ...props, compact: true } }).body;
  assert.match(compact, /Needs attention/);
  assert.match(compact, /Audio settings/);
  assert.match(compact, /Turn on wake/);
  assert.doesNotMatch(compact, /checks ready/);
  const stale = render(HostReadiness, { props: { ...props, error: 'Offline' } }).body;
  assert.match(stale, /Offline/);
  assert.doesNotMatch(stale, /passed its streaming checks|Turn on wake/);
});

test('what stops every stream comes first, then what one click fixes, then the rest, host warnings last', () => {
  const firewall = { code: 'firewall_blocked', message: 'Windows Firewall blocks the host.' };
  const found = problems({ ...ready, audio_sinks: [], warnings: [firewall], capture_status: { ...ready.capture_status, displays: [], virtual_display_configured: false } }, wake('needs_setup'));
  assert.deepEqual(found.map((check) => check.id), ['capture', 'warning:firewall_blocked', 'wake', 'audio']);
  // No monitor is on and the virtual display is ready but unused: one click streams it.
  assert.equal(found[0].blocking, true);
  assert.deepEqual(found[0].fix, { kind: 'settings', label: 'Use a virtual display', values: { virtual_display_mode: 'per_client' }, done: 'Streams use a virtual display.' });
  // Behind a firewall no device gets through, so it comes before pairing one.
  assert.equal(found[1].headline, 'Windows Firewall blocks Rubylight');
  assert.equal(homeLead({ unavailable: false, loaded: true, live: false, paired: false, probing: false, top: found[1] }), 'blocked');
  assert.deepEqual(found[2].fix, { kind: 'wake', label: 'Turn on', changes: ['Realtek: allow this device to wake the computer'], previous: 41 });
  // A dismissed warning is gone at once, until its text changes.
  assert.deepEqual(problems({ ...ready, warnings: [firewall] }, null, [`${firewall.code}\n${firewall.message}`]), []);
  assert.equal(problems({ ...ready, warnings: [{ ...firewall, message: 'Another rule blocks the host.' }] }, null, [`${firewall.code}\n${firewall.message}`]).length, 1);
});

test('what is left out after a driver crash can be tried again and not hidden', () => {
  const codec = { code: 'encoder_crash_codec', message: 'The graphics driver crashed with AV1. Streams use another codec until you update the graphics driver or Rubylight.' };
  const left = { ...ready, warnings: [codec] };
  const [found] = notes(left);
  assert.deepEqual(found.fix, { kind: 'retry', label: 'Try again', code: codec.code });
  assert.equal(found.headline, 'A codec is left out');
  const amd = { code: 'encoder_crash_amd', message: 'Video paused' };
  const [pause] = problems({ ...ready, warnings: [amd] });
  assert.equal(pause.headline, 'AMD video is paused');
  const stopped = { ...ready, warnings: [amd, { ...amd, code: 'video_encoder' }] };
  const failed = problems(stopped);
  assert.equal(failed.length, 1);
  assert.equal(failed[0].blocking, true);
  assert.deepEqual(failed[0].fix, pause.fix);
  assert.deepEqual(pause.fix, { kind: 'retry', label: 'Try again', code: amd.code });
  const shown = render(HostReadiness, { props: { metadata: left, noted: notes(left), power: null, error: null, checking: false, onrecheck() {} } }).body;
  assert.match(shown, /Try again/);
  assert.doesNotMatch(shown, /Dismiss/);
  // Other warnings are only hidden.
  const [other] = problems({ ...ready, warnings: [{ code: 'guest_port', message: 'x' }] });
  assert.equal(other.fix, undefined);
  assert.equal(other.warning, 'guest_port');
  const [nativePort] = problems({ ...ready, warnings: [{ code: 'native_port', message: 'x' }] });
  assert.equal(nativePort.title, 'Nightjar’s own connection can’t start');
  assert.equal(nativePort.href, '/settings/network?setting=port');
  assert.equal(nativePort.settings, 'Base port');
  // The settings have it too, beside what is left out.
  assert.equal(leftOut(left, 'av1_mode').fix.kind, 'retry');
  for (const key of ['hevc_mode', 'encoder_focus', 'nvenc_preset']) assert.equal(leftOut(left, key), undefined);
  assert.equal(leftOut({ ...ready, warnings: [{ code: 'encoder_crash_focus', message: 'x' }] }, 'encoder_focus').fix.code, 'encoder_crash_focus');
  assert.equal(leftOut(null, 'encoder_focus'), undefined);
  const note = render(LeftOutNote, { props: { check: leftOut(left, 'av1_mode') } }).body;
  assert.match(note, /crashed with AV1/);
  assert.match(note, /Try again/);
});

test('a broken virtual display offers the monitor that is on, and blocks streams without one', () => {
  const broken = { ...ready, virtual_display: { capable: false, ready: false, reason: '' } };
  const [withMonitor] = problems(broken);
  assert.equal(withMonitor.id, 'virtual-display');
  assert.equal(withMonitor.blocking, false);
  assert.deepEqual(withMonitor.fix?.values, { virtual_display_mode: 'disabled' });
  const without = problems({ ...broken, capture_status: { ...broken.capture_status, displays: [] } });
  assert.equal(without[0].id, 'virtual-display');
  assert.equal(without[0].blocking, true);
  assert.equal(without[0].fix, undefined);
  assert.match(without[0].help, /Turn on a monitor to stream it instead/);
});

test('wake shows only when one click can change it, and only once a device is paired', () => {
  assert.equal(wakeCheck(wake('needs_setup')).fix.kind, 'wake');
  assert.equal(wakeCheck(wake('ready')).tone, 'ok');
  for (const power of [wake('needs_setup', []), wake('needs_setup', ['x'], true), wake('experimental'), wake('unknown')]) {
    assert.equal(wakeCheck(power), null);
  }
  assert.equal(hostChecks(ready).some((check) => check.id === 'wake'), false);
  const overview = readFileSync(new URL('./src/pages/Overview.svelte', import.meta.url), 'utf8');
  assert.match(overview, /wakePower = \$derived\(paired \? power : null\)/);
  // Read on arrival and on Recheck: never polled.
  assert.doesNotMatch(overview, /poll\(loadPower/);
});

test('Home leads with a stream, then what stops streams, then pairing, then a problem that only limits them', () => {
  const lead = (changes) => homeLead({ unavailable: false, loaded: true, live: false, paired: true, probing: false, top: undefined, ...changes });
  const audio = problems({ ...ready, audio_sinks: [] })[0];
  const encoder = problems({ ...ready, encoder_status: { state: 'failed' } })[0];
  assert.equal(lead({}), 'ready');
  assert.equal(lead({ top: audio }), 'problem');
  // An unpaired PC pairs first: a missing speaker doesn't stop that.
  assert.equal(lead({ paired: false, top: audio }), 'pair');
  assert.equal(lead({ paired: false, top: encoder }), 'blocked');
  assert.equal(lead({ live: true, top: encoder }), 'live');
  assert.equal(lead({ loaded: false }), 'checking');
  assert.equal(lead({ probing: true }), 'checking');
  assert.equal(lead({ unavailable: true, live: true }), 'unavailable');
});

test('Game Mode says what its streams show', () => {
  const at = (game_mode, id = 'capture') => hostChecks({
    ...metadata, virtual_display: { ready: false, capable: false },
    capture_status: { displays: [{ name: 'gamescope' }], error: null, virtual_display_configured: true, game_mode },
  }).find((check) => check.id === id);
  assert.match(at(true).text, /own resolution, without HDR or a mouse pointer\. .*It shows what Steam starts/);
  assert.equal(at(true).tone, 'ok');
  assert.match(at(false).text, /1 display found/);
  // A virtual display it can't have is no fault, and turning it off would turn it off in Desktop Mode too.
  assert.deepEqual([at(true, 'virtual-display').tone, at(true, 'virtual-display').fix], ['neutral', undefined]);
  assert.equal(at(false, 'virtual-display').tone, 'danger');
});
