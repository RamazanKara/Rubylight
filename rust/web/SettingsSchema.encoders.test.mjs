import assert from 'node:assert/strict';
import { after, test } from 'node:test';
import {
  ALWAYS_ON, categoryOf, computeChanges, describeDefault, differsFromDefault, effective,
  matchesSetting, numberError, own, parts, pending, schema, searchWords, server, settings,
  shipped, toServerCommands, types, values,
} from './settings-schema-test-helpers.mjs';
after(() => server.close());

test('each encoder group shows for its encoder, and Automatic shows the one for this PC\'s GPUs', () => {
  const { NATIVE_ENCODERS } = types;
  const groups = { amf: 'AMD AMF', nvenc: 'NVIDIA NVENC' };
  const conditional = ['amd_qvbr_quality_level', 'nvenc_target_quality', 'nvenc_peak_bitrate_ratio'];
  for (const [backend, group] of Object.entries(groups)) {
    const members = [...settings.values()].filter(setting => setting.group === group);
    assert(members.length > 10, group);
    for (const setting of members) {
      assert.match(setting.inactiveHint ?? '', backend === 'amf' ? /AMD AMF/ : /NVIDIA NVENC/, setting.key);
      if (conditional.includes(setting.key)) continue;
      const shown = (values) => setting.visibleWhen(values);
      // Chosen by name, including Apollo's and Vibepollo's names, whatever the GPUs.
      for (const encoder of backend === 'amf' ? ['amf', 'amdvce', 'amdvce_legacy'] : ['nvenc', 'nvenc_experimental', 'nvenc_legacy']) {
        assert.equal(shown({ encoder, [NATIVE_ENCODERS]: ['amf', 'nvenc'] }), true, `${setting.key} with ${encoder}`);
        assert.equal(shown({ encoder, [NATIVE_ENCODERS]: [] }), true, `${setting.key} with ${encoder}`);
      }
      // Naming another vendor's encoder hides it.
      for (const other of backend === 'amf' ? ['nvenc', 'qsv'] : ['amf', 'qsv']) {
        assert.equal(shown({ encoder: other, [NATIVE_ENCODERS]: ['amf', 'nvenc', 'qsv'] }), false, `${setting.key} with ${other}`);
      }
      // Automatic (and PyroWave, automatic for other codecs) follows the GPUs.
      for (const encoder of [undefined, 'auto', 'pyrowave']) {
        assert.equal(shown({ encoder, [NATIVE_ENCODERS]: [backend] }), true, `${setting.key} with ${encoder}`);
        assert.equal(shown({ encoder, [NATIVE_ENCODERS]: [backend === 'amf' ? 'nvenc' : 'amf'] }), false, `${setting.key} with ${encoder}`);
        assert.equal(shown({ encoder, [NATIVE_ENCODERS]: ['qsv'] }), false, `${setting.key} with ${encoder}`);
        assert.equal(shown({ encoder, [NATIVE_ENCODERS]: ['amf', 'nvenc'] }), true, `${setting.key} with ${encoder}`);
      }
      // Before the GPUs are known, AMF shows as before and NVENC waits.
      assert.equal(shown({ encoder: 'auto' }), backend === 'amf', setting.key);
    }
  }
  const nv = { encoder: 'auto', [NATIVE_ENCODERS]: ['nvenc'] };
  assert.equal(settings.get('amd_qvbr_quality_level').visibleWhen({ encoder: 'pyrowave', amd_rc: 'qvbr' }), true);
  assert.equal(settings.get('amd_qvbr_quality_level').visibleWhen({ encoder: 'amf', amd_rc: 'cbr' }), false);
  assert.equal(settings.get('amd_qvbr_quality_level').visibleWhen({ ...nv, amd_rc: 'qvbr' }), false);
  assert.equal(settings.get('nvenc_target_quality').visibleWhen({ ...nv, nvenc_rate_control: 'vbr' }), true);
  assert.equal(settings.get('nvenc_target_quality').visibleWhen(nv), false);
  assert.equal(settings.get('nvenc_insert_filler_data').visibleWhen({ ...nv, nvenc_rate_control: 'vbr' }), false);
  assert.equal(settings.get('nvenc_target_quality').visibleWhen({ encoder: 'amf', nvenc_rate_control: 'vbr' }), false);
  assert.equal(settings.get('nvenc_min_qp_hevc').visibleWhen(nv), true);
  assert.equal(settings.get('nvenc_min_qp_hevc').visibleWhen({ encoder: 'amf' }), false);
});

