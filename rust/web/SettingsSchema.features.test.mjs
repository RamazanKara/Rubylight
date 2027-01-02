import assert from 'node:assert/strict';
import { after, test } from 'node:test';
import {
  ALWAYS_ON, categoryOf, computeChanges, describeDefault, differsFromDefault, effective,
  matchesSetting, numberError, own, parts, pending, schema, searchWords, server, settings,
  shipped, toServerCommands, types, values,
} from './settings-schema-test-helpers.mjs';
after(() => server.close());

test('library counts and time limits reject fractions instead of saving values the host would ignore', () => {
  // These are Config::integer inputs in core/src/steam.rs and core/src/playnite.rs.
  for (const key of [
    'library_recent_games', 'library_recent_max_age_days', 'playnite_autosync_delete_after_days',
  ]) {
    const setting = settings.get(key);
    assert.equal(numberError(setting, '2.5'), 'Enter a whole number.', key);
    assert.equal(numberError(setting, '2'), '', key);
    assert.equal(numberError(setting, '0'), '', key);
    assert.equal(numberError(setting, ''), '', key);
  }
});

test('Epic and GOG scans default on, game folders default empty and their exclusions follow them', () => {
  // The host's defaults, in library::Settings::from_config (core/src/library.rs).
  assert.equal(settings.get('library_epic_enabled').default, true);
  assert.equal(settings.get('library_gog_enabled').default, true);
  const folders = settings.get('library_local_folders');
  assert.equal(folders.control.kind, 'list');
  assert.deepEqual(folders.default, []);
  const exclude = settings.get('library_local_exclude');
  assert.equal(exclude.control.kind, 'list');
  assert.equal(exclude.visibleWhen({}), false);
  assert.equal(exclude.visibleWhen({ library_local_folders: [] }), false);
  assert.equal(exclude.visibleWhen({ library_local_folders: ['D:\\Games'] }), true);
  assert.equal(exclude.visibleWhen({ library_local_folders: '["D:\\\\Games"]' }), true);
  assert.ok(exclude.inactiveHint);
  for (const key of ['library_epic_enabled', 'library_gog_enabled', 'library_local_folders', 'library_local_exclude']) {
    assert.equal(settings.get(key).category, 'library', key);
  }
});

test('every launcher has its switch and games to leave out in a group of its own, and the sync options are one shared group', () => {
  // The host's defaults: library::Options::from_config (core/src/library.rs) and core/src/steam.rs.
  const names = { epic: 'Epic Games', battlenet: 'Battle.net', microsoft: 'Microsoft Store and Xbox', ea: 'EA app', ubisoft: 'Ubisoft Connect', gog: 'GOG' };
  for (const [id, name] of Object.entries(names)) {
    const group = `${name} options`;
    const enabled = settings.get(`library_${id}_enabled`);
    assert.equal(enabled.label, `${name} library`);
    assert.match(enabled.description, /^Sync installed .+ into your library/, id);
    assert.equal(enabled.group, group, id);
    assert.equal(enabled.default, true, id);
    const exclude = settings.get(`${id}_exclude_games`);
    assert.equal(exclude.group, group, id);
    assert.equal(exclude.visibleWhen({}), true, id);
    assert.equal(exclude.visibleWhen({ [`library_${id}_enabled`]: false }), false, id);
    // The sync options are the shared Library sync group now (config/retired.rs fold_library_sync).
    for (const option of ['auto_sync', 'autosync_remove_uninstalled', 'sync_all_installed', 'recent_games', 'recent_max_age_days']) {
      assert.equal(settings.get(`${id}_${option}`), undefined, `${id}_${option}`);
    }
  }
  for (const option of ['auto_sync', 'autosync_remove_uninstalled', 'sync_all_installed', 'recent_games', 'recent_max_age_days']) {
    assert.equal(settings.get(`steam_${option}`), undefined, `steam_${option}`);
    assert.equal(settings.get(`playnite_${option}`), undefined, `playnite_${option}`);
    assert.equal(settings.get(`library_local_${option}`), undefined, `library_local_${option}`);
    assert.equal(settings.get(`library_${option}`).group, 'Library sync', option);
  }
  assert.equal(settings.get('library_auto_sync').default, true);
  assert.equal(settings.get('library_autosync_remove_uninstalled').default, true);
  assert.equal(settings.get('library_sync_all_installed').default, true);
  assert.equal(settings.get('library_recent_games').default, 10);
  assert.equal(settings.get('library_recent_max_age_days').default, 30);
  const recent = settings.get('library_recent_games');
  assert.equal(recent.visibleWhen({}), false);
  assert.equal(recent.visibleWhen({ library_sync_all_installed: false }), true);
  assert.equal(settings.get('library_recent_max_age_days').visibleWhen({ library_sync_all_installed: false }), true);
  assert.equal(settings.get('steam_enabled').default, true);
});

