import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { render } = await server.ssrLoadModule('svelte/server');
const AppEditor = (await server.ssrLoadModule('/src/components/library/AppEditor.svelte')).default;
const noop = async () => {};
const editor = (extra) =>
  render(AppEditor, {
    props: {
      app: { name: 'Portal 2', cmd: '', 'working-dir': '', 'prep-cmd': [], uuid: 'a', ...extra },
      position: null,
      status: null,
      onsaved: noop,
      onmove: noop,
      ondeleted: () => {},
      onstatus: () => {},
    },
  }).body;
const source = readFileSync(new URL('./src/components/library/AppEditor.svelte', import.meta.url), 'utf8');
const hint = /Started by ([\w. ]+)\. A command of your own replaces that\./;

test('a launcher\u2019s game says which launcher starts it, where the command is', () => {
  const epic = { 'launcher-source': 'epic', 'launcher-id': 'ns:item:Fortnite', 'synced-by': 'launcher', 'launcher-managed': 'auto' };
  assert.equal(editor(epic).match(hint)?.[1], 'Epic Games');
  assert.equal(editor({ 'launcher-source': 'battlenet', 'launcher-id': 'pro' }).match(hint)?.[1], 'Battle.net');
  assert.equal(editor({ 'synced-by': 'steam', 'steam-managed': 'auto', 'steam-id': '620' }).match(hint)?.[1], 'Steam');
  assert.equal(editor({ 'synced-by': 'playnite', 'playnite-id': 'aa' }).match(hint)?.[1], 'Playnite');
  // A game folder's program and the user's own programs start themselves.
  for (const app of [{ 'launcher-source': 'local', 'launcher-id': 'd:/games/hades', cmd: 'D:/Games/Hades/Hades.exe' }, { cmd: 'notepad.exe' }]) {
    const html = editor(app);
    assert.doesNotMatch(html, hint);
    assert.match(html, /Browse for a program, or leave this empty to stream the Desktop\./);
  }
});

test('saving a synced app has no banner but explains the hand-over; a failed save stays until dismissed', () => {
  for (const app of [{ 'synced-by': 'steam', 'steam-managed': 'auto' }, { 'synced-by': 'launcher', 'launcher-source': 'ubisoft', 'launcher-id': '1' }]) {
    assert.doesNotMatch(editor(app), /Saving keeps this game|will no longer rename or remove it/);
  }
  // Saving a synced game ends future sync renames/removals for it, so the save says so in one info notice.
  assert.match(source, /notify\(`Saved \$\{record\.name\.trim\(\)\}\. The \$\{handedOver\} sync keeps it as you saved it\.`, 'info'\);/);
  assert.match(source, /failed\('Saving the app failed', error, 'danger'\);/);
  assert.match(source, /const startedBy = \$derived\(launcher && launcher !== 'local' && launcher !== 'rom' \? launcherName : ''\);/);
});

test('before the host answers, background games explain both ways and link to the choice', () => {
  const page = editor({});
  assert.match(page, /Stream in the background[\s\S]*Second desktop gives a game a Windows session of its own/);
  assert.match(page, /Co-op helper runs the games it supports, also on Windows Home/);
  assert.match(page, /<a href="\/settings\/games\?setting=background_mode"[^>]*>Background game mode<\/a>(?:<!--.*?-->)* decides how/);
});

test('the editor links to Settings \u203a Games for the global defaults', () => {
  assert.match(editor({}), /<a href="\/settings\/games#app-behavior"[^>]*>Settings \u203a Games<\/a>/);
  assert.doesNotMatch(source, /Games & automation|Settings \u2192/);
});

