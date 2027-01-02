import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readFileSync } from 'node:fs';
import { createTestServer, visible } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();

/** The platform module as a build for `target` defines it. */
async function platformFor(defines) {
  Object.assign(globalThis, { __RUBYLIGHT_LINUX__: false, __RUBYLIGHT_MACOS__: false }, defines);
  const server = await createTestServer();
  return { server, platform: await server.ssrLoadModule('/src/lib/platform.ts') };
}
const flags = ({ hostPlatform, windowsHost, linuxHost, macHost, posixHost }) => [hostPlatform, windowsHost, linuxHost, macHost, posixHost];

// Each build's globals are read as its module loads, so all of them load before the first test.
const onWindows = (await platformFor({})).platform;
const onLinux = (await platformFor({ __RUBYLIGHT_LINUX__: true })).platform;
const { server, platform } = await platformFor({ __RUBYLIGHT_MACOS__: true });
const { render } = await server.ssrLoadModule('svelte/server');
const load = (path) => server.ssrLoadModule(path);
const page = async (path, props = {}) => visible(render((await load(path)).default, { props }).body);
const otherSystems = /Windows|Linux|Playnite|RTSS|Lossless Scaling|Gamescope/;
const says = (body, text) => assert.ok(body.replaceAll('&#39;', "'").includes(text), `${text} is missing from ${body}`);

test('the platform is one of Windows, Linux and macOS', () => {
  assert.deepEqual(flags(onWindows), ['windows', true, false, false, false]);
  assert.deepEqual(flags(onLinux), ['linux', false, true, false, true]);
  assert.deepEqual(flags(platform), ['macos', false, false, true, true]);
});

test('Mac host wording preserves names and source keys', async () => {
  const { t, sourceText } = await load('/src/lib/i18n.ts');
  assert.equal(t('This PC'), 'This Mac');
  assert.equal(sourceText('This Mac'), 'This PC');
  assert.equal(t('On this PC: {title}', { title: 'This PC' }), 'On this Mac: This PC');
});

test('translated Home, Settings and Updates name the Mac and preserve client names', async () => {
  const { LANGUAGES, t, useLanguage, sourceText } = await load('/src/lib/i18n.ts');
  const { schema } = await load('/src/lib/settings-schema.ts');
  const settings = schema.settings.flatMap(s => [s.label, s.description, s.details])
    .filter(text => typeof text === 'string').map(sourceText).filter(text => /\bPC\b/.test(text));
  assert.ok(settings.includes('PC name'));
  const { textId } = await load('/src/lib/text-id.ts');
  try {
    for (const { id } of LANGUAGES.slice(1)) {
      const dict = JSON.parse(readFileSync(new URL(`./i18n/locale/${id}.json`, import.meta.url), 'utf8'));
      const keys = [...settings, 'This PC', 'If this PC isn’t listed, add it by address. <span/>',
        'For every stream from this PC. A game or a device can have its own.',
        Object.keys(dict).find(key => key.includes('Waiting for the PC to be idle'))];
      const texts = Object.fromEntries(keys.map(key => [textId(key), dict[key]]));
      useLanguage(id, { texts, host: [] });
      for (const key of keys) {
        assert.ok(dict[key], key);
        assert.match(t(key), /Mac|Makiem/, `${id}: ${t(key)}`);
      }
    }
    useLanguage('de', { texts: { [textId('Your PC')]: 'Dein PC', [textId('Client PC')]: 'Client-PC' }, host: [] });
    assert.equal(t('Your PC'), 'Dein Mac');
    assert.equal(t('Client PC'), 'Client-PC');
    assert.equal(t('Another PC'), 'Another PC');
    assert.equal(t('Client PC name'), 'Client PC name');
    assert.equal(t('From this PC to another PC'), 'From this PC to another PC');
    assert.equal(t('Name: {name}', { name: 'Dieser PC' }), 'Name: Dieser PC');
  } finally { useLanguage('en', null); }
});

test('a Mac build quotes paths as POSIX does', async () => {
  const { commandFor } = await load('/src/lib/paths.ts');
  assert.equal(commandFor('/Applications/A B/a'), '"/Applications/A B/a"');
});

