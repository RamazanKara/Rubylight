import assert from 'node:assert/strict';
import { after, test } from 'node:test';
import {
  ALWAYS_ON, categoryOf, computeChanges, describeDefault, differsFromDefault, effective,
  matchesSetting, numberError, own, parts, pending, schema, searchWords, server, settings,
  shipped, toServerCommands, types, values,
} from './settings-schema-test-helpers.mjs';
after(() => server.close());

test('stream setup settings say when a change takes effect', () => {
  for (const key of ['frame_pacing', 'bitrate_adaptation', 'packet_pacing']) {
    assert.match(settings.get(key).details, /reconnect|next connection/i, key);
  }
});

test('Linux keeps shared encoder IDs and window matching, with a private close default', async () => {
  const { linuxSettings } = await server.ssrLoadModule('/src/lib/schema/linux.ts');
  const linux = new Map(linuxSettings(parts).map(setting => [setting.key, setting]));
  assert.equal(linux.get('gamescope').default, false);
  assert.equal(linux.get('gamescope_close_steam').default, false);
  assert.equal(linux.get('gamescope_steam_profile').default, '');
  assert.ok(values.textError(linux.get('gamescope_steam_profile'), '../desktop'));
  assert.equal(values.textError(linux.get('gamescope_steam_profile'), 'Handheld-1'), '');
  assert.equal(settings.has('gamescope'), false);
  const choices = key => linux.get(key).control.options.map(option => option.value);
  assert.deepEqual(choices('encoder'), ['auto', 'amf', 'nvenc', 'qsv', 'pyrowave', 'software']);
  assert.ok(linux.get('encoder_focus').visibleWhen({ encoder: 'software' }));
  assert.equal(linux.get('encoder_focus').visibleWhen({ encoder: 'amf' }), false);
  assert.match(linux.get('pairing_pin_popup').details, /SDL 3/);
  assert.deepEqual(choices('capture_window'), ['display', 'window', 'window_focus']);
  assert.ok(linux.has('capture_window_exe') && linux.has('capture_window_title'));
  assert.equal(linux.get('capture_window_closed').default, 'end');
  assert.equal(own.get('capture_window_closed').default, 'display');
  assert.equal(linux.has('capture_window_frame'), false);
});

test('only Windows offers per-app voice chat routing', async () => {
  const { linuxSettings } = await server.ssrLoadModule('/src/lib/schema/linux.ts');
  const { macSettings } = await server.ssrLoadModule('/src/lib/schema/macos.ts');
  for (const key of ['voice_chat_exclusion', 'voice_chat_apps']) {
    assert.ok(settings.has(key), key);
    assert.ok(!linuxSettings(parts).some(setting => setting.key === key), key);
    assert.ok(!macSettings(parts).some(setting => setting.key === key), key);
  }
});

test('Linux alone offers its Gamescope and its GPU priority', async () => {
  const { linuxSettings, linuxOnly } = await server.ssrLoadModule('/src/lib/schema/linux.ts');
  const { macSettings } = await server.ssrLoadModule('/src/lib/schema/macos.ts');
  const linux = new Map(linuxSettings(parts).map(setting => [setting.key, setting]));
  const mac = new Set(macSettings(parts).map(setting => setting.key));
  for (const [key, place, choices] of [
    ['gamescope_provider', ['library', 'App behavior'], ['auto', 'system']],
    ['stream_gpu_priority', ['encoders', 'Encoder'], ['auto', 'normal', 'high']],
  ]) {
    const setting = linux.get(key);
    assert.deepEqual([setting.category, setting.group], place);
    assert.deepEqual(setting.control.options.map(option => option.value), choices);
    assert.equal(setting.default, 'auto');
    assert.equal(setting.visibleWhen, undefined);
    assert.ok(linuxOnly(key) && !settings.has(key) && !mac.has(key), key);
  }
});

test('Linux offers static HDR controls without promising dynamic metadata', async () => {
  const { linuxSettings } = await server.ssrLoadModule('/src/lib/schema/linux.ts');
  const keys = new Set(linuxSettings(parts).map(setting => setting.key));
  assert.equal(keys.has('hdr_dynamic_metadata'), false);
  assert.ok(keys.has('hdr_peak_brightness') && keys.has('hdr_sdr_tone_map'));
  assert.ok(own.has('hdr_dynamic_metadata'));
});

test('AMF frame caps distinguish automatic, driver default and saved fixed limits', () => {
  const setting = settings.get('amd_max_frame_size');
  assert.equal(setting.default, 'auto');
  assert(setting.control.options.some(option => option.value === 'auto'));
  assert.equal(effective(setting, {}, {}), 'auto');
  assert.equal(differsFromDefault(setting, {}, { amd_max_frame_size: 0 }), true);
  assert.equal(differsFromDefault(setting, {}, { amd_max_frame_size: 2 }), true);
  assert.equal(differsFromDefault(setting, {}, { amd_max_frame_size: 'auto' }), false);
});

