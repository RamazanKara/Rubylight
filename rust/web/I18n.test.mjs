import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { createTestServer } from './test-server.mjs';
import { hostTexts, sentences } from './i18n/host.mjs';
import { LANGUAGES, flaws, pluralForms, readLocale, textId } from './i18n/locale.mjs';
import { languageFile } from './i18n/plugin.mjs';
import { everything, untranslated } from './i18n/texts.mjs';
import { transform } from './i18n/transform.mjs';

const server = await createTestServer();
const { render } = await server.ssrLoadModule('svelte/server');
const i18n = await server.ssrLoadModule('/src/lib/i18n.ts');

/** The keys a source gives, and its code after the build step. */
const step = (source, file = 'pages/Sample.svelte') => {
  const { code, messages } = transform(source, { file, runtime: './i18n' });
  return { code, keys: messages.map(({ key }) => key) };
};
const say = (english, translation) => ({ texts: { [textId(english)]: translation }, host: [] });
const inEnglish = () => i18n.useLanguage('en', null);

// Scan the source tree once, and only when a test needs the full catalogue.
let catalogue;
const allTexts = () => (catalogue ??= everything().all);

test('a sentence is one text, with names for its values and tags for its elements', () => {
  assert.deepEqual(step('<p>Loading {what}…</p>').keys, ['Loading {what}…']);
  assert.deepEqual(step('<p>Add them in <a href="/settings">Settings, Network</a>.</p>').keys, ['Add them in <a>Settings, Network</a>.']);
  assert.deepEqual(step('<p>Ends in <b class="num">{left}</b>. Works once.</p>').keys, ['Ends in <left/>. Works once.']);
  assert.deepEqual(step('<button title="Remove {device.name}">x</button>').keys, ['Remove {name}']);
  assert.deepEqual(step("export const at = (stream) => `Playing on ${stream.device}`;", 'lib/sample.ts').keys, ['Playing on {device}']);
});

test('a non-breaking space stays in its text', () => {
  assert.deepEqual(step('export const size = (n) => `${n}\\u00a0MB of\\nmemory`;', 'lib/sample.ts').keys, ['{n}\u00a0MB of memory']);
  assert.deepEqual(step('<p>Uses {n}&nbsp;MB of\n    memory.</p>').keys, ['Uses {n}\u00a0MB of memory.']);
});

test('spaces inside an element are dropped as Svelte drops them', () => {
  assert.match(step('<button>Turn on<span class="visually-hidden"> wake from a device</span></button>').code, /\{__p\.text\.trimStart\(\)\}/);
  assert.match(step('<button>Copy<span>{" "}visible lines</span></button>').code, /\{__p\.text\}/);
});

test('a count and its noun are one text with a singular and a plural', () => {
  const plural = '{games} game added. || {games} games added.';
  assert.deepEqual(step("<p>{games.length} {games.length === 1 ? 'game' : 'games'} added.</p>").keys, [plural]);
  assert.deepEqual(step("export const say = (games) => `${games} ${games !== 1 ? 'games' : 'game'} added.`;", 'lib/sample.ts').keys, [plural]);
  // Standing alone in its element, too; more words for more people are no plural.
  assert.deepEqual(step("<b>{n} {n === 1 ? 'game' : 'games'}</b>").keys, ['{n} game || {n} games']);
  assert.deepEqual(step("export const say = (n) => `${n} s left${n > 1 ? `, ${n} more waiting` : '.'}`;", 'lib/sample.ts').keys, ['{n} s left, {n} more waiting', '{n} s left.']);
  // A choice that is no count gives whole sentences, never halves.
  assert.deepEqual(step("export const say = (on) => `The mouse is ${on ? 'locked' : 'free'} now`;", 'lib/sample.ts').keys, ['The mouse is locked now', 'The mouse is free now']);
});

test('the ids a switch is described by are no text', () => {
  assert.deepEqual(step('<Switch label="Games in the background" describedby="{uid}-games-hint {uid}-games-limits" />').keys, ['Games in the background']);
});

test('a unit is a text however short, and a comparison with it follows', () => {
  assert.deepEqual(step("export const a = { unit: 's' }; export const b = (metric) => metric.unit === 'GiB';", 'lib/sample.ts').keys, ['s']);
  assert.match(step("export const b = (metric) => metric.unit === 'GiB';", 'lib/sample.ts').code, /=== __t\("GiB"\)/);
  assert.deepEqual(step('<NumberField unit="s" />').keys, ['s']);
});