test('integer tuning steps reject fractions without forcing multiples of the arrow increment', () => {
  // Both are Config::integer inputs, in host/src/stream.rs and host/src/state.rs.
  for (const key of ['dd_config_revert_delay']) {
    const setting = settings.get(key);
    assert.equal(numberError(setting, '501.5'), 'Enter a whole number.', key);
    assert.equal(numberError(setting, '501'), '', key);
    assert.equal(numberError(setting, '2592000000'), '', key);
    assert.notEqual(numberError(setting, '2592000001'), '', key);
  }
  for (const [key, value] of [
    ['key_repeat_frequency', '24.9'],
    ['minimum_fps_target', '12.5'],
    ['frame_limiter_fps_limit', '59.94'],
    ['dd_manual_refresh_rate', '119.88'],
  ]) assert.equal(numberError(settings.get(key), value), '', key);
});

test('file transfer is off by default, its options show once it is on, and the draft round-trips', () => {
  const transfer = settings.get('file_transfer');
  assert.equal(transfer.default, false);
  assert.doesNotMatch(transfer.label, /Experimental/);
  assert.equal(transfer.advanced, false);
  const defaults = { file_transfer_dir: '', file_transfer_max_mb: 4096, file_transfer_stream_mbps: 50 };
  for (const [key, value] of Object.entries(defaults)) {
    const setting = settings.get(key);
    assert.equal(setting.default, value, key);
    assert.equal(setting.category, 'network', key);
    assert.equal(setting.visibleWhen({}), false, key);
    assert.equal(setting.visibleWhen({ file_transfer: 'enabled' }), true, key);
    assert.equal(differsFromDefault(setting, {}, {}), false, key);
  }
  assert.equal(settings.get('file_transfer_dir').control.browse, 'directory');
  // 0 is a valid rate: uploads run unpaced.
  assert.equal(numberError(settings.get('file_transfer_stream_mbps'), '0'), '');
  assert.notEqual(numberError(settings.get('file_transfer_max_mb'), '0'), '');
  const saved = { file_transfer: 'disabled' };
  const draft = { file_transfer: true, file_transfer_dir: 'D:\\Inbox', file_transfer_max_mb: 1024, file_transfer_stream_mbps: 0 };
  const sent = computeChanges(settings, draft, saved);
  assert.deepEqual(sent, draft);
  assert.deepEqual(computeChanges(settings, draft, { ...saved, ...sent }), {});
  assert.deepEqual(computeChanges(settings, { file_transfer: null }, sent), { file_transfer: null });
});

test('USB devices are live, unlabelled and off, and take 1 to 16 devices once they are on', () => {
  const forwarding = settings.get('usb_forwarding');
  assert.deepEqual([forwarding.category, forwarding.group, forwarding.default, forwarding.advanced], ['input', 'USB devices', false, false]);
  assert.doesNotMatch(forwarding.label, /Experimental/);
  assert.equal(pending.some(setting => setting.key.startsWith('usb_')), false);
  const devices = settings.get('usb_max_devices');
  assert.deepEqual([devices.category, devices.group, devices.default], ['input', 'USB devices', 8]);
  assert.equal(devices.visibleWhen({}), false);
  assert.equal(devices.visibleWhen({ usb_forwarding: 'enabled' }), true);
  // core/src/config.rs: 1 to 16.
  for (const ok of ['1', '16']) assert.equal(numberError(devices, ok), '', ok);
  for (const bad of ['0', '17']) assert.notEqual(numberError(devices, bad), '', bad);
});

