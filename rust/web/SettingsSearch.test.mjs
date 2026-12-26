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
  assert.equal(questions.length, 62);
  const missed = [];
  for (const { ask, console: wanted } of questions) {
    if (!wanted) continue;
    for (const key of wanted) assert.ok(settings.has(key), `${ask}: ${key}`);
    const first = listed(ask).slice(0, 3);
    if (!first.some(key => wanted.includes(key))) missed.push(`${ask}: ${first}`);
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

test('every search word belongs to a setting the console shows', () => {
  for (const key of Object.keys(SEARCH_WORDS)) assert.ok(settings.has(key), key);
});

test('explicit defaults save and can be reset when their presence changes the stream', async () => {
  const { computeChanges, currentValues } = await server.ssrLoadModule('/src/components/settings/values.ts');
  const { buildRowModel } = await server.ssrLoadModule('/src/components/settings/settings-page.ts');
  for (const key of ['fec_percentage', 'dd_config_revert_delay', 'amd_rc', 'amd_enforce_hrd', 'nvenc_preset']) {
    const setting = settings.get(key);
    const chosen = { [key]: setting.default };
    assert.deepEqual(computeChanges(settings, chosen, {}), chosen, key);
    assert.deepEqual(computeChanges(settings, chosen, chosen), {}, key);
    assert.equal(buildRowModel(setting, settings, {}, chosen, {}, {}, {}, {}).differs, true, key);
    assert.deepEqual(computeChanges(settings, { [key]: null }, chosen), { [key]: null }, key);
  }
  const key = 'pyrowave_critical_fec_percentage';
  const stored = { fec_percentage: 35, [key]: 20 };
  const setting = settings.get(key);
  assert.equal(buildRowModel(setting, settings, {}, stored, {}, {}, {}, {}).differs, true);
  for (const [edits, config, expected] of [[{}, stored, 20], [{ [key]: null }, stored, 35], [{ fec_percentage: 10 }, {}, 10]]) {
    const values = currentValues(schema.settings, edits, config);
    assert.equal(values[key], expected);
    assert.equal(setting.visibleWhen(values), expected === 20);
  }
});