test('disconnect behavior defaults to restore and the paused timeout always shows', () => {
  assert.equal(settings.get('dd_disconnect_behavior').default, 'restore');
  assert.equal(settings.get('dd_config_revert_delay').visibleWhen, undefined);
  assert.equal(settings.get('dd_config_revert_on_disconnect'), undefined);
  assert.equal(settings.get('dd_hold_layout_while_paused').default, false);
  const retention = settings.get('dd_paused_virtual_display_timeout_secs');
  // Quick Suspend keeps the display as well, whatever On device disconnect says.
  assert.equal(retention.visibleWhen, undefined);
});

test('one error correction percentage serves every codec', () => {
  // The host's decay, per-device cap, and separate PyroWave FEC are retired; PyroWave follows Error correction.
  assert.equal(settings.has('adaptive_fec'), false);
  assert.equal(settings.has('fec_max_percentage'), false);
  assert.equal(settings.has('pyrowave_critical_fec_percentage'), false);
  assert.match(settings.get('fec_percentage').details, /PyroWave included/);
});

test('HDR dynamic metadata defaults on and ships HDR Vivid as a normal feature', () => {
  const setting = settings.get('hdr_dynamic_metadata');
  assert.equal(setting.default, true);
  assert.equal(setting.control.kind, 'toggle');
  assert.deepEqual([setting.category, setting.group], ['hdr', 'HDR']);
  assert.match(setting.details, /HEVC streams also carry HDR Vivid/);
  // Stock Moonlight strips HEVC SEI, so the reach is stated, not implied.
  assert.match(setting.details, /Moonlight drops them from HEVC before the decoder; Nightjar keeps them/);
  assert.doesNotMatch(`${setting.label} ${setting.description} ${setting.details}`, /experimental/i);
  assert.equal(differsFromDefault(setting, {}, {}), false);
  assert.equal(differsFromDefault(setting, {}, { hdr_dynamic_metadata: false }), true);
});

test('descriptions stay to two short sentences and keep the finer points behind More', () => {
  for (const setting of schema.settings) {
    assert(setting.description.length <= 180, `${setting.key}: ${setting.description.length} characters`);
    assert((setting.description.match(/[.!?](\s|$)/g) ?? []).length <= 2, setting.key);
    if (setting.details !== undefined) assert(setting.details.trim().length > 20, setting.key);
  }
  for (const category of schema.categories) assert(category.description.length <= 48, category.id);
});

test('search finds words that moved behind More, and configuration keys', () => {
  const find = (query, key) => matchesSetting(settings.get(key), categoryOf(settings.get(key)), searchWords(query));
  assert.equal(find('usbip-win2', 'gamepad'), true);
  assert.equal(find('fec_percentage', 'fec_percentage'), true);
  assert.equal(find('fec percentage', 'fec_percentage'), true);
  assert.equal(find('amd quality', 'amd_quality'), true);
  assert.equal(find('nvenc preset', 'nvenc_preset'), true);
  assert.equal(find('nvenc high refresh', 'nvenc_twopass'), true);
  assert.equal(find('amd quality', 'nvenc_preset'), false);
  assert.equal(find('amd quality', 'nvenc_min_qp_h264'), false);
});

test('the default is shown only when the saved value would differ from it', () => {
  const fec = settings.get('fec_percentage');
  assert.equal(differsFromDefault(fec, {}, {}), false);
  assert.equal(differsFromDefault(fec, {}, { fec_percentage: 20 }), false);
  assert.equal(differsFromDefault(fec, {}, { fec_percentage: '"20"' }), false);
  assert.equal(differsFromDefault(fec, {}, { fec_percentage: 30 }), true);
  assert.equal(differsFromDefault(fec, { fec_percentage: 30 }, {}), true);
  // Clearing the field or resetting goes back to the default.
  assert.equal(differsFromDefault(fec, { fec_percentage: '' }, { fec_percentage: 30 }), false);
  assert.equal(differsFromDefault(fec, { fec_percentage: null }, { fec_percentage: 30 }), false);
  // Spellings the host reads as the default.
  assert.equal(differsFromDefault(settings.get('stream_audio'), {}, { stream_audio: 'enabled' }), false);
  assert.equal(differsFromDefault(settings.get('hevc_mode'), {}, { hevc_mode: '0' }), false);
  assert.equal(differsFromDefault(settings.get('hevc_mode'), {}, { hevc_mode: 3 }), false);
  assert.equal(differsFromDefault(settings.get('hevc_mode'), {}, { hevc_mode: 1 }), true);
});

