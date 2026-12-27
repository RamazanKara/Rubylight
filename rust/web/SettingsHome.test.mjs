import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

const server = await createTestServer({ configFile: false });
const { schema, categoriesOf, settingsGroup, groupAnchor } = await server.ssrLoadModule('/src/lib/settings-schema.ts');
const main = await server.ssrLoadModule('/src/lib/schema/main.ts');
const { essentialSettings, conciseDefault } = await server.ssrLoadModule('/src/components/settings/essentials.ts');
const { searchSettings } = await server.ssrLoadModule('/src/components/settings/search.ts');
const { settings: extensions } = await server.ssrLoadModule('/src/lib/schema/extensions.ts');
const { describeDefault } = await server.ssrLoadModule('/src/components/settings/values.ts');
const { presets } = await server.ssrLoadModule('/src/lib/stream-presets.ts');
const { MAIN_SECTIONS, MAIN_KEYS, MAIN_BUDGET, ALWAYS_ON, DIAGNOSTICS, TRAILING_GROUPS, DEBUG_GROUP, onHome, presetOutcome } = main;
const { VIRTUAL_DISPLAY_OS } = await server.ssrLoadModule('/src/lib/settings-types.ts');
const settings = new Map(schema.settings.map(setting => [setting.key, setting]));
const source = name => readFile(new URL(`./src/${name}`, import.meta.url), 'utf8');
const byKey = new Map(schema.settings.map(setting => [setting.key, setting]));
/** Settings › Essentials as a fresh PC shows it. */
const essentials = (applies = () => true) =>
  essentialSettings(byKey, setting => setting.default, {}, 'balanced', undefined, applies);

test('every main key is a live schema setting, listed once', () => {
  assert.equal(new Set(MAIN_KEYS).size, MAIN_KEYS.length);
  for (const key of MAIN_KEYS) {
    const setting = settings.get(key);
    assert.ok(setting, `${key} is in the schema`);
    assert.notEqual(setting.pending, true, key);
    // The essentials show it without a parent choice turning it on first.
    assert.equal(setting.visibleWhen?.({}) ?? true, true, key);
    assert.equal(ALWAYS_ON.includes(key), false, key);
    assert.equal(TRAILING_GROUPS.has(setting.group), false, key);
  }
});

test('Essentials stays within its budget of 12 settings', () => {
  assert.equal(MAIN_BUDGET, 12);
  assert.ok(MAIN_KEYS.length <= MAIN_BUDGET, `${MAIN_KEYS.length} main settings`);
  assert.deepEqual(MAIN_SECTIONS.map(section => section.title), ['General', 'Picture', 'Audio', 'Network & access']);
  // The catalog groupings still describe the topics in Settings.
  for (const section of MAIN_SECTIONS) assert.equal(settingsGroup(section.id), section.id, section.id);
});

test('Essentials shows only everyday controls and preserves catalog values', () => {
  const rows = essentials();
  const keys = rows.map(row => row.key);
  assert.deepEqual(keys, [
    'sunshine_name', 'stream_preset', 'virtual_display_mode', 'virtual_display_layout',
    'stream_audio', 'enable_pairing',
  ]);
  assert.deepEqual(keys, MAIN_KEYS);
  assert.ok(keys.length <= MAIN_BUDGET);
  for (const row of rows) {
    const original = settings.get(row.key);
    const home = onHome(original, original.default);
    assert.equal(row.control.kind, home.control.kind);
    assert.equal(row.default, original.default);
    assert.equal(row.restart, original.restart);
    assert.doesNotMatch(row.label + row.description, /Experimental|Nucleus|\bANR\b/i);
  }
  // A row that does not apply to this PC is left out.
  assert.deepEqual(essentials(key => key !== 'virtual_display_layout').map(row => row.key),
    MAIN_KEYS.filter(key => key !== 'virtual_display_layout'));
});