test('sleep after idle takes 0 or 5 to 1440 minutes, as the host does, and its suspended option follows it', () => {
  const minutes = settings.get('sleep_after_idle_minutes');
  assert.deepEqual([minutes.category, minutes.group, minutes.default, minutes.advanced], ['general', 'Sleep and wake', 0, false]);
  // core/src/config.rs: 0 (off) or between 5 and 1440.
  for (const ok of ['0', '5', '30', '1440', '']) assert.equal(numberError(minutes, ok), '', ok);
  for (const bad of ['3', '4']) assert.equal(numberError(minutes, bad), 'Enter 0 (off) or 5 to 1440 minutes.', bad);
  assert.equal(numberError(minutes, '1441'), 'Enter a number from 0 to 1440.');
  assert.equal(numberError(minutes, '7.5'), 'Enter a whole number.');
  const suspended = settings.get('sleep_while_suspended');
  assert.equal(suspended.default, false);
  assert.equal(suspended.visibleWhen({}), false);
  assert.equal(suspended.visibleWhen({ sleep_after_idle_minutes: '30' }), true);
  assert.equal(suspended.visibleWhen({ sleep_after_idle_minutes: 0 }), false);
});

test('the keyboard follows text fields without their text, typing with the device layout', () => {
  const follows = settings.get('keyboard_follows_focus');
  const surrounding = settings.get('text_input_surrounding_text');
  const layout = settings.get('keyboard_layout');
  assert.deepEqual([follows.default, surrounding.default, layout.default], [true, false, 'client']);
  assert.doesNotMatch(surrounding.label, /Experimental/);
  assert.doesNotMatch(surrounding.description, /Experimental/);
  for (const setting of [follows, surrounding, layout]) {
    assert.equal(setting.group, 'Keyboard', setting.key);
    assert.equal(setting.visibleWhen({ keyboard: false }), false, setting.key);
    assert.equal(setting.visibleWhen({}), true, setting.key);
  }
  assert.match(surrounding.description, /Never reads password fields/);
  assert.equal(surrounding.visibleWhen({ keyboard_follows_focus: false }), false);
});

test('image clipboard is on by default, unlabelled, and its limit follows it as the host checks it', () => {
  const images = settings.get('clipboard_image');
  assert.equal(images.default, true);
  assert.doesNotMatch(images.label, /Experimental/);
  const limit = settings.get('clipboard_image_max_mb');
  assert.deepEqual([limit.category, limit.group, limit.default], ['network', 'Clipboard', 16]);
  assert.equal(limit.visibleWhen({}), true);
  assert.equal(limit.visibleWhen({ clipboard_image: 'disabled' }), false);
  // core/src/config.rs: 1 to 64 MiB.
  for (const ok of ['1', '16', '64']) assert.equal(numberError(limit, ok), '', ok);
  for (const bad of ['0', '65', '1.5']) assert.notEqual(numberError(limit, bad), '', bad);
});

test('shared folders are a live list beside file transfer, empty by default', () => {
  const folders = settings.get('shared_folders');
  assert.deepEqual([folders.category, folders.group, folders.default], ['network', 'Shared folders', '[]']);
  assert.doesNotMatch(folders.label, /Experimental/);
  // Shared folders don't need File transfer on.
  assert.equal(folders.visibleWhen, undefined);
});

// The 3.0 settings whose features have shipped (settings30.rs keeps the same list).
const live = [
  'dd_rotation_option',
  'dd_manual_rotation',
  // Input: pen barrel roll, the device-drawn cursor and touch profiles.
  'pen_barrel_roll',
  'client_cursor',
  'touch_mode',
  'touch_sensitivity',
  'touch_gestures',
  'background_mode',
  // Nucleus Co-op.
  'nucleus_path',
  'nucleus_coop_players',
];