test('defaults of properties, small words and the shared tables are texts too', () => {
  assert.deepEqual(step("<script lang=\"ts\">let { empty = 'Use the host setting' } = $props();</script><p>{empty}</p>").keys, ['Use the host setting']);
  for (const key of ['yesterday', 'Lowest latency', 'Competitive']) assert.ok(allTexts().has(key), key);
});

test('names, identifiers, paths and what a person typed are no texts', () => {
  assert.deepEqual(step('<h2>{game.name}</h2><code>Rubylight MCP</code>').keys, []);
  assert.deepEqual(step("export const a = [event.key === 'Enter', state === 'RUNNING', 'C:\\\\Games', 'calc(100% - 2px)', '/api/apps', new Set(['idle'])];", 'lib/sample.ts').keys, []);
  // A key goes to the PC by its code; only the button's own word is a text.
  const typed = step("<button onclick={() => queue.key('Enter')}>Enter</button>", 'play/PlayTypeText.svelte');
  assert.deepEqual(typed.keys, ['Enter']);
  assert.match(typed.code, /queue\.key\('Enter'\)\}>\{__t\("Enter"\)\}</);
  // The page loader's names must stay as they are in every language.
  const app = transform(readFileSync(new URL('./src/App.svelte', import.meta.url), 'utf8'), { file: 'App.svelte', runtime: './lib/i18n' });
  assert.match(app.code, /return 'Settings';/);
  assert.match(app.code, /return 'Overview';/);
  // The words on the screen pad's buttons are names; "View" is a command elsewhere.
  assert.deepEqual(step("<script>const MIDDLE = [{ button: 8, name: 'View' }, { button: 16, name: 'Guide' }, { button: 9, name: 'Menu' }];</script>", 'play/PlayScreenPad.svelte').keys, []);
});

test('a word before a name, a button and a snippet stay inside their sentence', () => {
  assert.deepEqual(step("<p>{paused ? 'Paused on' : 'Playing on'} <strong>{device}</strong></p>").keys, ['Paused on <device/>', 'Playing on <device/>']);
  assert.deepEqual(step('<p>Learned. <button onclick={clear}>Clear</button> it to follow the host.</p>').keys, ['Learned. <button>Clear</button> it to follow the host.']);
  assert.deepEqual(step('{#snippet mode()}<b>x</b>{/snippet}<p>Choose it in {@render mode()} and save.</p>').keys, ['Choose it in <mode/> and save.']);
});

test("a setup error reaches its field in every language", async () => {
  const { parseServerSetupErrors } = await server.ssrLoadModule('/src/lib/workstations.ts');
  const draft = { applications: [], shared_folders: [] };
  i18n.useLanguage('de', say('The port is taken.', 'Der Anschluss ist belegt.'));
  try {
    assert.equal(parseServerSetupErrors(i18n.hostText('The port is taken.'), draft).port, 'Der Anschluss ist belegt.');
  } finally {
    inEnglish();
  }
});

test('a comparison follows the translation of its text', () => {
  const { code } = step("export const wide = (item) => item.name === 'Sleep and wake';", 'lib/sample.ts');
  assert.match(code, /item\.name === __t\("Sleep and wake"\)/);
});

test('a kind and a state with the same word are two texts, and seconds are a text', () => {
  const source = readFileSync(new URL('./src/components/dvr/dvr-view.ts', import.meta.url), 'utf8');
  const keys = transform(source, { file: 'components/dvr/dvr-view.ts', runtime: './i18n' }).messages.map(({ key }) => key);
  assert.ok(['Recording', 'Recording##kind', '{seconds} s'].every((key) => keys.includes(key)), keys.join('\n'));
  assert.doesNotMatch(step('export const time = (n) => { return `${n}s`; };', 'lib/sample.ts').code, /__t/);
});

test('a share gets the decimal sign, a drawing does not', () => {
  assert.match(step('export const loss = (value) => { return `${value.toFixed(2)}%`; };', 'lib/sample.ts').code, /__dec\(value\.toFixed\(2\)\)\}%/);
  assert.doesNotMatch(step('export const point = (x, y) => { return `${x.toFixed(1)},${y.toFixed(1)}`; };', 'lib/sample.ts').code, /__dec/);
});