test('spellings the host reads as an option show as that option', () => {
  const shown = (key, stored) => values.normalise(settings.get(key), stored);
  for (const [key, stored, option] of [
    ['playnite_fullscreen_entry_enabled', true, 'true'],
    ['playnite_fullscreen_entry_enabled', 'false', 'false'],
    ['playnite_fullscreen_entry_enabled', 'off', 'false'],
    // encoder_policy.rs tristate; the fallback console writes true and false.
    ['amd_enforce_hrd', true, 'enabled'],
    ['amd_enforce_hrd', 'false', 'disabled'],
    ['amd_vbaq', true, 'enabled'],
    ['amd_vbaq', 'false', 'disabled'],
    ['amd_vbaq', ' ON ', 'enabled'],
    ['amd_vbaq', 0, 'disabled'],
    ['amd_high_motion_quality_boost', false, 'disabled'],
    ['amd_smart_access_video', 'off', 'disabled'],
    ['amd_split_frame', 'Yes', 'enabled'],
    ['amd_av1_screen_content', 1, 'enabled'],
    // framegen.rs reads letters and digits only.
    ['virtual_display_refresh', 'fixed-480hz', '480hz'],
    ['virtual_display_refresh', 'fixed-480-hz', '480hz'],
    ['virtual_display_refresh', 480, '480hz'],
    ['virtual_display_refresh', '8x', '480hz'],
    ['virtual_display_refresh', 'fixed-1000hz', 'vrr'],
    ['virtual_display_refresh', 'fixed-1000-hz', 'vrr'],
    ['virtual_display_refresh', 1000, 'vrr'],
    ['virtual_display_refresh', 'fixed_2x', 'legacy'],
    ['virtual_display_refresh', 'Smooth', 'enabled'],
    ['virtual_display_refresh', false, 'disabled'],
    ['rtss_frame_limit_type', 'front-edge-sync', 'front edge sync'],
    ['rtss_frame_limit_type', 'back_edge_sync', 'back edge sync'],
    ['rtss_frame_limit_type', 'nvidia-reflex', 'nvidia reflex'],
    ['hevc_mode', '2', '0'],
    ['hevc_mode', '3', '0'],
    ['av1_mode', 2, '0'],
    // config.rs log_level; the fallback console writes numbers.
    ['min_log_level', 0, 'verbose'],
    ['min_log_level', 'trace', 'verbose'],
    ['min_log_level', 2, 'info'],
    ['min_log_level', '3', 'warning'],
    ['min_log_level', 'WARN', 'warning'],
    ['min_log_level', 5, 'error'],
    ['min_log_level', 6, 'none'],
    ['min_log_level', 'Debug', 'debug'],
    ['encoder', 'amdvce', 'amf'],
    ['encoder', 'amdvce_experimental', 'amf'],
    ['encoder', 'amdvce_ffmpeg', 'amf'],
    ['encoder', 'amdvce_legacy', 'amf'],
    ['encoder', 'nvenc_experimental', 'nvenc'],
    ['encoder', 'nvenc_legacy', 'nvenc'],
    ['encoder', 'quicksync', 'qsv'],
    // nvenc.rs; Vibepollo saved these as nvenc_force_split_encode.
    ['nvenc_split_encode', 'forced', 'enabled'],
    ['nvenc_split_encode', true, 'enabled'],
    ['nvenc_split_encode', 'false', 'disabled'],
    ['nvenc_split_encode', 'driver_decides', 'driver_decides'],
    ['capture', 'dxgi', 'ddx'],
    ['capture', 'DDX', 'ddx'],
    ['frame_pacing', 'fixed', 'grid'],
    ['virtual_display_layout', 'Extended-Primary', 'extended_primary'],
    ['virtual_display_layout', 'ensure_only_display', 'exclusive'],
    ['gamepad', 'ds5', 'vhf_ds5'],
    ['gamepad', 'x360', 'vhf_xbox_one'],
    ['rtx_video_intensity', 0, '0'],
    ['rtx_video_intensity', 1, '25'],
    ['rtx_video_intensity', 25, '25'],
    ['rtx_video_intensity', 26, '50'],
    ['rtx_video_intensity', 40, '50'],
    ['rtx_video_intensity', 50, '50'],
    ['rtx_video_intensity', 51, '75'],
    ['rtx_video_intensity', 75, '75'],
    ['rtx_video_intensity', 76, '100'],
    ['rtx_video_intensity', 100, '100'],
    ['locale', 'pt-br', 'pt_BR'],
    ['locale', 'DE', 'de'],
  ]) {
    assert.equal(shown(key, stored), option, `${key} = ${JSON.stringify(stored)}`);
  }
  // Where the host compares exactly, or does not read a spelling, it stays as saved.
  for (const [key, stored] of [
    ['encoder', 'AMDVCE'],
    ['encoder', 'QUICKSYNC'],
    ['nvenc_split_encode', 'Forced'],
    ['gamepad', 'DS5'],
    ['amd_vbaq', 'maybe'],
    ['min_log_level', '7'],
    ['virtual_display_refresh', '4x'],
    ['amd_usage', 'ULTRALOWLATENCY'],
  ]) {
    assert.equal(shown(key, stored), stored, `${key} = ${stored}`);
  }
  assert.equal(shown('amd_vbaq', ''), '');
  const hrd = settings.get('amd_enforce_hrd');
  assert.equal(hrd.default, 'auto');
  assert.deepEqual(hrd.control.options.map(option => option.value), ['auto', 'enabled', 'disabled']);
});