test('encoder rules keep Intel Quick Sync distinct from Automatic, AMF and NVENC', async () => {
  const rules = await server.ssrLoadModule('/src/lib/schema/rules.gen.ts');
  const { NATIVE_ENCODERS } = types;
  for (const encoder of ['qsv', 'quicksync']) {
    assert.equal(rules.qsv({ encoder }), true, encoder);
    assert.equal(rules.amf({ encoder }), false, encoder);
    assert.equal(rules.nvenc({ encoder }), false, encoder);
  }
  assert.equal(rules.qsv({ encoder: 'auto', [NATIVE_ENCODERS]: ['qsv'] }), true);
  assert.equal(rules.qsv({ encoder: 'auto', [NATIVE_ENCODERS]: ['amf'] }), false);
  assert.equal(rules.qsv({ encoder: 'auto', [NATIVE_ENCODERS]: ['amf', 'nvenc'] }), false);
  assert.equal(rules.qsv({ encoder: 'auto' }), false);
});

test('encoder focus shows in the Encoder group for AMF and for NVENC', () => {
  const { NATIVE_ENCODERS } = types;
  const focus = settings.get('encoder_focus');
  assert.equal(focus.group, 'Encoder');
  assert.match(focus.inactiveHint, /AMD AMF or NVIDIA NVENC/);
  for (const encoder of ['amf', 'nvenc']) {
    assert.equal(focus.visibleWhen({ encoder, [NATIVE_ENCODERS]: ['amf', 'nvenc'] }), true, encoder);
  }
  for (const native of [['amf'], ['nvenc']]) {
    assert.equal(focus.visibleWhen({ encoder: 'auto', [NATIVE_ENCODERS]: native }), true, native[0]);
  }
  for (const encoder of ['qsv', 'quicksync']) {
    assert.equal(focus.visibleWhen({ encoder, [NATIVE_ENCODERS]: ['amf', 'nvenc', 'qsv'] }), false, encoder);
  }
  assert.equal(focus.visibleWhen({ encoder: 'auto', [NATIVE_ENCODERS]: ['qsv'] }), false, 'Intel-only Automatic hides AMF/NVENC focus');
});

test('the Intel conversion shows only where Quick Sync encodes on Windows, and is off', async () => {
  const { NATIVE_ENCODERS } = types;
  const beside = settings.get('quicksync_d3d12_conversion');
  assert.equal(beside.group, 'Encoder');
  assert.equal(beside.default, false);
  assert.equal(beside.advanced, true);
  assert.equal(beside.visibleWhen({ encoder: 'qsv', [NATIVE_ENCODERS]: ['amf', 'qsv'] }), true);
  assert.equal(beside.visibleWhen({ encoder: 'auto', [NATIVE_ENCODERS]: ['qsv'] }), true);
  assert.equal(beside.visibleWhen({ encoder: 'auto', [NATIVE_ENCODERS]: ['amf', 'nvenc'] }), false);
  for (const encoder of ['amf', 'nvenc']) {
    assert.equal(beside.visibleWhen({ encoder, [NATIVE_ENCODERS]: ['amf', 'nvenc', 'qsv'] }), false, encoder);
  }
  const { linuxSettings } = await server.ssrLoadModule('/src/lib/schema/linux.ts');
  assert.ok(!linuxSettings(parts).some(setting => setting.key === beside.key));
});

test('the NVIDIA 10-bit 4:4:4 conversion shows only where NVENC encodes on Windows, and defaults on', async () => {
  const { NATIVE_ENCODERS } = types;
  const beside = settings.get('nvenc_cuda_444_compute');
  assert.equal(beside.group, 'NVIDIA NVENC');
  assert.equal(beside.default, true);
  assert.equal(beside.advanced, true);
  assert.equal(beside.visibleWhen({ encoder: 'nvenc', [NATIVE_ENCODERS]: ['nvenc'] }), true);
  assert.equal(beside.visibleWhen({ encoder: 'auto', [NATIVE_ENCODERS]: ['nvenc'] }), true);
  for (const encoder of ['amf', 'qsv']) {
    assert.equal(beside.visibleWhen({ encoder, [NATIVE_ENCODERS]: ['amf', 'nvenc', 'qsv'] }), false, encoder);
  }
  const { linuxSettings } = await server.ssrLoadModule('/src/lib/schema/linux.ts');
  assert.ok(!linuxSettings(parts).some(setting => setting.key === beside.key));
});