test('without a language file everything is the English that was written', () => {
  inEnglish();
  assert.equal(i18n.t('Loading {what}…', { what: 'games' }), 'Loading games…');
  assert.equal(i18n.tn(true, 1, '{n} game || {n} games', { n: 1 }), '1 game');
  assert.equal(i18n.tn(false, 0, '{n} game || {n} games', { n: 0 }), '0 games');
  assert.equal(i18n.t('Open##verb'), 'Open');
  assert.equal(i18n.dec('59.94'), '59.94');
  assert.equal(i18n.locale(), undefined);
  assert.equal(i18n.hostText('The PC is full.'), 'The PC is full.');
});

test('a language file is used text by text, and what it lacks stays English', () => {
  i18n.useLanguage('de', say('Loading {what}…', '{what} werden geladen…'));
  try {
    assert.equal(i18n.t('Loading {what}…', { what: 'Spiele' }), 'Spiele werden geladen…');
    assert.equal(i18n.t('Not translated yet {what}', { what: 'x' }), 'Not translated yet x');
    assert.equal(i18n.dec('59.94'), '59,94');
    // A value never opens a placeholder of its own.
    assert.equal(i18n.t('Loading {what}…', { what: '{what}' }), '{what} werden geladen…');
  } finally {
    inEnglish();
  }
});

test('a percentage stands as the language writes it', () => {
  inEnglish();
  assert.equal(i18n.percent('0.04'), '0.04%');
  try {
    for (const [language, text] of [['de', '0,04\u00a0%'], ['fr', '0,04\u00a0%'], ['es', '0,04\u00a0%'], ['tr', '%0,04'], ['ru', '0,04%'], ['ja', '0.04%']]) {
      i18n.useLanguage(language, say('x', 'x'));
      assert.equal(i18n.percent('0.04'), text, language);
    }
  } finally {
    inEnglish();
  }
});

test('names in one sentence are joined as the language does it', async () => {
  const { extraGrantSummary } = await server.ssrLoadModule('/src/lib/workstations.ts');
  const { COUCH_OPEN_WITH_OPTIONS } = await server.ssrLoadModule('/src/components/devices/device.ts');
  const grant = { view: true, control: true, clipboard_read: true, files_read: true };
  inEnglish();
  assert.match(extraGrantSummary(grant), /^\S.* and \S/);
  assert.ok(COUCH_OPEN_WITH_OPTIONS.some(({ label }) => label.includes(' and ')));
  try {
    for (const [language, joined] of [['de', 'A, B und C'], ['fr', 'A, B et C'], ['ja', 'A、B、C'], ['pt-BR', 'A, B e C']]) {
      i18n.useLanguage(language, say('x', 'x'));
      assert.equal(i18n.joinNames(['A', 'B', 'C']), joined);
    }
    i18n.useLanguage('de', say('x', 'x'));
    assert.match(extraGrantSummary(grant), / und /);
    assert.doesNotMatch(extraGrantSummary(grant), / and /);
  } finally {
    inEnglish();
  }
});

test('the plural form comes from the language, not from English', () => {
  i18n.useLanguage('ru', say('{n} game || {n} games', { one: '{n} игра', few: '{n} игры', many: '{n} игр', other: '{n} игры' }));
  try {
    const games = (n) => i18n.tn(n === 1, n, '{n} game || {n} games', { n });
    assert.deepEqual([1, 2, 5, 21].map(games), ['1 игра', '2 игры', '5 игр', '21 игра']);
  } finally {
    inEnglish();
  }
});

test('a count of 21 still shows the viewer count or device names in the singular form', () => {
  for (const language of ['ru', 'uk']) {
    const texts = readLocale(language);
    for (const name of ['viewers', 'viewerCount', 'names']) {
      const key = Object.keys(texts).find((key) => key.includes(' || ') && key.split(' || ')[1].includes(`{${name}}`));
      assert.ok(key, name);
      assert.ok(texts[key].one.includes(`{${name}}`), `${language}: ${key}`);
    }
  }
});

test('elements move with the sentence, and a value cannot bring its own', () => {
  assert.deepEqual(i18n.rich('In <a>Einstellungen</a> <left/> lang'), [
    { tag: '', text: 'In ' }, { tag: 'a', text: 'Einstellungen' }, { tag: '', text: ' ' }, { tag: 'left', text: '' }, { tag: '', text: ' lang' },
  ]);
  const name = i18n.t('Paired <b>{name}</b>.', { name: i18n.raw('<a>x</a>') });
  assert.deepEqual(i18n.rich(name).map(({ tag, text }) => [tag, text]), [['', 'Paired '], ['b', '<a>x</a>'], ['', '.']]);
});