test('main settings are safe in every option: nothing Experimental in Essentials', () => {
  for (const key of MAIN_KEYS) {
    const setting = onHome(settings.get(key), settings.get(key).default);
    const options = setting.control.kind === 'select' ? setting.control.options.map(option => option.label) : [];
    assert.doesNotMatch([setting.label, setting.description, ...options].join(' '), /Experimental/, key);
  }
});

test('the monitor layout reads as an outcome and never rewrites another layout', () => {
  const layout = settings.get('virtual_display_layout');
  const plain = onHome(layout, 'exclusive');
  assert.equal(plain.key, 'virtual_display_layout');
  assert.equal(plain.label, 'Monitors while streaming');
  assert.deepEqual(plain.control.options.map(option => [option.value, option.label]), [['exclusive', 'Turn off'], ['extended', 'Stay on']]);
  // A layout chosen under Picture stays a choice under its own name.
  const isolated = onHome(layout, 'extended_isolated');
  assert.deepEqual(isolated.control.options.map(option => option.value), ['exclusive', 'extended', 'extended_isolated']);
  assert.match(isolated.control.options[2].label, /^Stay on: Isolate/);
  // Every value Essentials offers is one the host reads.
  for (const option of isolated.control.options) assert.ok(layout.control.options.some(item => item.value === option.value));
  assert.equal(layout.default, 'exclusive');
});

test('Essentials offers the resolution choices that need no other field, and names a stored fixed one', async () => {
  const resolution = settings.get('dd_resolution_option');
  const plain = onHome(resolution, 'auto', {});
  assert.equal(plain.label, 'Stream resolution');
  assert.deepEqual(plain.control.options.map(option => [option.value, option.label]), [
    ['auto', 'Match device'],
    ['disabled', 'Keep current'],
  ]);
  // A stored fixed resolution shows what it is; the home cannot create an empty one.
  const manual = onHome(resolution, 'manual', { dd_manual_resolution: '2560x1440' });
  assert.deepEqual(manual.control.options.at(-1), { value: 'manual', label: 'Fixed: 2560 × 1440' });
  const unnamed = onHome(resolution, 'manual', {});
  assert.deepEqual(unnamed.control.options.at(-1), { value: 'manual', label: 'Fixed resolution (set under Picture)' });
  // Every value Essentials offers is one the host reads.
  for (const option of manual.control.options) assert.ok(resolution.control.options.some(item => item.value === option.value));
  assert.equal(onHome(resolution, 'something-else', {}).control.options.length, 2);
  // The group that holds the field is a real Picture group, so a link to it opens it.
  assert.equal(groupAnchor('Resolution and refresh rate'), 'resolution-and-refresh-rate');
  const group = schema.settings.find(setting => setting.group === 'Resolution and refresh rate');
  assert.equal(settingsGroup(group.category), 'picture');
});

test('the stream preset reads as a trade-off in Essentials, with plain outcomes', async () => {
  const preset = onHome(settings.get('stream_preset'), 'balanced');
  assert.deepEqual(preset.control.options.map(option => option.label), ['Lowest latency', 'Balanced (recommended)', 'Reference quality', 'Workstation']);
  assert.equal(presetOutcome('balanced'), 'Default balance of low latency and crisp picture quality.');
  assert.equal(presetOutcome('lowest_latency'), 'Prioritizes lowest encoding delay at the cost of some picture quality.');
  assert.equal(presetOutcome('reference'),
    'Keeps the picture sharper while a stream recovers from lost data. Needs a fast, stable network.');
  assert.equal(presetOutcome('workstation'),
    'For desktop work: steady, crisp text instead of limits tuned for games.');
  // A preset added to the shared table without its own sentence fails here
  // instead of being labelled as Balanced in Essentials.
  for (const entry of presets) assert.ok(presetOutcome(entry.id), entry.id);
  for (const entry of presets) {
    assert.equal(conciseDefault(preset, entry.id).description, presetOutcome(entry.id));
  }
});