test('Automatic uses AMF on AMD, NVENC on NVIDIA and QSV on Intel GPUs, on the chosen graphics card', () => {
  const gpu = (name, vendor, pnp_id = null) => ({ name, vendor, dedicated_memory: 0, luid: [1, 0], pnp_id });
  const radeon = gpu('AMD Radeon RX 7900 XT', 0x1002, 'PCI\\VEN_1002&DEV_744C\\1');
  const geforce = gpu('NVIDIA GeForce RTX 4090', 0x10de, 'PCI\\VEN_10DE&DEV_2684\\1');
  const arc = gpu('Intel(R) Arc(TM) A770', 0x8086, 'PCI\\VEN_8086&DEV_56A0\\1');
  // As encoder_gpu.rs: by vendor ID; Automatic prefers AMD/NVIDIA over Intel on hybrid PCs.
  assert.deepEqual(values.nativeEncoders([radeon, arc], ''), ['amf', 'qsv']);
  assert.deepEqual(values.nativeEncoders([arc], ''), ['qsv']);
  assert.deepEqual(values.nativeEncoders([radeon, geforce, arc], ''), ['amf', 'nvenc', 'qsv']);
  assert.deepEqual(values.nativeEncoders([radeon, geforce], ''), ['amf', 'nvenc']);
  assert.deepEqual(values.nativeEncoders([radeon, geforce], 'nvidia geforce rtx 4090'), ['nvenc']);
  assert.deepEqual(values.nativeEncoders([radeon, arc], 'intel(r) arc(tm) a770'), ['qsv']);
  // The device ID wins over the name, as on the host.
  assert.deepEqual(values.nativeEncoders([radeon, geforce], 'NVIDIA GeForce RTX 4090', 'pci\\ven_1002&dev_744c\\1'), ['amf']);
  assert.deepEqual(values.nativeEncoders([radeon, arc], '', 'pci\\ven_8086&dev_56a0\\1'), ['qsv']);
  assert.deepEqual(values.nativeEncoders([radeon], 'Unavailable GPU'), []);
  assert.deepEqual(values.nativeEncoders(null, ''), []);
});

test('the encoders offered are Automatic, AMD AMF, NVIDIA NVENC, Intel Quick Sync and PyroWave', () => {
  const encoder = settings.get('encoder');
  assert.deepEqual(encoder.control.options.map(option => option.value), ['auto', 'amf', 'nvenc', 'qsv', 'pyrowave']);
  assert.deepEqual(encoder.control.options.find(option => option.value === 'qsv'), { value: 'qsv', label: 'Intel Quick Sync' });
  assert.deepEqual(Object.keys(encoder.aliases.spellings).sort(), ['amdvce', 'amdvce_experimental', 'amdvce_ffmpeg', 'amdvce_legacy', 'nvenc_experimental', 'nvenc_legacy', 'quicksync']);
  assert.match(encoder.description, /Intel Quick Sync/);
  assert.match(encoder.details, /native hardware/);
  assert.match(encoder.details, /not FFmpeg/);
  assert.match(encoder.details, /D3D11/);
  assert.match(encoder.details, /4:2:0/);
  assert.match(encoder.details, /GPU probe/);
  assert.doesNotMatch(`${encoder.label} ${encoder.description} ${encoder.details}`, /experimental|beta|preview/i);
  assert.deepEqual(settings.get('rtss_frame_limit_type').control.options.map(option => option.value), ['auto', 'async', 'front edge sync', 'back edge sync', 'nvidia reflex']);
  for (const setting of schema.settings) assert.doesNotMatch(setting.key, /^(qsv_|sw_)|^(min_threads|frame_limiter_disable_vsync|dd_wa_dummy_plug_hdr10)$/, setting.key);
});