test("the host's messages are found by their sentence, with their values, only in the fields that speak", () => {
  i18n.useLanguage('de', {
    texts: { [textId('The game ended.')]: 'Das Spiel ist beendet.', [textId('Control')]: 'Steuerung' },
    host: [['Saving {file} failed: {why}', '{file} wurde nicht gespeichert: {why}']],
  });
  try {
    assert.equal(i18n.hostText('Saving a.png failed: The game ended.'), 'a.png wurde nicht gespeichert: Das Spiel ist beendet.');
    const reply = { error: 'The game ended.', name: 'Control', apps: [{ title: 'Control', cmd: 'The game ended.' }], warnings: ['The game ended.'] };
    assert.deepEqual(i18n.hostWords(reply), {
      error: 'Das Spiel ist beendet.', name: 'Control', apps: [{ title: 'Control', cmd: 'The game ended.' }], warnings: ['Das Spiel ist beendet.'],
    });
    // The host compares the changes it offered with the ones it gets back.
    assert.deepEqual(i18n.hostWords({ fix: { changes: ['The game ended.'] } }), { fix: { changes: ['The game ended.'] } });
    assert.equal(i18n.sourceText('Das Spiel ist beendet.'), 'The game ended.');
  } finally {
    inEnglish();
  }
});

test('a game named like a launcher keeps its name in a translated console', async (t) => {
  const { api } = await server.ssrLoadModule('/src/lib/api.ts');
  const real = globalThis.fetch;
  t.after(() => { globalThis.fetch = real; inEnglish(); });
  const names = ['Game folders', 'ROM folders', 'Microsoft Store and Xbox'];
  i18n.useLanguage('de', { texts: Object.fromEntries(names.map((name) => [textId(name), `${name} auf Deutsch`])), host: [] });
  const listed = names.map((name) => ({ name, id: name, source: 'local' }));
  globalThis.fetch = async () => new Response(JSON.stringify({ status: true, apps: listed, games: listed, sources: listed }));
  assert.deepEqual((await api.apps.list()).apps.map((app) => app.name), names);
  const found = await api.library.discovery();
  assert.deepEqual(found.games.map((game) => game.name), names);
  // The host's own list of launchers is still translated.
  assert.deepEqual(found.sources.map((source) => source.name), names.map((name) => `${name} auf Deutsch`));
});

test('the browser decides the language until somebody chooses one', () => {
  assert.equal(i18n.browserLanguage(['de-AT', 'en']), 'de');
  assert.equal(i18n.browserLanguage(['nl', 'pt-PT']), 'pt-BR');
  assert.equal(i18n.browserLanguage(['zh-TW']), 'zh-Hant');
  assert.equal(i18n.browserLanguage(['zh-CN']), 'zh-Hans');
  assert.equal(i18n.browserLanguage(['zh-Hans-HK']), 'zh-Hans');
  assert.equal(i18n.browserLanguage(['zh-Hant-CN']), 'zh-Hant');
  assert.equal(i18n.browserLanguage(['zh-MO']), 'zh-Hant');
  assert.equal(i18n.browserLanguage(['zh-CN-u-rg-twzzzz']), 'zh-Hans');
  assert.equal(i18n.browserLanguage(['sv', 'nl']), 'en');
  assert.deepEqual(i18n.LANGUAGES.map(({ id }) => id).sort(), ['en', ...LANGUAGES].sort());
});