test('the save bar shows only while a change waits; launching and deleting sit in the page', () => {
  // A saved game with nothing edited: no bar to float over the page.
  const clean = editor({});
  assert.doesNotMatch(clean, /<footer class="bar/);
  assert.doesNotMatch(clean, />Save<|>Discard</);
  // Launch is on the game's stage; deleting stays at the end of the page, away from it.
  assert.match(clean, /<header[\s\S]*Launch on PC[\s\S]*<\/header>/);
  assert.match(clean, /<div class="game-actions[^"]*">[\s\S]*Delete[\s\S]*<\/div>/);
  assert.equal(clean.match(/Launch on PC/g).length, 1);
  assert.doesNotMatch(clean.slice(clean.indexOf('class="game-actions')), /Launch on PC/);
  // A new app has nothing to launch or delete, and keeps Save in place.
  const fresh = editor({ uuid: '' });
  assert.match(fresh, /<footer class="bar[^"]*"/);
  assert.doesNotMatch(fresh, /game-actions|Launch on PC/);
  assert.match(source, /\{#if draft\.changed \|\| isNew\}\s*<footer class="bar" class:dirty=\{draft\.changed\}>/);
  // Only the bar with a change floats.
  assert.match(source, /\.bar\.dirty \{\s*position: sticky;/);
  assert.doesNotMatch(source.match(/\n  \.bar \{[^}]*\}/)[0], /sticky/);
  assert.doesNotMatch(source.match(/<footer class="bar"[\s\S]*?<\/footer>/)[0], /Launch on PC|Delete|Quit game|Close app/);
  // A running game asks before it is quit, and nothing else starts over another one.
  assert.match(source, /if \(!\(await confirmClose\(running\)\)\) return;/);
  assert.match(source, /disabled=\{running !== '' \|\| busy !== ''\}/);
});

test('a brand-new app form guides gently instead of showing a red error alert before input', () => {
  const fresh = editor({ uuid: '', name: '' });
  assert.match(fresh, /Enter a name to save\./);
  assert.doesNotMatch(fresh, /1 problem/);
  assert.doesNotMatch(fresh, /role="alert"/);
});

test('a pair takes only distinct local game files and always shows both windows', async () => {
  const { AppDraft, blankGamePair } = await server.ssrLoadModule('/src/components/library/draft.svelte.ts');
  const { resetGameOverrides } = await server.ssrLoadModule('/src/components/library/game-overrides.ts');
  const draft = new AppDraft(blankGamePair());
  assert.equal(draft.changed, false);
  draft.app.name = 'Game night';
  const pair = draft.app['split-games'];
  pair.first = 'C:\\Game One\\one.exe';
  for (const bad of ['', 'two.exe', '\\\\server\\two.exe', 'C:\\..\\two.exe', 'C:\\link.lnk', '"C:\\two.exe"', 'C:\\two.exe --play', pair.first.toLowerCase()]) {
    pair.second = bad;
    assert.ok(draft.invalid && draft.pairErrors.second, bad);
    assert.deepEqual(draft.problems, [draft.pairErrors.second]);
  }
  pair.second = 'D:\\Two.EXE';
  assert.equal(draft.invalid, false);
  resetGameOverrides(draft.app);
  const record = draft.record();
  assert.equal(record['capture-window'], 'display');
  const html = editor(record);
  assert.match(html, /Left game[\s\S]*Right game/);
  assert.match(html, /full desktop[\s\S]*Separate players/);
  assert.doesNotMatch(html, /rubylight:split-games|Program or command|More launch options|Run as administrator|Stream in the background|What to stream/);
  assert.doesNotMatch(html, /lossless scaling|frame generation/i);
  assert.match(editor({}), /Frame generation[\s\S]*Legacy frame generation capture fix[\s\S]*Lossless Scaling/);
  draft.reset(draft.saved);
  assert.equal(draft.app['split-games'].first, '');
});

test('the game header truthfully names local PC launch and organizes stream vs advanced settings', () => {
  const saved = editor({});
  assert.match(saved, /title="Starts on this PC \(does not start a stream\)"[^>]*>[\s\S]*?Launch on PC/);
  assert.doesNotMatch(saved, /Start on PC|Start stream/);
  assert.match(saved, /Stream &amp; display/);
  assert.match(saved, /Commands &amp; advanced/);
  // All key collapsible panels remain directly reachable.
  for (const title of ['Display', 'Video and input', 'Sound and couch menu', 'Per device', 'Behavior', 'Preparation commands', 'Stream menu commands', 'Graphics driver', 'Managed game files', 'Game settings per device', 'Lossless Scaling']) {
    assert.ok(saved.includes(title), title);
  }
  // No custom cover hides the disabled Remove cover action.
  assert.doesNotMatch(saved, /Remove cover/);
});

test('a save of an outdated editor asks before it undoes what somebody else saved', async (t) => {
  const { saveApp } = await server.ssrLoadModule('/src/components/library/app.ts');
  const { AppDraft } = await server.ssrLoadModule('/src/components/library/draft.svelte.ts');
  const { dialog } = await server.ssrLoadModule('/src/lib/feedback.svelte.ts');
  const real = globalThis.fetch;
  t.after(() => { globalThis.fetch = real; });
  const sent = [];
  let refusal = null;
  const json = (status, body) => new Response(JSON.stringify(body), { status });
  globalThis.fetch = async (path, options) => {
    if (path !== '/api/apps') return json(200, { csrf_token: 'x' });
    const body = JSON.parse(options.body);
    sent.push(body);
    if (refusal && body['expected-revision'] === 'r2') {
      return json(409, { status: false, error: `This game was ${refusal} elsewhere after you opened it.`, reason: refusal });
    }
    return json(200, { status: true, uuid: 'a', revision: 'r2' });
  };
  const asked = async () => {
    while (!dialog.current) await new Promise((resolve) => setTimeout(resolve, 0));
    return dialog.current;
  };
  let fetched = 0;
  const newer = async () => { fetched += 1; return 'r3'; };

  // Nobody else: saved as opened, and the next save starts from the answer.
  const draft = new AppDraft({ name: 'Portal 2', cmd: '', 'working-dir': '', 'prep-cmd': [], uuid: 'a', revision: 'r1' });
  draft.app.cmd = 'new.exe';
  const saved = await saveApp(draft.record(), newer);
  assert.equal(sent.at(-1)['expected-revision'], 'r1');
  draft.markSaved({ ...draft.record(), revision: saved.revision });
  assert.equal(draft.changed, false);
  assert.equal(draft.record().revision, 'r2');

  // Changed elsewhere: Cancel sends nothing more, and the newer version is there for Discard.
  refusal = 'changed';
  let count = sent.length;
  let saving = saveApp(draft.record(), newer);
  let question = await asked();
  assert.match(question.message, /changed elsewhere .*undoes that change/);
  assert.equal(fetched, 1);
  question.resolve(false);
  assert.equal(await saving, null);
  assert.equal(sent.length, count + 1);
  // Replace it: replace only the version fetched before the question.
  saving = saveApp(draft.record(), newer);
  (await asked()).resolve(true);
  assert.equal((await saving).revision, 'r2');
  assert.equal(sent.at(-1)['expected-revision'], 'r3');
  assert.equal(sent.at(-1).cmd, 'new.exe');

  // Deleted elsewhere: it comes back only when asked for, and the page stays with the edits.
  refusal = 'deleted';
  fetched = 0;
  count = sent.length;
  saving = saveApp(draft.record(), newer);
  question = await asked();
  assert.match(question.title, /Add Portal 2 again\?/);
  question.resolve(false);
  assert.equal(await saving, null);
  assert.equal(sent.length, count + 1);
  assert.equal(fetched, 0);
  saving = saveApp(draft.record(), newer);
  (await asked()).resolve(true);
  await saving;
  assert.equal(sent.at(-1)['expected-revision'], 'absent');
  // Discard after a conflict goes to the newer version, not to the one this form was opened with.
  assert.match(source, /draft\.reset\(outdated && app \? app : draft\.saved\);/);
});