test('the NVENC group holds exactly the settings the NVENC encoder reads, with its defaults', async () => {
  const { readFile } = await import('node:fs/promises');
  // The encoder's settings, the GPU priority it runs at and the driver's power profile.
  const source = (await Promise.all(['../core/media-policy/src/nvenc.rs', '../core/media-policy/src/nvenc_444.rs', '../windows/graphics/src/gpu_priority.rs', '../windows/graphics/src/nvidia_profile.rs']
    .map(path => readFile(new URL(path, import.meta.url), 'utf8')))).join('\n');
  const read = [...new Set([...source.matchAll(/"(nvenc_[a-z0-9_]+)"/g)].map(match => match[1]))].sort();
  const shown = [...settings.values()].filter(setting => setting.key.startsWith('nvenc_'));
  assert.deepEqual(shown.map(setting => setting.key).sort(), read);
  assert(shown.every(setting => setting.group === 'NVIDIA NVENC' && setting.category === 'encoders'));
  assert.equal(settings.has('nvenc_high_refresh'), false);
  assert.equal(settings.has('nvenc_h264_cavlc'), false);
  const twopass = settings.get('nvenc_twopass');
  assert.deepEqual(twopass.control.options.map(option => option.value), ['disabled', 'below_120', 'quarter_res', 'full_res']);
  assert.equal(differsFromDefault(twopass, {}, { nvenc_twopass: 'below_120' }), true);
  const { OVERRIDE_ALLOWED } = await server.ssrLoadModule('/src/lib/schema/overrides.gen.ts');
  assert(OVERRIDE_ALLOWED.includes(twopass.key));
  // nvenc.rs Tuning::new and nvenc_444.rs defaults.
  for (const [key, value] of [
    ['nvenc_preset', '1'], ['nvenc_twopass', 'quarter_res'], ['nvenc_rate_control', 'cbr'], ['nvenc_target_quality', 0], ['nvenc_peak_bitrate_ratio', '1.5'],
    ['nvenc_spatial_aq', true], ['nvenc_temporal_aq', false], ['nvenc_split_encode', 'auto'],
    ['nvenc_latency_over_power', true],
    ['nvenc_vbv_increase', 0], ['nvenc_weighted_prediction', false], ['nvenc_insert_filler_data', false],
    ['nvenc_min_qp_h264', 0], ['nvenc_min_qp_hevc', 0], ['nvenc_min_qp_av1', 0],
    ['nvenc_cuda_444_compute', true],
  ]) {
    assert.equal(settings.get(key).default, value, key);
  }
  assert.deepEqual(settings.get('nvenc_split_encode').control.options.map(option => option.value),
    ['auto', 'driver_decides', 'enabled', 'disabled', 'two_strips', 'three_strips', 'four_strips']);
  for (const setting of shown) assert.doesNotMatch(`${setting.label} ${setting.description} ${setting.details ?? ''}`, /experimental|FFmpeg/i, setting.key);
});

test('frame rates the host parses reject a fourth decimal place', () => {
  // framegen.rs Rate::parse: a fixed refresh rate with four decimals fails every stream.
  for (const key of ['dd_manual_refresh_rate', 'frame_limiter_fps_limit']) {
    const setting = settings.get(key);
    assert.equal(numberError(setting, '59.9401'), 'Enter at most three decimal places.', key);
    assert.equal(numberError(setting, '59.94'), '', key);
    assert.equal(numberError(setting, '119.880'), '', key);
    assert.equal(numberError(setting, '120'), '', key);
  }
  assert.equal(numberError(settings.get('key_repeat_frequency'), '24.95'), '');
});

test('a fixed resolution must be WIDTHxHEIGHT within the host limits', () => {
  assert.equal(typeof values.textError, 'function');
  const setting = settings.get('dd_manual_resolution');
  for (const ok of ['', '2560x1440', '2560X1440', ' 1920 x 1080 ', '1920 × 1080', '320x200', '7680x4320']) assert.equal(values.textError(setting, ok), '', ok);
  for (const bad of ['2560*1440', '2560x', 'x1440', '2560x1440x60']) {
    assert.equal(values.textError(setting, bad), 'Enter a resolution such as 2560 × 1440.', bad);
  }
  for (const bad of ['319x200', '7681x1080', '1920x199', '1920x4321']) {
    assert.match(values.textError(setting, bad), /width from 320 to 7680/, bad);
  }
  assert.equal(values.textError(settings.get('fallback_mode'), 'anything'), '');
  assert.equal(setting.requiredWhen({ dd_resolution_option: 'manual' }), true);
  assert.equal(setting.requiredWhen({ dd_resolution_option: 'auto' }), false);
  assert.equal(settings.get('dd_manual_refresh_rate').requiredWhen({ dd_refresh_rate_option: 'manual' }), true);
});