test('Italian frame limiter menus show translated labels and submit the host values', async () => {
  // The schema reads the language once, when loaded. Include the old translations of the IDs.
  const italian = await createTestServer();
  const { render } = await italian.ssrLoadModule('svelte/server');
  const { useLanguage } = await italian.ssrLoadModule('/src/lib/i18n.ts');
  const it = readLocale('it');
  useLanguage('it', languageFile('it', null, 'console', {
    ...it,
    'front edge sync': it['Front edge sync'],
    'back edge sync': it['Back edge sync'],
    'nvidia reflex': it['NVIDIA Reflex (NVIDIA only)'],
  }));
  const { settings } = await italian.ssrLoadModule('/src/lib/schema/display_extras.gen.ts');
  const { default: SelectControl } = await italian.ssrLoadModule('/src/components/settings/SelectControl.svelte');
  const menu = (key, value) => {
    const setting = settings.find((item) => item.key === key);
    return render(SelectControl, { props: { setting, id: key, value, onchange() {} } }).body;
  };
  assert.match(menu('frame_limiter_enable', 'always'), /value="always" selected[^>]*>Sempre/);
  const sync = menu('rtss_frame_limit_type', 'front edge sync');
  assert.match(sync, /value="front edge sync" selected[^>]*>Sincronizzazione a inizio frame/);
  assert.match(sync, /value="back edge sync">Sincronizzazione a fine frame/);
  assert.match(sync, /value="nvidia reflex">NVIDIA Reflex/);
  assert.equal(settings.find((item) => item.key === 'rtss_frame_limit_type').aliases.spellings.reflex, 'nvidia reflex');
});

test('a settings group keeps its address in every language', async () => {
  const { groupAnchor } = await server.ssrLoadModule('/src/lib/settings-schema.ts');
  assert.equal(groupAnchor('Sleep and wake'), 'sleep-and-wake');
  i18n.useLanguage('de', say('Sleep and wake', 'Ruhezustand und Aufwecken'));
  try {
    assert.equal(groupAnchor(i18n.t('Sleep and wake')), 'sleep-and-wake');
  } finally {
    inEnglish();
  }
});

test('a component shows the translation, and an untranslated one the English', async () => {
  const { default: LoadState } = await server.ssrLoadModule('/src/components/LoadState.svelte');
  const words = () => render(LoadState, { props: { loading: true, error: '', what: 'the log', onretry() {} } }).body.replace(/<!--.*?-->/g, '');
  inEnglish();
  assert.match(words(), /Loading the log…/);
  i18n.useLanguage('de', say('Loading {what}…', 'Lade {what}…'));
  try {
    assert.match(words(), /Lade the log…/);
  } finally {
    inEnglish();
  }
});

test('what the log analysis searches for is no text', () => {
  const rule = 'Rule { all: &["SubmitInput never returned to us"], any: &["The encoder stopped."], title: "The AMD encoder hung" }';
  assert.deepEqual(sentences(rule).map(({ key }) => key), ['The AMD encoder hung']);
});

test('sentences are read from Rust without comments, logs and tests', () => {
  const rust = `// "A comment is no message."
    bail!("The file {path:?} is too large: {}", size); warn!("Only the log reads this.");
    #[cfg(test)] mod tests { const A: &str = "A test is no message."; }`;
  assert.deepEqual(sentences(rust).map(({ key }) => key), ['The file {path} is too large: {value}']);
  assert.ok(hostTexts().length > 500);
});

test('the release build, made in a copied folder, finds the same sentences', () => {
  const copy = mkdtempSync(join(tmpdir(), 'rubylight-texts-'));
  try {
    copyFileSync(new URL('./i18n/host.mjs', import.meta.url), join(copy, 'host.mjs'));
    const count = (sources) => spawnSync(process.execPath, ['--input-type=module', '-e', "console.log((await import('./host.mjs')).hostTexts().length)"],
      { cwd: copy, encoding: 'utf8', env: { ...process.env, RUBYLIGHT_RUST_SOURCES: sources } });
    assert.equal(count(fileURLToPath(new URL('..', import.meta.url))).stdout.trim(), String(hostTexts().length));
    assert.notEqual(count('').status, 0, 'without the sources the build must stop, not ship English');
  } finally {
    rmSync(copy, { recursive: true, force: true });
  }
});

test('what the co-op helper, Battle.net, the tips and the graphics card check answer is found', () => {
  const said = new Set(hostTexts().map(({ key }) => key));
  for (const key of [
    "Player {value}'s game window is not open", 'This Battle.net product is not recognized. Add it manually.',
    'This tip no longer applies. Nothing was changed.', "This device's bitrate limit was changed after the tip. It stays as it is now.",
    'The check is already running.', 'This proposal is no longer open.',
  ]) assert.ok(said.has(key), key);
  // Names of games and the check's report stay as they are.
  for (const key of ['Overwatch', 'World of Warcraft', 'You stopped it.']) assert.ok(!said.has(key), key);
});

