// The settings search: the rule shared with Nightjar, and the questions every app answers.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

const server = await createTestServer();
const { schema, categoriesOf, settingGroups } = await server.ssrLoadModule('/src/lib/settings-schema.ts');
const { buildSearchResults } = await server.ssrLoadModule('/src/components/settings/settings-page.ts');
const { foundAs, searchSettings, searchWords, settingRank } = await server.ssrLoadModule('/src/components/settings/search.ts');
const { SEARCH_WORDS } = await server.ssrLoadModule('/src/lib/schema/search.gen.ts');
const settings = new Map(schema.settings.map(setting => [setting.key, setting]));
const rank = (typed, key) => settingRank(settings.get(key), categoriesOf(settings.get(key)), searchWords(typed));
const also = (typed, key) => foundAs(settings.get(key), categoriesOf(settings.get(key)), searchWords(typed));

/** The setting keys the results page lists, top to bottom. */
const listed = typed =>
  buildSearchResults(settingGroups, schema.settings, [], searchWords(typed), () => true, setting => setting)
    .flatMap(result => result.settings.map(setting => setting.key));

test('the shared questions are answered among the first three', async () => {
  const file = new URL('../../client/protocol/policy/search-questions.json', import.meta.url);
  const questions = JSON.parse(await readFile(file, 'utf8'));
  assert.ok(questions.length > 0);
  assert.equal(new Set(questions.map(q => q.ask)).size, questions.length);
  // Folded host keys whose replacement owns the same search question until search-questions.json updates in client/.
  const foldedHost = { motion_as_ds4: 'auto_dualsense_features' };
  const missed = [];
  for (const { ask, console: wanted } of questions) {
    if (!wanted) continue;
    const expected = wanted.map(key => foldedHost[key] ?? key);
    for (const key of expected) assert.ok(settings.has(key), `${ask}: ${key}`);
    const first = listed(ask).slice(0, 3);
    if (!first.some(key => expected.includes(key))) missed.push(`${ask}: ${first}`);
  }
  assert.deepEqual(missed, []);
});

test('names come before what people say, then the text', () => {
  assert.equal(rank('Frame pacing', 'frame_pacing'), 0);
  assert.equal(rank('frame_pacing', 'frame_pacing'), 0);
  assert.equal(rank('judder', 'frame_pacing'), 0);
  assert.equal(rank('pacing', 'frame_pacing'), 1);
  assert.equal(rank('pacing lag', 'frame_pacing'), 2);
  assert.equal(rank('how to turn off V-Sync', 'frame_pacing'), 2);
  assert.equal(rank('teleport', 'frame_pacing'), undefined);
  const ranks = searchSettings(schema.settings, categoriesOf, 'hdr').map(({ key }) => rank('hdr', key));
  assert.ok(ranks.length > 5);
  assert.deepEqual(ranks, [...ranks].sort());
});

test('a phrase is named only where our own texts lack the word', () => {
  assert.equal(also('dummy plug', 'virtual_display_mode'), 'dummy plug');
  assert.equal(also('virtual display', 'virtual_display_mode'), undefined);
});

test('every search word belongs to a setting the console shows, on Linux for its own', async () => {
  const { linuxOnly, linuxSettings } = await server.ssrLoadModule('/src/lib/schema/linux.ts');
  const { settings: video } = await server.ssrLoadModule('/src/lib/schema/video.ts');
  const { settings: library } = await server.ssrLoadModule('/src/lib/schema/library.ts');
  const linux = new Set(linuxSettings([...video, ...library]).map((setting) => setting.key));
  for (const key of Object.keys(SEARCH_WORDS)) assert.ok(linuxOnly(key) ? linux.has(key) : settings.has(key), key);
});

test('explicit defaults save and can be reset when their presence changes the stream', async () => {
  const { computeChanges, currentValues, explicitSettings, foldStatus } = await server.ssrLoadModule('/src/components/settings/values.ts');
  const { buildRowModel, customizedReviewKeys } = await server.ssrLoadModule('/src/components/settings/settings-page.ts');
  for (const key of ['fec_percentage', 'dd_config_revert_delay', 'amd_rc', 'nvenc_preset']) {
    assert.ok(explicitSettings.has(key), key);
  }
  // Automatic is its default, and an older host refuses to read the word.
  assert.ok(!explicitSettings.has('amd_enforce_hrd'));
  assert.deepEqual(computeChanges(settings, { amd_enforce_hrd: 'auto' }, {}), {});
  for (const key of explicitSettings) {
    const setting = settings.get(key);
    const chosen = { [key]: setting.default };
    assert.deepEqual(computeChanges(settings, chosen, {}), chosen, key);
    assert.deepEqual(computeChanges(settings, chosen, chosen), {}, key);
    assert.equal(buildRowModel(setting, settings, {}, chosen, {}, {}, {}, {}).differs, true, key);
    assert.deepEqual(customizedReviewKeys(schema.settings, {}, chosen, new Set(), []), [key], key);
    assert.equal(foldStatus([setting], {}, chosen, new Set()).customized, 1, key);
    const reset = { [key]: null };
    assert.equal(foldStatus([setting], reset, chosen, new Set([key])).customized, 0, key);
    assert.deepEqual(customizedReviewKeys(schema.settings, reset, chosen, new Set([key]), []), [key], key);
    assert.deepEqual(computeChanges(settings, { [key]: null }, chosen), { [key]: null }, key);
  }
});

test('inactive audio_haptics_strength traces back to controller and vibration when Host audio-to-haptics is itself inactive', async () => {
  const { inactiveSetting } = await server.ssrLoadModule('/src/components/settings/settings-page.ts');
  const strength = settings.get('audio_haptics_strength');
  const toggle = settings.get('audio_haptics');
  assert.equal(
    inactiveSetting(strength, settings, { audio_haptics: false }).inactiveHint,
    strength.inactiveHint,
  );
  assert.equal(
    inactiveSetting(strength, settings, { forward_rumble: false }).inactiveHint,
    toggle.inactiveHint,
  );
  assert.equal(
    inactiveSetting(strength, settings, { controller: 'disabled' }).inactiveHint,
    toggle.inactiveHint,
  );
});