test('emergency restore hotkey uses a single chord setting and retires separate modifiers', () => {
  assert.equal(settings.has('dd_snapshot_restore_hotkey_modifiers'), false);
  const hotkey = settings.get('dd_snapshot_restore_hotkey');
  assert.equal(hotkey.control.kind, 'text');
  assert.match(hotkey.control.placeholder, /Ctrl\+Alt\+Shift\+F9/);
});

test('editing commands keeps fields the console does not show', () => {
  const prep = { do: 'a.cmd', undo: 'b.cmd', elevated: false, timeout_ms: 500 };
  const changes = computeChanges(settings, { global_prep_cmd: [{ ...prep, do: ' c.cmd ' }] }, { global_prep_cmd: [prep] });
  assert.deepEqual(changes, { global_prep_cmd: [{ ...prep, do: 'c.cmd' }] });
  const host = { name: 'Lock', cmd: 'lock.cmd', elevated: false, icon: 'lock' };
  assert.deepEqual(computeChanges(settings, { server_cmd: [{ ...host, name: 'Lock PC' }] }, { server_cmd: [host] }), {
    server_cmd: [{ ...host, name: 'Lock PC' }],
  });
});

test('host commands are shown as elevated only when the host would elevate them', () => {
  // stream.rs reads elevated with as_bool: the text "true" is not elevated.
  assert.equal(toServerCommands([{ name: 'a', cmd: 'a', elevated: 'true' }])[0].elevated, false);
  assert.equal(toServerCommands([{ name: 'a', cmd: 'a', elevated: true }])[0].elevated, true);
});

test('an unset virtual display mode keeps the OS-dependent default without hiding an explicit per-device choice', () => {
  const key = 'virtual_display_mode';
  const setting = settings.get(key);
  assert.equal(effective(setting, {}, {}), '');
  assert.equal(describeDefault(setting).text, 'One for each device on Windows 11 23H2 or later, otherwise a monitor');
  assert.deepEqual(computeChanges(settings, { [key]: 'per_client' }, {}), { [key]: 'per_client' });
  assert.deepEqual(computeChanges(settings, { [key]: '' }, { [key]: 'disabled' }), { [key]: null });
});

test('retired dead keys stay out of the schema while essentials remain visible', () => {
  for (const key of ['limit_framerate', 'amd_coder', 'nvenc_h264_cavlc', 'pyrowave_critical_fec_percentage', 'dd_activate_virtual_display']) {
    assert.equal(settings.has(key), false, key);
  }
  assert.equal(settings.get('stream_preset').advanced, false);
  assert.equal(settings.get('max_bitrate').advanced, false);
});

test('foldStatus counts customized and unsaved settings and opens for unsaved ones', () => {
  const { foldStatus } = values;
  const group = [...settings.values()].filter(setting => setting.group === 'Frame pacing');
  const none = foldStatus(group, {}, {}, new Set());
  assert.deepEqual(none, { customized: 0, unsaved: 0, mustOpen: false });
  const stored = foldStatus(group, {}, { phase_lock: false }, new Set());
  assert.deepEqual(stored, { customized: 1, unsaved: 0, mustOpen: false });
  const edited = foldStatus(group, { phase_lock: false }, {}, new Set(['phase_lock']));
  assert.deepEqual(edited, { customized: 1, unsaved: 1, mustOpen: true });
  const reverted = foldStatus(group, { phase_lock: true }, { phase_lock: false }, new Set(['phase_lock']));
  assert.deepEqual(reverted, { customized: 0, unsaved: 1, mustOpen: true });
});