test("warnings a player can act on are found, a driver's own words are not", () => {
  const said = [...new Set(hostTexts().map(({ key }) => key))];
  for (const start of ['This game only offers HDR on a real HDR display, not on a virtual one.', 'Audio capture interrupted ({error});', "Night mode doesn't apply:", 'a DualSense, which has a touchpad', 'There is no game to watch right now.']) {
    assert.ok(said.some((key) => key.startsWith(start)), start);
  }
  assert.deepEqual(said.filter((key) => /\b(PyroWave|RTSP|WGC|FEC)\b.*\b(fell back|failed)\b/.test(key)), []);
  for (const page of ['play', 'guest']) {
    const { texts, host } = languageFile('de', [], page);
    for (const key of ['The launch was stopped before the game started.', 'Another app is running; switch to this one or stop the host session first', 'This stream cannot move here.']) {
      assert.ok(Object.hasOwn(texts, textId(key)), `${page}: why a launch in the browser was refused: ${key}`);
    }
    assert.ok(host.some(([key]) => key.startsWith('Vertical sync could not be forced on')), `${page}: a warning of the launch`);
  }
});

test('warnings name settings as the console does today', () => {
  const said = [...new Set(hostTexts().map(({ key }) => key))];
  const old = /Maximum stream resolution|Mouse input method|DSU server port|HDR policy|display policy|capture sink|under Input\b/;
  assert.deepEqual(said.filter((key) => old.test(key)), []);
  const all = allTexts();
  for (const label of ['Max encode resolution', 'Mouse driver mode', 'Windows injection', 'Motion server port', 'Windows HDR mode', 'Match stream', 'Audio output device', 'Keyboard layout']) {
    assert.ok(all.has(label), `${label} is a name in the console`);
    assert.ok(said.some((key) => key.includes(label)), `a warning names ${label}`);
  }
});

test('no percent sign stands alone at the start of a line', () => {
  for (const language of LANGUAGES) {
    const texts = Object.values(readLocale(language));
    const loose = texts.flatMap((text) => (typeof text === 'string' ? [text] : Object.values(text))).filter((text) => /[\d}] %(?!\{)/.test(text));
    assert.deepEqual(loose, [], language);
  }
});

test('a refused desktop approval tells the owner how long to wait', () => {
  const error = 'The PC declined. Wait 60 seconds before asking again.';
  try {
    i18n.useLanguage('de', languageFile('de', [], 'console'));
    assert.match(i18n.hostWords({ error }).error, /60 Sekunden/);
  } finally {
    inEnglish();
  }
});

test('private network validation and errors translate while provider details stay intact', () => {
  try {
    i18n.useLanguage('de', languageFile('de', [], 'console'));
    assert.match(i18n.hostText('Enter a managed 16-digit ZeroTier network ID'), /16-stellige/);
    assert.match(i18n.hostText('Play over the internet is off'), /ausgeschaltet/);
    assert.equal(i18n.hostText('SDK 4711'), 'SDK 4711');
  } finally {
    inEnglish();
  }
});

test('two games on one TV errors and runtime notices translate, including Game N prefixes', () => {
  try {
    i18n.useLanguage('de', languageFile('de', [], 'console'));
    assert.equal(
      i18n.hostText('Two games on one TV requires a Windows host.'),
      '„Zwei Spiele auf einem Fernseher“ erfordert einen Windows-Host.',
    );
    assert.equal(
      i18n.hostText("Game 1. No game window appeared. Choose the game's own executable and turn on windowed mode."),
      'Spiel 1. Es ist kein Spielfenster erschienen. Wähle die eigene Programmdatei des Spiels und aktiviere den Fenstermodus.',
    );
    assert.equal(
      i18n.hostText('The shared display is unavailable. Waiting for it to return.'),
      'Der gemeinsame Bildschirm ist nicht verfügbar. Es wird gewartet, bis er zurückkehrt.',
    );
  } finally {
    inEnglish();
  }
});