test('settings still pending stay out of the console, and shipped ones are in it', async () => {
  assert.equal(own.get('native_connection').default, false);
  assert.equal(own.get('native_connection').pending, true);
  assert.equal(settings.has('native_connection'), false);
  const { readdir, readFile } = await import('node:fs/promises');
  const splitDir = new URL('../core/config/settings.d/', import.meta.url);
  const splitFiles = (await readdir(splitDir)).filter(f => f.endsWith('.toml')).sort();
  const toml = (await Promise.all(splitFiles.map(f => readFile(new URL(f, splitDir), 'utf8')))).join('\n');
  const catalogPending = toml
    .split(/^\[\[setting\]\]$/m)
    .slice(1)
    .filter(block => /^settings_30 = true$/m.test(block))
    .map(block => block.match(/^key = "([^"]+)"$/m)?.[1]);
  assert.deepEqual(pending.map(setting => setting.key), catalogPending);
  for (const setting of pending) {
    const shipped = live.includes(setting.key);
    assert.equal(setting.pending === true, !shipped, setting.key);
    assert.equal(settings.has(setting.key), shipped, setting.key);
    assert.ok(schema.categories.some(category => category.id === setting.category), setting.key);
  }
});

test('touch profiles are unlabelled and their options show only as a mouse or trackpad', () => {
  const mode = settings.get('touch_mode');
  assert.doesNotMatch(mode.label, /Experimental/);
  assert.match(mode.description, /Requires Native pen and touch/);
  assert.equal(mode.default, 'client');
  for (const key of ['touch_sensitivity', 'touch_gestures']) {
    const setting = settings.get(key);
    assert.equal(setting.visibleWhen({}), false, key);
    assert.equal(setting.visibleWhen({ touch_mode: 'client' }), false, key);
    assert.equal(setting.visibleWhen({ touch_mode: 'mouse' }), true, key);
    assert.equal(setting.visibleWhen({ touch_mode: 'trackpad' }), true, key);
  }
});

test('display rotation is unlabelled, off by default, and its angle shows only when chosen', () => {
  const option = settings.get('dd_rotation_option');
  const angle = settings.get('dd_manual_rotation');
  for (const setting of [option, angle]) {
    assert.doesNotMatch(setting.label, /Experimental/, setting.key);
    assert.doesNotMatch(setting.description, /Experimental/, setting.key);
    assert.equal(setting.group, 'Streamed display', setting.key);
  }
  assert.equal(option.default, 'disabled');
  assert.deepEqual(option.control.options.map(o => o.value), ['disabled', 'auto', 'manual']);
  assert.deepEqual(angle.control.options.map(o => o.value), ['0', '90', '180', '270']);
  assert.equal(angle.visibleWhen({ dd_rotation_option: 'manual' }), true);
  assert.equal(angle.visibleWhen({ dd_rotation_option: 'auto' }), false);
  assert.equal(angle.visibleWhen({}), false);
});

test('pending keys are unique, and Foundation ports are neither credited in the console nor Experimental', () => {
  const keys = pending.map(setting => setting.key);
  assert.equal(new Set(keys).size, keys.length);
  for (const setting of pending) {
    assert.doesNotMatch(`${setting.label} ${setting.description} ${setting.details ?? ''}`, /Foundation|Annex/, setting.key);
  }
  for (const key of ['hdr_dynamic_metadata']) {
    const setting = settings.get(key) ?? pending.find(candidate => candidate.key === key);
    assert.doesNotMatch(`${setting.label} ${setting.description} ${setting.details ?? ''}`, /Experimental/, key);
  }
});

test('DualSense conversion follows controller vibration and can be turned off separately', () => {
  const toggle = settings.get('dualsense_rumble');
  assert.equal(toggle.default, true);
  assert.equal(toggle.group, 'Controllers');
  assert.equal(toggle.visibleWhen({}), true);
  assert.equal(toggle.visibleWhen({ forward_rumble: false }), false);
  assert.equal(toggle.visibleWhen({ controller: 'disabled' }), false);
  const draft = { dualsense_rumble: false };
  assert.deepEqual(computeChanges(settings, draft, {}), draft);
});