test('pages with nothing behind them on a Mac say so and offer nothing', async () => {
  const { MAC_UNAVAILABLE } = platform;
  for (const [name, text] of [['Workstations', MAC_UNAVAILABLE.work]]) {
    const body = await page(`/src/pages/${name}.svelte`);
    says(body, text);
    assert.doesNotMatch(body, /<button|<input|<select/, name);
    assert.doesNotMatch(body, otherSystems, name);
  }
});

test('the Mac offers browser play and its network settings', async () => {
  const body = await page('/src/pages/Stream.svelte');
  says(body, 'stereo sound');
  says(await page('/src/pages/Clips.svelte'), 'Instant replays');
  assert.doesNotMatch(body, otherSystems);
  const { schema } = await load('/src/lib/settings-schema.ts');
  for (const key of ['webrtc_server', 'webrtc_port', 'webrtc_media_port', 'dvr_enabled', 'dvr_directory', 'quick_suspend']) {
    assert.ok(schema.settings.some(setting => setting.key === key), key);
  }
});

test('Mac diagnostics show private crash records without offering Windows memory dumps', async () => {
  const body = await page('/src/pages/Troubleshoot.svelte');
  says(body, 'Crash reports');
  says(body, 'Reports and backup');
  assert.doesNotMatch(body, /USB|Disconnect|Co-op/);
  const help = await page('/src/pages/Help.svelte');
  says(help, 'Download support bundle');
  assert.doesNotMatch(help, /memory dump|Windows|Linux/);
  const { primary } = await load('/src/lib/navigation.ts');
  assert.ok(!primary.some(item => item.path === '/workstations'));
  assert.doesNotMatch(body, otherSystems);
});

test('the Mac power panel offers the four explicit actions without a Windows adapter fix', async () => {
  const body = await page('/src/components/maintenance/PowerPanel.svelte');
  for (const action of ['Lock screen', 'Sleep', 'Restart', 'Shut down']) says(body, action);
  assert.doesNotMatch(body, /Fast Startup|Apply changes/);
});

test('the update panel offers updates on a Mac', async () => {
  const panel = await page('/src/components/maintenance/UpdatesPanel.svelte');
  says(panel, 'Updates');
  assert.doesNotMatch(panel, /unavailable|aren.t available/i);
});

test('Home checks picture, display and sound on a Mac', async () => {
  const { hostChecks, isProblem } = await load('/src/lib/host-readiness.ts');
  const checks = hostChecks({
    encoder_status: { state: 'ready', h264: true, hevc: true, av1: false, pyrowave: false, yuv444: [] },
    virtual_display: { capable: true, ready: true, reason: '' },
    capture_status: { configured_backend: 'auto', virtual_display_configured: true, displays: [], error: '', game_mode: false },
    audio_enabled: true, audio_error: null, audio_sinks: [{ id: 'a', name: 'Mac mini Speakers', default: true, virtual_sink: false }],
  });
  assert.deepEqual(checks.slice(0, 3).map((check) => [check.id, check.state]),
    [['encoder', 'Ready'], ['virtual-display', 'Ready'], ['audio', 'Ready']]);
  assert.ok(!checks.slice(0, 3).some(isProblem));
  for (const { text } of checks) assert.doesNotMatch(text, otherSystems);
  const refused = hostChecks({
    encoder_status: { state: 'ready', h264: true, hevc: true }, virtual_display: { ready: true },
    capture_status: { virtual_display_configured: true, displays: [], permission: 'Allow it.' },
  }).at(-1);
  const input = hostChecks({
    encoder_status: { state: 'ready', h264: true, hevc: true }, virtual_display: { ready: true },
    capture_status: { virtual_display_configured: true, displays: [], input_denied: true },
  }).at(-1);
  assert.equal(input.id, 'accessibility');
  assert.equal(input.tone, 'warn');
  assert.ok(!input.blocking);
  assert.deepEqual([refused.id, refused.blocking, refused.text], ['capture', true, 'Allow it.']);
});