test('Essentials says what Default virtual display does on this PC', async () => {
  const mode = settings.get('virtual_display_mode');
  const able = onHome(mode, '', { [VIRTUAL_DISPLAY_OS]: true }, { capable: true, ready: true });
  assert.match(able.description, /virtual screen matching each device/);
  assert.equal(able.control.options[0].label, 'Automatic (per device)');
  // A device or app can still choose its own mode.
  assert.match(able.description, /Per-device and per-app choices override this/);
  // A host that does not say counts as able, as its own virtual display gate does.
  assert.match(onHome(mode, '', {}).description, /virtual screen matching each device/);
  const pre23h2 = onHome(mode, '', { [VIRTUAL_DISPLAY_OS]: false });
  assert.match(pre23h2.description, /cannot run Rubylight’s virtual display driver/);
  assert.equal(pre23h2.control.options[0].label, 'Automatic (physical monitor)');
  // The driver decides too: installed but not ready, and missing, promise no screen.
  assert.match(onHome(mode, '', {}, { capable: true, ready: false }).description, /once the driver is ready/);
  assert.match(onHome(mode, '', {}, { capable: false, ready: false }).description, /is not available on this PC/);
  // A chosen mode keeps the setting's own words.
  const chosen = onHome(mode, 'shared', { [VIRTUAL_DISPLAY_OS]: true });
  assert.equal(chosen.description, mode.description);
  assert.equal(chosen.control.options[0].label, 'Automatic (per device)');
  // Essentials gives the transform the driver the host reported, not only the OS gate.
  const page = await source('pages/Settings.svelte');
  assert.match(page, /essentialSettings\([\s\S]*?session\.metadata\?\.virtual_display,/);
});

test('the settings search lists every match in the page and says how many', async () => {
  const results = await source('components/settings/SettingsResults.svelte');
  assert.match(results, /<p class="muted" role="status">/);
  assert.match(results, /\{resultCount\} \{resultCount === 1 \? 'setting' : 'settings'\}/);
  // Every row of every tab is drawn: nothing is cut off behind a count.
  assert.match(results, /\{#each result\.settings as setting \(setting\)\}\s*\{@render row\(setting, !isVisible\(setting\)\)\}/);
  assert.doesNotMatch(results, /\.slice\(/);
});

test('every schema key is reachable from search, and opens its own category', () => {
  for (const setting of schema.settings) {
    const found = searchSettings(schema.settings, categoriesOf, setting.key);
    assert.ok(found.includes(setting), `${setting.key} is found by its key`);
    const byLabel = searchSettings(schema.settings, categoriesOf, setting.label);
    assert.ok(byLabel.includes(setting), `${setting.key} is found by its label`);
    assert.ok(categoriesOf(setting).some(category => category.id === settingsGroup(setting.category)), setting.key);
  }
  assert.deepEqual(searchSettings(schema.settings, categoriesOf, '   '), []);
});

test('always-on and diagnostic lists are retired and Debug switches is empty', () => {
  assert.deepEqual([...ALWAYS_ON], []);
  assert.deepEqual([...DIAGNOSTICS], []);
  const debug = schema.settings.filter(setting => setting.group === DEBUG_GROUP).map(setting => setting.key);
  assert.deepEqual(debug, []);
});

test('the trailing groups start collapsed, and each one exists', () => {
  assert.deepEqual([...TRAILING_GROUPS].sort(), ['AMD AMF', 'Console', 'Key remapping', 'NVIDIA NVENC', 'Ports and addresses', 'RTSS'].sort());
  // A group shows in a topic tab under the name its settings came from, once one of them is changed.
  const groups = new Set(schema.settings.map(setting => (setting.origin ? setting.origin.group : setting.group)));
  for (const group of TRAILING_GROUPS) assert.ok(groups.has(group), group);
});

test('Settings has no second Advanced fold; Essentials has wake, the categories the detail and sign-in', async () => {
  const page = await source('pages/Settings.svelte');
  assert.doesNotMatch(page, /class="advanced"/);
  assert.doesNotMatch(page, /setting\.advanced/);
  assert.match(page, /TRAILING_GROUPS\.has\(item\.name\)/);
  // Wake detail, sign-in and the update schedule live in the categories.
  for (const panel of ['UpdatesPanel', 'PowerPanel', 'SessionsPanel', 'PasswordPanel']) {
    assert.match(page, new RegExp(`<${panel}`), panel);
  }
  const help = (await source('pages/Help.svelte')) + (await source('pages/Troubleshoot.svelte'));
  for (const panel of ['UpdatesPanel', 'PowerPanel', 'SessionsPanel', 'PasswordPanel']) {
    assert.doesNotMatch(help, new RegExp(`<${panel}`), panel);
  }
  const start = await source('components/settings/Essentials.svelte');
  assert.match(start, /<WakeRow details="\/settings\/pc#\{groupAnchor\('Sleep and wake'\)\}" \/>/);
  for (const panel of ['UpdatesPanel', 'PowerPanel', 'SessionsPanel', 'PasswordPanel']) {
    assert.doesNotMatch(start, new RegExp(`<${panel}`), panel);
  }
  // Older links to the start page's parts still arrive.
  assert.match(page, /updates: 'pc#updates',\s*maintenance: 'pc#updates',/);
  assert.match(page, /security: `advanced#\$\{groupAnchor\(SECURITY\)\}`,/);
  // One page saves both views with a PATCH of the changed keys, from one save bar.
  assert.match(page, /computeChanges\(defaults, edits, stored\)/);
  const values = await source('components/settings/values.ts');
  assert.match(values, /explicit: ReadonlySet<string> = explicitSettings/);
  assert.match(values, /explicitSettings: ReadonlySet<string> = new Set\(\[\s*\.\.\.covered,/);
  assert.match(page, /api\.config\.patch\(body\)/);
  assert.equal(page.match(/<SaveBar/g).length, 1);
  const app = await source('App.svelte');
  assert.match(app, /route\.path === '\/settings' \|\| match\('\/settings\/:section'\)\) return 'Settings';/);
  for (const name of ['pages/Settings.svelte', 'pages/Help.svelte', 'pages/Troubleshoot.svelte', 'components/devices/PairPanel.svelte']) {
    assert.doesNotMatch(await source(name), /maintenance#account/, name);
  }
});

test('a default says what it does, never just "Default"', () => {
  for (const setting of schema.settings) {
    assert.doesNotMatch(describeDefault(setting).text, /^Default/, setting.key);
  }
  assert.equal(describeDefault(settings.get('amd_quality')).text, 'Speed');
  assert.equal(describeDefault(settings.get('amd_vbaq')).text, 'Off for H.264, on for HEVC and AV1');
});

test('the wake status never spins silently: a slow first check says why, and the request has a deadline', async () => {
  const panel = await source('components/maintenance/PowerPanel.svelte');
  assert.match(panel, /<LoadState error=\{loadError\} what="the wake status" slow="[^"]+half a minute\."/);
  const state = await source('components/LoadState.svelte');
  assert.match(state, /setTimeout\(\(\) => \(lingering = true\), 3000\)/);
  // An explicit space: Svelte trims one at the start of an {#if} block.
  assert.match(state, /\{#if lingering\}\{' '\}\{slow\}\{\/if\}/);
  assert.match(await source('lib/api.ts'), /status: \(refresh = false\) => get<PowerStatus>\(`[^`]*`, ACTION_TIMEOUT_MS\)/);
});

test('restart notice follows the host answer and stays latched across later live-only saves', async () => {
  // The restart notice follows the host's answer and stays latched across later live-only saves.
  assert.match(
    await source('pages/Settings.svelte'),
    /const needsRestart = result\.restart_required !== false;\r?\n\s*const restartNote = needsRestart \|\| saved \? ' Restart Rubylight for earlier changes to apply\.' : '';\r?\n\s*if \(needsRestart\) saved = true;[\s\S]*?else if \(!needsRestart\) notify\(saved \? 'Settings saved\. Restart Rubylight for earlier changes to apply\.' : 'Settings saved\.', 'ok'\);/,
  );
});

test('Capture method lists only what this PC can run, and what is chosen', async () => {
  const { offeredHere } = await server.ssrLoadModule('/src/components/settings/values.ts');
  const { schema } = await server.ssrLoadModule('/src/lib/settings-schema.ts');
  const capture = schema.settings.find((setting) => setting.key === 'capture');
  const offered = (value, metadata, linux = false) => offeredHere(capture, value, metadata, linux).control.options.map((option) => option.value);
  const all = ['auto', 'idd-push', 'ddx', 'wgc', 'amd'];
  const pc = (os, ...vendors) => ({ gpus: vendors.map((vendor) => ({ name: 'GPU', vendor })), features: { virtual_display_os: os } });
  // Windows 10 can't load the display driver; Automatic is WGC there.
  assert.deepEqual(offered('auto', pc(false, 0x1002)), ['auto', 'ddx', 'wgc', 'amd']);
  assert.deepEqual(offered('auto', pc(false, 0x10de)), ['auto', 'ddx', 'wgc']);
  assert.deepEqual(offered('auto', pc(true, 0x8086, 0x1002)), all);
  assert.deepEqual(offered('idd-push', pc(false, 0x10de)), ['auto', 'idd-push', 'ddx', 'wgc'], 'a choice stays visible');
  // A host that doesn't say, or lists no card, counts as able; Linux has its own list.
  assert.deepEqual(offered('auto', null), all);
  assert.deepEqual(offered('auto', { gpus: null, features: {} }), all);
  assert.deepEqual(offered('auto', pc(false, 0x10de), true), all);
  assert.match(await source('pages/Settings.svelte'), /setting=\{offeredHere\(setting, model\.value, session\.metadata\)\}/);
});

test('Essentials offers the monitors choice only where streams can use a virtual display, gated as the categories are', async () => {
  const { withHostGates, virtualDisplayUsed } = await server.ssrLoadModule('/src/components/settings/values.ts');
  const { VIRTUAL_DISPLAY_OS, NATIVE_ENCODERS, NVIDIA_ENHANCEMENTS } = await server.ssrLoadModule('/src/lib/settings-types.ts');
  const metadata = (os) => ({
    gpus: [{ name: 'NVIDIA GeForce RTX 4070', vendor: 0x10de }],
    features: { pyrowave: false, virtual_display: os, virtual_display_os: os, rtx_hdr: true },
  });
  const old = withHostGates({ virtual_display_mode: '' }, metadata(false));
  assert.equal(old[VIRTUAL_DISPLAY_OS], false);
  assert.deepEqual(old[NATIVE_ENCODERS], ['nvenc']);
  assert.deepEqual(old[NVIDIA_ENHANCEMENTS], ['rtx_hdr']);
  // Windows 10 or 11 before 23H2: Default and Off stream a monitor.
  assert.equal(virtualDisplayUsed(old), false);
  assert.equal(virtualDisplayUsed({ ...old, virtual_display_mode: 'disabled' }), false);
  assert.equal(virtualDisplayUsed({ ...old, virtual_display_mode: 'per_client' }), true);
  assert.equal(virtualDisplayUsed(withHostGates({ virtual_display_mode: '' }, metadata(true))), true);
  // A host that doesn't say counts as able.
  assert.equal(virtualDisplayUsed(withHostGates({ virtual_display_mode: '' }, null)), true);
  assert.equal(virtualDisplayUsed(withHostGates({ virtual_display_mode: 'disabled' }, null)), false);
  // Essentials and the categories share the page's host gates; the row hides with them, unless unsaved.
  const page = await source('pages/Settings.svelte');
  assert.match(page, /\$derived\(withHostGates\(currentValues\(described, edits, config\), session\.metadata\)\)/);
  assert.match(page, /\(key\) => key !== 'virtual_display_layout' \|\| virtualDisplayUsed\(values\) \|\| pending\.has\(key\),/);
});

test('pages call the library by its navigation name, Games', async () => {
  for (const name of ['pages/Stream.svelte', 'pages/Overview.svelte', 'pages/Library.svelte', 'App.svelte']) {
    assert.doesNotMatch(await source(name), /Games &(amp;)? apps/, name);
  }
});