test('haptics from game audio are off by default, unlabelled, and their options follow the toggle', () => {
  const toggle = settings.get('audio_haptics');
  assert.equal(toggle.default, false);
  assert.doesNotMatch(toggle.label, /Experimental/);
  assert.equal(toggle.group, 'Controllers');
  assert.equal(toggle.visibleWhen({}), true);
  // Generated haptics go out with game vibration, so they hide with it.
  assert.equal(toggle.visibleWhen({ forward_rumble: false }), false);
  assert.equal(toggle.visibleWhen({ controller: 'disabled' }), false);
  const strength = settings.get('audio_haptics_strength');
  assert.equal(strength.default, 100);
  assert.equal(strength.category, 'input');
  assert.equal(strength.advanced, true);
  assert.equal(strength.visibleWhen({}), false);
  assert.equal(strength.visibleWhen({ audio_haptics: 'on' }), true);
  assert.equal(strength.visibleWhen({ audio_haptics: 'on', forward_rumble: 'off' }), false);
  assert.equal(differsFromDefault(strength, {}, {}), false);
  assert.equal(numberError(strength, '0'), '');
  assert.equal(numberError(strength, '200'), '');
  assert.notEqual(numberError(strength, '201'), '');
  const draft = { audio_haptics: true, audio_haptics_strength: 150 };
  const sent = computeChanges(settings, draft, {});
  assert.deepEqual(sent, draft);
  assert.deepEqual(computeChanges(settings, draft, sent), {});
});

test('every launcher adds every installed game unless the shared setting is false, and folds the recent-games mode', () => {
  const all = settings.get('library_sync_all_installed');
  assert.equal(all.default, true);
  const recent = settings.get('library_recent_games');
  assert.equal(recent.visibleWhen({}), false, 'an absent key means every installed game');
  assert.equal(recent.visibleWhen({ library_sync_all_installed: false }), true);
  assert.equal(settings.get('steam_exclude_games').advanced, true);
  assert.equal(settings.get('steam_enabled').group, 'Steam options');
  const shortcuts = settings.get('steam_include_shortcuts');
  assert.deepEqual([shortcuts.category, shortcuts.group, shortcuts.default, shortcuts.advanced], ['library', 'Steam options', false, true]);
  assert.equal(shortcuts.visibleWhen({}), true);
  assert.equal(shortcuts.visibleWhen({ steam_enabled: false }), false);
});

test('the host virtual display scale says a device that asks for its own scale gets it', () => {
  // rlDisplayScale (Nightjar's PC display scaling) wins over dd_virtual_display_scale.
  assert.match(settings.get('dd_virtual_display_scale').details, /Client display scaling requests take priority\./);
});

// Issue 56: a settings file with Usage and Quality preset on "Driver default" ran AMD's transcoding profile
// (AV1 latency mode off), and Maximum frame size 0 let keyframes outgrow error correction, with nothing
// in the console saying so.

test('retired PyroWave encode overlap and Playnite focus-exit-on-first settings are absent from the schema', () => {
  assert.equal(settings.has('pyrowave_encode_overlap'), false);
  assert.equal(settings.has('playnite_focus_exit_on_first'), false);
});

test('the keyboard input method sits with the keyboard, on Automatic, and is found by what goes wrong', () => {
  const method = settings.get('keyboard_mode');
  assert.deepEqual([method.category, method.group, method.default], ['input', 'Keyboard', 'auto']);
  assert.deepEqual(method.control.options.map(option => option.value), ['auto', 'virtual_keyboard', 'injection']);
  assert.equal(method.visibleWhen({ keyboard: false }), false);
  assert.equal(method.visibleWhen({}), true);
});

test('the mouse input method and device touchpads sit with the mouse, on Automatic and on', () => {
  const method = settings.get('mouse_mode');
  assert.deepEqual([method.category, method.group, method.default], ['input', 'Mouse, pen and touch', 'auto']);
  assert.deepEqual(method.control.options.map(option => option.value), ['auto', 'virtual_mouse', 'injection']);
  // input_policy.rs MouseMode::parse reads Foundation Sunshine's spellings.
  assert.deepEqual(method.aliases.spellings, { vmouse: 'virtual_mouse', sendinput: 'injection' });
  const touchpad = settings.get('native_touchpad');
  assert.deepEqual([touchpad.category, touchpad.group, touchpad.default], ['input', 'Mouse, pen and touch', true]);
  for (const setting of [method, touchpad]) {
    assert.doesNotMatch(`${setting.label} ${setting.description}`, /Experimental|beta|preview/i, setting.key);
    assert.equal(setting.visibleWhen({ mouse: false }), false, setting.key);
    assert.equal(setting.visibleWhen({}), true, setting.key);
  }
});