test('why a game keeps another Steam account or stays closed is said in the language', () => {
  const english = "The game was not started. Steam on the PC still uses the account of the device that played before, and that one goes first. Steam did not close when asked. Close it on the PC, then try again.";
  const refused = 'Background games have stereo sound. Set the sound of this device to stereo, then start the game again.';
  try {
    for (const page of ['console', 'play']) {
      i18n.useLanguage('de', languageFile('de', [], page));
      const german = i18n.hostText(english);
      assert.match(german, /^Das Spiel wurde nicht gestartet\. .*Schließe es am PC und versuche es dann erneut\.$/, page);
      assert.notEqual(i18n.hostText(refused), refused, page);
    }
    i18n.useLanguage('de', languageFile('de', [], 'console'));
    for (const text of ['Steam was not found on this PC.', "This game runs apart from the PC's desktop and takes one controller. Keyboard, mouse, touch and pen do nothing here."]) {
      assert.notEqual(i18n.hostText(text), text);
    }
  } finally {
    inEnglish();
  }
  // The refusal names the button as the settings page shows it, in every language.
  const why = 'Steam on the PC does not say whether a game is running. If none is, open Rubylight on the PC under Settings, Games, and choose Clear at Steam account.';
  for (const language of LANGUAGES) {
    const texts = readLocale(language);
    for (const name of ['Clear##tidy', 'Steam account']) assert.ok(texts[why].includes(texts[name]), `${language}: ${texts[name]}`);
  }
});

test('the play page knows every reason why a game does not start', () => {
  const de = readLocale('de');
  try {
    i18n.useLanguage('de', languageFile('de', [], 'play'));
    for (const source of ['nucleus/mode.rs', 'steam/accounts/switch.rs', 'workstation/game/refusal.rs']) {
      const reasons = hostTexts().filter(({ key, file }) => file === `core/session/src/${source}` && Object.hasOwn(de, key));
      assert.ok(reasons.length, source);
      for (const { key } of reasons) assert.notEqual(i18n.hostText(key), key, source);
    }
  } finally {
    inEnglish();
  }
});

test('an answer of the host is a text, a line of its log is none', () => {
  const read = (source) => sentences(source).map(({ key }) => key);
  for (const call of ['error(StatusCode::NOT_FOUND, ', 'ServerMessage::error(KIND, ErrorCode::SessionActive, ']) {
    assert.deepEqual(read(`fn f() { ${call}"There is no such clip."); }`), ['There is no such clip.'], call);
  }
  for (const call of ['error!(', 'tracing::error!(%why, ', 'x.expect(']) assert.deepEqual(read(`fn f() { ${call}"The clip could not be read."); }`), [], call);
  assert.deepEqual(read('fn f() { error(StatusCode::BAD_REQUEST, "CSRF token required"); }'), [], 'the console looks for these words');
});

test('the play page says in the language why the host refused a start or a pairing', () => {
  try {
    i18n.useLanguage('de', languageFile('de', [], 'play'));
    for (const text of [
      'End the current game before changing background streaming mode',
      'This background game belongs to another device; end it before starting a background game here',
      'Another device is streaming over WebRTC', 'Too many pairing requests from this device; wait a minute and try again',
    ]) {
      assert.notEqual(i18n.hostText(text), text);
      assert.equal(i18n.sourceText(i18n.hostText(text)), text, 'the page still finds the host’s own words');
    }
  } finally {
    inEnglish();
  }
});