test('bitrate and pacing controllers say which one wins', () => {
  // The finer points live behind More; descriptions are capped at two short sentences.
  const says = (key, pattern) => assert.match(settings.get(key).details, pattern, key);
  says('bitrate_adaptation', /device manages bitrate, its choice takes priority/);
  const bitrate = settings.get('bitrate_adaptation');
  assert.equal(bitrate.label, 'Bitrate');
  assert.deepEqual(bitrate.control.options.map(({value, label}) => [value, label]), [
    ['off', 'Keep requested bitrate'], ['on', 'Auto'], ['delay', 'Auto · Favor low delay'],
  ]);
  says('packet_pacing', /fixed pacing cap/);
  // The retired host bitrate controller no longer switches the others off.
  for (const key of ['packet_pacing', 'bitrate_adaptation']) {
    const setting = settings.get(key);
    assert.doesNotMatch(`${setting.details} ${setting.inactiveHint ?? ''}`, /Adapt bitrate on this PC/, key);
    assert.equal(setting.visibleWhen?.({ host_adaptive_bitrate: true }) ?? true, true, key);
  }
});

test('constant frame rate follows the stream and custom rates still apply only to still pictures', () => {
  const setting = settings.get('minimum_fps_target');
  assert.equal(setting.label, 'Constant frame rate');
  assert.deepEqual(setting.control.presets, [{value: -1, label: 'Constant'}]);
  assert.equal(numberError(setting, '-1'), '');
  assert.notEqual(numberError(setting, '-0.5'), '');
  assert.equal(setting.default, '');
  assert.equal(setting.defaultText, 'Automatic');
  assert.match(setting.description, /bandwidth and power/);
  assert.match(setting.details, /VRR.*48 fps.*Desktop/);
  assert.match(setting.details, /Custom.*still pictures only/);
});

test('RTX Video strength maps to Off + 4 discrete levels, preserves raw saved values, and warns on intensity 0', () => {
  const intensity = settings.get('rtx_video_intensity');
  assert.equal(intensity.control.kind, 'select');
  assert.deepEqual(
    intensity.control.options.map(option => [option.value, option.label]),
    [
      ['0', 'Off'],
      ['25', 'Level 1 (Low)'],
      ['50', 'Level 2 (Medium)'],
      ['75', 'Level 3 (High)'],
      ['100', 'Level 4 (Ultra)'],
    ],
  );
  // Raw saved integer values map to their discrete tier without creating spurious dirty changes.
  assert.equal(values.normalise(intensity, 40), '50');
  assert.deepEqual(computeChanges(settings, { rtx_video_intensity: '50' }, { rtx_video_intensity: 40 }), {});
  assert.deepEqual(computeChanges(settings, { rtx_video_intensity: '75' }, { rtx_video_intensity: 40 }), { rtx_video_intensity: '75' });
  // rtx_video = true with intensity 0 raises a clear caution.
  assert.match(intensity.cautionWhen({ rtx_video: true, rtx_video_intensity: '0' }) ?? '', /will not run/);
  assert.equal(intensity.cautionWhen({ rtx_video: true, rtx_video_intensity: '50' }), undefined);
  assert.equal(intensity.cautionWhen({ rtx_video: false, rtx_video_intensity: '0' }), undefined);
});

test('DVR replay buffer estimate reports achievable duration and RAM usage', async () => {
  const { dvrBufferEstimate, achievableSeconds, estimatedRamMiB } = await server.ssrLoadModule('/src/components/settings/dvr-estimate.ts');
  assert.equal(estimatedRamMiB(60, 50), 358);
  assert.equal(achievableSeconds(60, 512, 50), 60);
  assert.equal(achievableSeconds(60, 512, 100), 42);
  const defaultText = dvrBufferEstimate({ dvr_ring_seconds: '60', dvr_max_ram_mb: 512 });
  assert.match(defaultText, /512 MiB fits the full 60 s up to ~71 Mbps/);
  assert.match(defaultText, /~42 s at 100 Mbps/);
  const cappedText = dvrBufferEstimate({ dvr_ring_seconds: '60', dvr_max_ram_mb: 512, max_bitrate: 100000 });
  assert.match(cappedText, /At your 100 Mbps bitrate limit, 512 MiB holds about 42 s of your 60 s target/);
  const fitsText = dvrBufferEstimate({ dvr_ring_seconds: '60', dvr_max_ram_mb: 512, max_bitrate: 40000 });
  assert.match(fitsText, /At your 40 Mbps bitrate limit, 60 s uses up to ~287 MiB of your 512 MiB limit \(full 60 s fits\)/);
});