test('key repeat and automatic controller features follow the input policy', () => {
  const repeat = settings.get('key_repeat_frequency').visibleWhen;
  assert.equal(repeat({}), true);
  assert.equal(repeat({ keyboard: false, key_repeat_delay: 100 }), false);
  for (const delay of [0, '0', ' 0 ']) assert.equal(repeat({ key_repeat_delay: delay }), false);
  for (const delay of [-1, 1, 250]) assert.equal(repeat({ key_repeat_delay: delay }), true);
  const dual = settings.get('auto_dualsense_features').visibleWhen;
  const steam = settings.get('steam_stick_touch_threshold').visibleWhen;
  for (const gamepad of [undefined, 'vhf', ...settings.get('gamepad').control.options.map(option => option.value)]) {
    const auto = !gamepad || gamepad === 'auto' || gamepad === 'vhf';
    assert.equal(dual({ gamepad }), auto, gamepad);
    assert.equal(steam({ gamepad }), auto || gamepad === 'vhf_steam', gamepad);
    assert.equal(dual({ gamepad, controller: false }), false, gamepad);
    assert.equal(steam({ gamepad, controller: false }), false, gamepad);
  }
});

test('virtual-only tuning follows physical, headless and forced display routes', async () => {
  const { displayControl } = await server.ssrLoadModule('/src/components/settings/routing.ts');
  const physical = { virtual_display_mode: 'disabled' };
  const desk = { capture_status: { displays: [{ display_name: 'Desk' }] } };
  for (const key of ['virtual_display_d3d12', 'virtual_display_refresh']) {
    assert.equal(displayControl(key, physical, desk), false, key);
    assert.equal(displayControl(key, physical, { capture_status: { displays: [] } }), true, key);
    assert.equal(displayControl(key, { ...physical, output_name: 'sunshine:virtual_display' }, desk), true, key);
    assert.equal(displayControl(key, { virtual_display_mode: 'per_client' }, desk), true, key);
    assert.equal(displayControl(key, {}, desk), true, key);
  }
  for (const key of ['hdr_peak_brightness', 'vulkan_hdr_layer', 'virtual_display_hdr_calibration', 'nvidia_virtual_display_vsync']) {
    assert.equal(displayControl(key, physical, desk), true, key);
  }
});