test('Mac settings offer picture, sound, input and controllers, but no controller type or Windows setting', async () => {
  const { schema, otherPlatform } = await load('/src/lib/settings-schema.ts');
  const keys = new Set(schema.settings.map((setting) => setting.key));
  for (const key of ['encoder', 'virtual_display_layout', 'virtual_sink', 'gamepad', 'sleep_after_idle_minutes', 'system_tray',
    'playnite_enabled', 'playcaddy_enabled', 'rtss_install_path', 'lossless_scaling_path', 'internet_play']) {
    assert.ok(!keys.has(key), key);
    assert.ok(otherPlatform.has(key), `${key} stays a known key`);
  }
  for (const key of ['updates', 'update_check_interval', 'sunshine_name', 'port', 'steam_enabled', 'library_local_folders', 'virtual_display_mode', 'max_bitrate', 'keyboard', 'stream_audio', 'play_audio_on_pc',
    'clipboard_image', 'clipboard_image_max_mb', 'controller', 'forward_rumble', 'back_button_timeout', 'guide_button_chord']) assert.ok(keys.has(key), key);
  assert.deepEqual(schema.settings.find(({ key }) => key === 'audio_capture_mode').control.options.map(({ value }) => value), ['system', 'game']);
  assert.ok(keys.has('privacy_curtain_required'));
  assert.deepEqual(schema.settings.find(({ key }) => key === 'privacy_curtain_mode').control.options.map(({ value }) => value), ['off', 'blank']);
  // Every controller is a DualSense on a Mac, and the setting says which app makes it one.
  assert.match(schema.settings.find((setting) => setting.key === 'controller').description, /DualSense.*MacUSBIP/);
  assert.equal(platform.MAC_UNAVAILABLE.controllers, undefined);
  for (const { key, label, description, details } of schema.settings) {
    assert.doesNotMatch(`${label} ${description ?? ''} ${details ?? ''}`, otherSystems, key);
  }
});

test('Mac settings expose supported stream and session controls with their dependencies', async () => {
  const { schema } = await load('/src/lib/settings-schema.ts');
  const settings = new Map(schema.settings.map(s => [s.key, s]));
  for (const key of [
    'hardware_metrics', 'hardware_metrics_interval', 'stream_tips',
    'minimum_fps_target', 'frame_pacing', 'packet_pacing', 'stream_preset', 'prefer_sdr_10bit',
    'fallback_mode', 'max_stream_resolution', 'dscp_tagging', 'file_transfer_stream_mbps',
    'enable_input_only_mode', 'keybindings', 'key_repeat_delay', 'key_repeat_frequency', 'guide_button_hotkey',
    'enable_dsu_server', 'dsu_server_port', 'dsu_server_lan',
    'couch_menu', 'couch_menu_open_with', 'couch_menu_controller_chord', 'couch_menu_hold_ms',
    'couch_menu_corner_hold_ms', 'couch_menu_keyboard_chord', 'couch_menu_text_scale',
    'terminate_on_pause', 'remote_takeover_confirm', 'guest_join', 'guest_permission',
    'server_cmd', 'global_state_cmd',
  ]) assert.ok(settings.has(key), key);
  says(await page('/src/pages/Webhooks.svelte'), 'Webhooks');
  const presets = settings.get('stream_preset').control.options.map(({ value }) => value);
  assert.ok(presets.length >= 3 && !presets.includes('workstation'));
  const metrics = settings.get('hardware_metrics');
  assert.match(metrics.description, /Mac.*CPU and GPU load/);
  assert.doesNotMatch(metrics.description, /temperature|power|PC/);
  assert.equal(settings.get('hardware_metrics_interval').visibleWhen({ hardware_metrics: false }), false);
  assert.ok(settings.get('minimum_fps_target').control.presets.some(item => item.value === -1));
  const { keyName } = await load('/src/components/settings/keybindings.ts');
  assert.match(keyName(91), /⌘/);
  assert.match(keyName(92), /⌘/);
});

test('a device on a Mac has its own display scaling, with the choices of a Mac only', async () => {
  const client = { uuid: 'u', name: 'Tablet', perm: 0x071f1f00, enabled: true, connected: false };
  const { default: DeviceEditor } = await load('/src/components/devices/DeviceEditor.svelte');
  const { body } = render(DeviceEditor, { props: { client: { ...client, config_overrides: { dd_virtual_display_scale: '200' } }, sleepUnavailable: null } });
  assert.match(body, /<summary[^>]*>Display for this device/);
  const select = /<select[^>]*id="[^"]*-scale"[\s\S]*?<\/select>/.exec(body)[0];
  assert.deepEqual([...select.matchAll(/<option value="([^"]*)"/g)].map(([, value]) => value), ['', '0', '100', '200']);
  assert.match(select, /<option value="200" selected/);
  for (const other of ['Display rotation', 'Monitor layout while streaming', 'Stream settings', 'unsupported percentage']) {
    assert.ok(!body.includes(other), other);
  }
});