const { withPreset } = await server.ssrLoadModule('/src/lib/stream-presets.ts');
const { caution, currentValues, handSetCautions } = values;
const amfValues = (described, config, native = ['amf']) => ({
  ...currentValues(described, {}, config),
  [types.NATIVE_ENCODERS]: native,
});
const costs = (config, native) =>
  handSetCautions(schema.settings, amfValues(schema.settings, config, native), {}, config).map(({ setting }) => setting.key);

test('AMF values that cost the stream say so; the defaults and costless choices say nothing', () => {
  const reported = {
    amd_usage: 'auto', amd_quality: 'auto', amd_rc: 'auto', amd_max_frame_size: 0,
    amd_enforce_hrd: 'enabled', amd_vbaq: 'auto', amd_av1_latency_mode: 'auto',
  };
  assert.deepEqual(costs(reported), ['amd_usage', 'amd_max_frame_size']);
  assert.match(caution(settings.get('amd_usage'), amfValues(schema.settings, reported)), /transcoding profile/);
  assert.match(caution(settings.get('amd_max_frame_size'), amfValues(schema.settings, reported)), /error correction/);
  assert.deepEqual(costs({}), []);
  assert.deepEqual(costs(reported, ['nvenc']), []);
  assert.deepEqual(costs({ amd_realtime_gpu_priority: 'enabled' }), ['amd_realtime_gpu_priority']);
  assert.match(
    caution(settings.get('amd_realtime_gpu_priority'), amfValues(schema.settings, { amd_realtime_gpu_priority: 'enabled' })),
    /RX 9070 XT/,
  );
  const amdRealtime = settings.get('amd_realtime_gpu_priority');
  assert.equal(amdRealtime.default, false);
  assert.equal(amdRealtime.advanced, true);
  assert.equal(amdRealtime.control.kind, 'toggle');
  assert.deepEqual([amdRealtime.category, amdRealtime.group], ['encoders', 'AMD AMF']);
  // AMF settings do not apply where Automatic uses NVENC.
  assert.deepEqual(costs({ amd_quality: 'quality' }, ['nvenc']), []);
  assert.deepEqual(costs({ amd_realtime_gpu_priority: 'enabled' }, ['nvenc']), []);
  for (const [config, key, text] of [
    [{ amd_usage: 'transcoding' }, 'amd_usage', /queues frames/],
    [{ amd_usage: 'lowlatency_high_quality' }, 'amd_usage', /0\.9 ms per AV1 frame/],
    [{ amd_quality: 'quality' }, 'amd_quality', /especially on AV1/],
    [{ amd_rc: 'qvbr' }, 'amd_rc', /pre-analysis/],
    [{ amd_preanalysis: true }, 'amd_preanalysis', /~20 ms of latency/],
    [{ amd_av1_latency_mode: 'none' }, 'amd_av1_latency_mode', /1\.3 ms per AV1 frame/],
  ]) {
    assert.deepEqual(costs(config), [key], JSON.stringify(config));
    assert.match(caution(settings.get(key), amfValues(schema.settings, config)), text, key);
  }
  for (const config of [
    { amd_usage: 'ultralowlatency' }, { amd_usage: 'not-a-usage' }, { amd_usage: 'webcam' }, { amd_quality: 'balanced' },
    { amd_rc: 'cbr' }, { amd_max_frame_size: 2 },
    { amd_av1_latency_mode: 'lowest' }, { amd_enforce_hrd: 'enabled' },
  ]) assert.deepEqual(costs(config), [], JSON.stringify(config));
});