test('every alias names one of its setting\'s options', () => {
  for (const setting of schema.settings) {
    if (!setting.aliases) continue;
    assert.equal(setting.control.kind, 'select', setting.key);
    const options = new Set(setting.control.options.map(option => option.value));
    for (const [spelling, option] of Object.entries(setting.aliases.spellings ?? {})) {
      assert(options.has(option), `${setting.key}: ${spelling} -> ${option}`);
      assert(!options.has(spelling), `${setting.key}: ${spelling} is an option`);
    }
  }
});

test('a saved alias is written back only when the edit means something else', () => {
  assert.deepEqual(computeChanges(settings, { encoder: 'amf' }, { encoder: 'amdvce' }), {});
  assert.deepEqual(computeChanges(settings, { encoder: 'nvenc' }, { encoder: 'amdvce' }), { encoder: 'nvenc' });
  assert.deepEqual(computeChanges(settings, { encoder: null }, { encoder: 'amdvce' }), { encoder: null });
  // Undone while a save has it on its way: once that is stored, going back is still to be saved.
  const undone = (stored, sending) => {
    const edits = { encoder: 'nvenc' };
    values.undoEdit(edits, 'encoder', stored, sending);
    return [computeChanges(settings, edits, stored), computeChanges(settings, edits, { ...stored, ...sending })];
  };
  assert.deepEqual(undone({ encoder: 'amdvce' }, null), [{}, {}]);
  assert.deepEqual(undone({ encoder: 'amdvce' }, { encoder: 'nvenc' }), [{}, { encoder: 'amdvce' }]);
  assert.deepEqual(undone({}, { encoder: 'nvenc' }), [{}, { encoder: null }]);
  assert.deepEqual(undone({ encoder: 'amdvce' }, { capture: 'wgc' }), [{}, {}], 'the save carries something else');
  assert.equal(differsFromDefault(settings.get('encoder'), {}, { encoder: 'amdvce' }), true);
  const vbaq = settings.get('amd_vbaq');
  // Choosing the option the alias already means sends nothing.
  assert.deepEqual(computeChanges(settings, { amd_vbaq: 'enabled' }, { amd_vbaq: 'true' }), {});
  assert.deepEqual(computeChanges(settings, { min_log_level: 'info' }, { min_log_level: 2 }), {});
  assert.deepEqual(computeChanges(settings, { amd_vbaq: 'disabled' }, { amd_vbaq: 'true' }), { amd_vbaq: 'disabled' });
  assert.deepEqual(computeChanges(settings, { amd_vbaq: null }, { amd_vbaq: 'true' }), { amd_vbaq: null });
  // An alias of the default is the default.
  assert.equal(differsFromDefault(settings.get('virtual_display_refresh'), {}, { virtual_display_refresh: 'legacy' }), false);
  assert.equal(differsFromDefault(settings.get('virtual_display_refresh'), {}, { virtual_display_refresh: '2x' }), false);
  assert.equal(differsFromDefault(settings.get('virtual_display_refresh'), {}, { virtual_display_refresh: 'enabled' }), true);
  assert.equal(differsFromDefault(settings.get('virtual_display_refresh'), {}, { virtual_display_refresh: 'vrr' }), true);
  assert.equal(differsFromDefault(settings.get('min_log_level'), {}, { min_log_level: 2 }), false);
  assert.equal(differsFromDefault(vbaq, {}, { amd_vbaq: 'true' }), true);
  // Visibility follows what the host reads.
  const current = values.currentValues(schema.settings, {}, { encoder: 'amdvce', amd_rc: 'qvbr' });
  assert.equal(current.encoder, 'amf');
  assert.equal(settings.get('amd_quality').visibleWhen(current), true);
  assert.equal(settings.get('amd_qvbr_quality_level').visibleWhen(current), true);
});