test('a warning put together from parts is shown whole in the language', () => {
  const de = readLocale('de');
  i18n.useLanguage('de', languageFile('de', null));
  try {
    const cases = {
      "The PC's audio device took stereo instead of 7.1; the client hears stereo. Pick a device or driver that takes 7.1, or choose stereo.":
        'Das Audiogerät des PCs hat stereo statt 7.1 übernommen; du hörst stereo. Nimm ein Gerät oder einen Treiber für 7.1 oder wähle stereo.',
      "The PC's audio device took stereo instead of 5.1; the client hears stereo. Pick a device or driver that takes 5.1.":
        'Das Audiogerät des PCs hat stereo statt 5.1 übernommen; du hörst stereo. Nimm ein Gerät oder einen Treiber für 5.1.',
      'The gamepad driver has no Switch Pro profile, so the Nintendo controller plays as a DualSense, which keeps its gyro. Run Rubylight setup again to update the gamepad driver, then reconnect.':
        'Der Gamepad-Treiber hat kein Profil für den Switch Pro, der Nintendo-Controller spielt deshalb als DualSense (mit Gyroskop). Führe das Setup von Rubylight erneut aus, um den Gamepad-Treiber zu aktualisieren, und verbinde dich dann neu.',
      'The host stopped during a session ("Streaming"). The session was cleared; a game it started may still be running.':
        'Der Host wurde während einer Sitzung beendet ("Streaming"). Die Sitzung wurde aufgeräumt; ein von ihr gestartetes Spiel läuft vielleicht noch.',
      'The host stopped during a session of Portal 2 ("Streaming"). The session was cleared; a game it started may still be running.':
        'Der Host wurde während einer Sitzung von Portal 2 beendet ("Streaming"). Die Sitzung wurde aufgeräumt; ein von ihr gestartetes Spiel läuft vielleicht noch.',
      // The reason has commas and lines of its own.
      'Your organization manages Windows Firewall on this PC, so rules made here have no effect. Ask its administrator to allow Rubylight. Devices on the network may not find or reach this PC.':
        'Deine Organisation verwaltet die Windows-Firewall auf diesem PC, Regeln von hier haben deshalb keine Wirkung. Bitte ihren Administrator, Rubylight zu erlauben. Geräte im Netzwerk finden oder erreichen diesen PC womöglich nicht.',
      'Some streaming ports are closed in ufw. If you trust this network, run\nsudo ufw allow 47984,47989,48010/tcp && sudo ufw allow 47998:48000/udp\nThen try connecting again. Devices on the network may not find or reach this PC.':
        'Einige Streaming-Ports sind in ufw geschlossen. Wenn du diesem Netzwerk vertraust, führe das aus:\nsudo ufw allow 47984,47989,48010/tcp && sudo ufw allow 47998:48000/udp\nVersuche danach noch einmal, dich zu verbinden. Geräte im Netzwerk finden oder erreichen diesen PC womöglich nicht.',
    };
    for (const [english, german] of Object.entries(cases)) assert.equal(i18n.hostText(english), german);
    const interrupted = i18n.hostText('Audio capture interrupted (lost); sending silence until this display has a verified app again.');
    const past = i18n.hostWords({ end_detail: 'Stream ended: the driver was reset', end_reason: 'error' });
    assert.deepEqual(past, { end_detail: 'Stream beendet: the driver was reset', end_reason: 'error' });
    assert.ok(interrupted.endsWith(de['sending silence until this display has a verified app again.']), interrupted);
  } finally {
    inEnglish();
  }
});

test('every text has a name of its own, the same in the build and on the page', async () => {
  const { textId: onPage } = await server.ssrLoadModule('/src/lib/text-id.ts');
  const all = allTexts(); // throws when two texts share a name
  for (const key of [...all.keys()].slice(0, 200)) assert.equal(textId(key), onPage(key));
});

test('every translation can be shown: placeholders, tags and plural forms', () => {
  for (const language of LANGUAGES) {
    const wrong = Object.entries(readLocale(language)).flatMap(([key, value]) => flaws(language, key, value).map((flaw) => `${language}: ${flaw}: ${key}`));
    assert.deepEqual(wrong, []);
  }
});

test('the Quick Suspend refusal names the setting and its group in every language', () => {
  const why = "Pause games is off under App behavior on this PC.";
  for (const language of LANGUAGES) {
    const texts = readLocale(language);
    for (const name of ['Pause games', 'App behavior']) {
      assert.ok(texts[why].toLowerCase().includes(texts[name].toLowerCase()), `${language}: ${name}`);
    }
  }
});

test('no text is missing in every language', () => {
  if (process.env.RUBYLIGHT_I18N_CUT === '1') {
    assert.deepEqual(untranslated(allTexts().keys()), []);
  }
  assert.deepEqual(untranslated(['Games', 'A new sentence.'], [{}, { Games: 'Spiele' }]), ['A new sentence.']);
});

test('the check finds a missing placeholder, a lost tag and a missing plural form', () => {
  assert.deepEqual(flaws('de', 'Loading {what}…', 'Lädt {what}…'), []);
  assert.equal(flaws('de', 'Loading {what}…', 'Lädt…').length, 1);
  assert.equal(flaws('de', 'In <a>Settings</a>.', 'In <a>Einstellungen.').length, 1);
  assert.equal(flaws('ru', '{n} game || {n} games', { one: '{n} игра', other: '{n} игр' }).length, 2);
  assert.ok(pluralForms('pl').has('few'));
});

test('a language file holds only what its page uses', () => {
  const [key] = Object.keys(readLocale('de'));
  assert.deepEqual(Object.keys(languageFile('de', [key], 'guest').texts).includes(textId(key)), true);
  assert.ok(Object.keys(languageFile('de', [key], 'guest').texts).length < Object.keys(readLocale('de')).length);
});