test('a value that exposes the PC, loses progress or adds delay says so; the defaults say nothing', () => {
  const risks = (config) =>
    handSetCautions(schema.settings, currentValues(schema.settings, {}, config), {}, config).map(({ setting }) => setting.key);
  assert.deepEqual(risks({}), []);
  for (const [config, key, text] of [
    [{ upnp: 'enabled' }, 'upnp', /exposed to the internet/],
    [{ wan_encryption_mode: 0 }, 'wan_encryption_mode', /without encryption/],
    [{ origin_web_ui_allowed: 'wan' }, 'origin_web_ui_allowed', /reachable from the internet/],
    [{ enable_dsu_server: 'enabled', dsu_server_lan: 'enabled' }, 'dsu_server_lan', /Unauthenticated/],
    [{ dd_configuration_option: 'ensure_only_display' }, 'dd_configuration_option', /monitors will turn off/],
    [{ terminate_on_pause: 'enabled' }, 'terminate_on_pause', /Unsaved game progress/],
    [{ exit_timeout: 0 }, 'exit_timeout', /force-closed immediately/],
    [{ guest_join: 'allow' }, 'guest_join', /without asking/],
    [{ frame_pacing: 'grid' }, 'frame_pacing', /Adds latency/],
  ]) {
    assert.deepEqual(risks(config), [key], JSON.stringify(config));
    assert.match(caution(settings.get(key), currentValues(schema.settings, {}, config)), text, key);
  }
  for (const config of [
    { wan_encryption_mode: 2 }, { origin_web_ui_allowed: 'pc' }, { dd_configuration_option: 'ensure_primary' },
    { exit_timeout: 30 }, { guest_join: 'ask' },
  ]) assert.deepEqual(risks(config), [], JSON.stringify(config));
});

test('the DSU server is on this PC unless local-network access is turned on', () => {
  const server = settings.get('enable_dsu_server');
  assert.equal(server.restart, true);
  assert.match(server.description, /Turn off unless you use emulators/);
  assert.match(server.details, /127\.0\.0\.1/);
  assert.match(server.details, /no password/);
  assert.match(server.details, /Enable LAN access below/);
  assert.equal(server.cautionWhen, undefined);
  const lan = settings.get('dsu_server_lan');
  assert.deepEqual([lan.category, lan.group, lan.default], ['input', 'Controllers', false]);
  assert.equal(lan.restart, true);
  assert.match(lan.description, /emulators on other PCs/);
  assert.match(lan.description, /unauthenticated/i);
  assert.match(lan.description, /read controller input/);
  assert.match(lan.details, /read controller input/i);
  assert.match(lan.details, /trusted networks/i);
  assert.match(lan.cautionWhen({ dsu_server_lan: 'enabled' }), /Unauthenticated/);
  assert.equal(lan.cautionWhen({ dsu_server_lan: 'disabled' }), undefined);
  // It only appears once controllers and the DSU server are on.
  assert.equal(lan.visibleWhen({}), false);
  assert.equal(lan.visibleWhen({ enable_dsu_server: 'enabled' }), true);
  assert.equal(lan.visibleWhen({ controller: false, enable_dsu_server: 'enabled' }), false);
});

test('a preset that removes the frame cap shows it on the row, not as a hand-set cost', () => {
  const described = withPreset(schema.settings, 'reference');
  const config = { stream_preset: 'reference' };
  const current = amfValues(described, config);
  const cap = described.find(setting => setting.key === 'amd_max_frame_size');
  assert.match(caution(cap, current), /error correction/);
  assert.deepEqual(handSetCautions(described, current, {}, config), []);
});

test('a dismissed caution stays dismissed when another listed one is fixed, and a new costly value shows again', () => {
  const { cautionPairs, cautionsPending, dismissCautions } = values;
  const config = { amd_usage: 'auto', amd_max_frame_size: 0 };
  const listed = handSetCautions(schema.settings, amfValues(schema.settings, config), {}, config);
  const pairs = cautionPairs(listed, amfValues(schema.settings, config));
  assert.deepEqual(pairs, ['amd_usage=auto', 'amd_max_frame_size=0']);
  assert.equal(cautionsPending(pairs, []), true);
  const dismissed = dismissCautions(pairs, []);
  assert.equal(cautionsPending(pairs, dismissed), false);
  // Usage fixed: the frame cap the user already dismissed stays dismissed.
  assert.equal(cautionsPending(['amd_max_frame_size=0'], dismissed), false);
  // Another costly value, or a listed setting moved to another costly value, shows the banner again.
  assert.equal(cautionsPending([...pairs, 'amd_preanalysis=true'], dismissed), true);
  assert.equal(cautionsPending(['amd_usage=transcoding', 'amd_max_frame_size=0'], dismissed), true);
  assert.equal(cautionsPending([], dismissed), false);
  assert.deepEqual(dismissCautions(['amd_usage=transcoding'], dismissed), [...pairs, 'amd_usage=transcoding']);
});