test('RTX HDR and RTX Video settings show only where the host offers them, with their defaults', () => {
  const { NVIDIA_COMPONENT, NVIDIA_ENHANCEMENTS, NVIDIA_REASONS, componentGate } = types;
  const expected = [
    ['rtx_hdr', 'rtx_hdr', false],
    ['rtx_hdr_sdr_brightness', 'rtx_hdr', 0],
    ['rtx_hdr_contrast', 'rtx_hdr', 0],
    ['rtx_hdr_saturation', 'rtx_hdr', 0],
    ['rtx_hdr_middle_gray', 'rtx_hdr', 50],
    ['rtx_video', 'rtx_video', false],
    ['rtx_video_intensity', 'rtx_video', 100],
    ['rtx_video_scale', 'rtx_video', 100],
  ];
  for (const [key, name, fallback] of expected) {
    const setting = settings.get(key);
    assert.equal(setting.default, fallback, key);
    assert.equal(setting.visibleWhen({}), false, key);
    assert.equal(setting.visibleWhen({ [NVIDIA_ENHANCEMENTS]: [] }), false, key);
    const supported = { [NVIDIA_ENHANCEMENTS]: [name], encoder: 'amf' };
    assert.equal(setting.visibleWhen(supported), key === name, key);
    assert.equal(setting.visibleWhen({ ...supported, [name]: true }), true, key);
    assert.equal(setting.visibleWhen({ [name]: true, [NVIDIA_ENHANCEMENTS]: [] }), false, key);
    if (name === 'rtx_video') {
      assert.equal(setting.visibleWhen({ ...supported, rtx_video: true, rtx_video_intensity: '0' }), key !== 'rtx_video_scale', key);
    }
    const other = name === 'rtx_hdr' ? 'rtx_video' : 'rtx_hdr';
    assert.equal(setting.visibleWhen({ [NVIDIA_ENHANCEMENTS]: [other] }), false, key);
    // Issue #103: found by search without what it needs, its switch was set and did
    // nothing: the tag names what is missing and the hint where to get it.
    assert.match(settings.get(name).inactiveHint, /NVIDIA components \(Settings › Picture › Integrations\)/, key);
    assert.equal(setting.hostGated({}), 'Needs the NVIDIA components', key);
    for (const state of ['missing', 'download', 'remove', 'failed']) {
      assert.equal(setting.hostGated({ [NVIDIA_COMPONENT]: state }), 'Needs the NVIDIA components', key);
    }
    assert.equal(setting.hostGated({ [NVIDIA_COMPONENT]: 'no_gpu' }), 'Needs an NVIDIA graphics card', key);
    assert.equal(setting.hostGated({ [NVIDIA_COMPONENT]: 'ready' }), 'Not available on this PC', key);
    // Issues #103 and #111: installed, and still not offered, the row says what NVIDIA's check said.
    const reasons = { [name]: "NVIDIA's check crashed (0xc0000005); update the NVIDIA driver" };
    assert.equal(
      setting.hostReason({ [NVIDIA_COMPONENT]: 'ready', [NVIDIA_REASONS]: reasons }),
      "NVIDIA's check crashed (0xc0000005); update the NVIDIA driver.",
      key,
    );
    assert.equal(
      setting.hostReason({ [NVIDIA_COMPONENT]: 'ready', [NVIDIA_REASONS]: { [name]: 'the GPU does not support it' } }),
      'The GPU does not support it.',
      key,
    );
    assert.equal(setting.hostReason({ [NVIDIA_COMPONENT]: 'ready', [NVIDIA_REASONS]: { [other]: 'x' } }), undefined, key);
    assert.equal(setting.hostReason({ [NVIDIA_COMPONENT]: 'missing', [NVIDIA_REASONS]: reasons }), undefined, key);
    assert.equal(setting.hostReason({ [NVIDIA_COMPONENT]: 'ready' }), undefined, key);
    assert.doesNotMatch(`${setting.description} ${setting.inactiveHint}`, /NVIDIA build|nvidia-setup/, key);
    assert.doesNotMatch(`${setting.label} ${setting.description} ${setting.details ?? ''}`, /experimental|beta|preview/i, key);
  }
  assert.equal(settings.get('rtx_hdr').category, 'hdr');
  assert.equal(settings.get('rtx_video').category, 'video');
  assert.equal(componentGate(undefined), 'missing');
  assert.equal(componentGate({ state: 'missing', nvidia_gpu: false }), 'no_gpu');
  assert.equal(componentGate({ state: 'failed', nvidia_gpu: false }), 'no_gpu');
  assert.equal(componentGate({ state: 'ready', installed: true, nvidia_gpu: false }), 'ready');
  assert.equal(componentGate({ state: 'download', nvidia_gpu: true }), 'download');
  // An installed component stays ready while the host fetches the next version's.
  assert.equal(componentGate({ state: 'download', installed: true, nvidia_gpu: true }), 'ready');
  assert.equal(componentGate({ state: 'failed', installed: true, nvidia_gpu: true }), 'ready');
  assert.deepEqual(values.nvidiaEnhancements({ pyrowave: true, rtx_hdr: false, rtx_video: true }), ['rtx_video']);
  assert.deepEqual(values.nvidiaEnhancements({ rtx_hdr: true, rtx_video: true }), ['rtx_hdr', 'rtx_video']);
  assert.deepEqual(values.nvidiaEnhancements(undefined), []);
});

/** The host's Rust sources without their tests, by path under `rust/`. */
