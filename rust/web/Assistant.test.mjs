import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { createTestServer } from './test-server.mjs';
import { languageFile } from './i18n/plugin.mjs';

// AI troubleshooting in the console: the owner sees who asks, what was read and what would change,
// and every step that matters is a click of theirs.
let server;
let render;
let lib;
let useLanguage;
let AssistantCard;

before(async () => {
  server = await createTestServer();
  ({ render } = await server.ssrLoadModule('svelte/server'));
  ({ useLanguage } = await server.ssrLoadModule('/src/lib/i18n.ts'));
  lib = await server.ssrLoadModule('/src/lib/assistant.ts');
  AssistantCard = (await server.ssrLoadModule('/src/components/settings/AssistantCard.svelte')).default;
});
after(() => server?.close());

const base = { requests: true, enabled: true, connected: true, local: true, pending: null, grant: null, activity: [], proposals: [], devices: [] };
const card = (state, props = {}) => render(AssistantCard, { props: { initial: { ...base, ...state }, ...props } }).body
  .replace(/<!--[\s\S]*?-->/g, '');
const grant = (rights = {}) => ({
  id: 'ask-1', client: 'Claude', reason: 'x', remaining_seconds: 2500, rights: { log: false, suggest: false, ...rights },
});
const proposal = (state, more = {}) => ({
  id: 'change-1',
  state,
  changes: [{ setting: 'max_bitrate', label: 'Maximum bitrate', from: '0', to: '60000' }],
  reason: 'less loss',
  ...more,
});

test('a request shows the assistant\'s own words, escaped, with Allow and Don\'t allow', () => {
  const html = card({ pending: { id: 'ask-1', client: '<b>Claude</b>', reason: 'find the stutter', remaining_seconds: 200 } });
  assert.match(html, /Read stream measurements/);
  assert.match(html, /&lt;b>Claude|&lt;b&gt;Claude/);
  assert.doesNotMatch(html, /<b>Claude|<q>/);
  assert.match(html, /“<bdi>.*<\/bdi>” says “<bdi>find the stutter<\/bdi>”/);
  assert.match(html, /Allow for one hour/);
  assert.match(html, /Don't allow/);
  assert.match(html, /cannot see the screen, type, click or change a setting/);
  assert.match(html, /hardware details and recent stream history/);
  assert.match(html, /The log and suggestions stay off until you turn them on\./);
  assert.match(html, /What it reads may go to its provider\./);
});

test('German labels translate the displayed shortcut and preserve the original keys and prompt', () => {
  try {
    useLanguage('de', languageFile('de', null, 'console'));
    assert.equal(lib.hotkey('Ctrl+Alt+Esc'), 'Strg+Alt+Esc');
    assert.equal(lib.hotkey('Ctrl+Shift+F12'), 'Strg+Umschalt+F12');
    const setup = { cursor: '#', vscode: '#', claude_code: 'claude', codex: 'codex', other: 'helper' };
    const html = card({ connected: false, setup, requests: true });
    assert.match(html, /Andere/);
    assert.match(html, /<bdi>Warum ruckelt mein Stream\?<\/bdi>/);
    assert.doesNotMatch(html, /“<bdi>Warum/);
    const pending = card({ pending: { id: 'ask-1', client: 'A', reason: 'B', remaining_seconds: 200 } });
    assert.match(pending, /Protokoll und Vorschläge bleiben aus, bis du sie einschaltest/);
  } finally {
    useLanguage('en', null);
  }
});

test('an access in force shows what is left and can be ended', () => {
  const html = card({ grant: grant() });
  assert.match(html, /Reading stream measurements/);
  assert.match(html, /42 min left/);
  assert.match(html, /End access/);
  assert.match(card({}), /Connected · No access yet/);
});

test('the log and suggestions are turned on one by one, and the card says which is on', () => {
  const off = card({ grant: grant() });
  assert.match(off, /It cannot read the log\./);
  assert.match(off, /It cannot suggest settings\./);
  assert.match(off, /Let it read the log/);
  const log = card({ grant: grant({ log: true }) });
  assert.match(log, /It can read the log\. .* a filter can miss one\./);
  assert.match(log, /Stop it reading the log/);
  assert.match(log, /Let it suggest settings/);
  assert.doesNotMatch(card({}), /Let it read the log/);
});

test('a suggestion offers only the clicks its state allows', () => {
  const buttons = html => [...html.matchAll(/<button[^>]*>([\s\S]*?)<\/button>/g)]
    .map(match => match[1].replace(/<[^>]*>/g, '').trim())
    .filter(text => ['Apply', 'Decline', 'Undo'].includes(text));
  assert.deepEqual(buttons(card({ proposals: [proposal('waiting')] })), ['Apply', 'Decline']);
  assert.deepEqual(buttons(card({ proposals: [proposal('applied')] })), ['Undo']);
  for (const state of ['declined', 'undone', 'lapsed']) {
    assert.deepEqual(buttons(card({ proposals: [proposal(state)] })), [], state);
  }
  const html = card({ proposals: [proposal('waiting', { device: 'Living room TV' })] });
  assert.match(html, /Suggested for Living room TV/);
  assert.match(html, /Maximum bitrate/);
  assert.match(card({ proposals: [proposal('waiting')] }), /Suggested for all devices/);
});

test('every kind of call has its line, the log as the last of many too', () => {
  const calls = ['live', 'doctor', 'overview', 'streams', 'settings', 'propose', 'proposals', 'request', 'logs'];
  const activity = calls.map((call, index) => ({ call, ok: call !== 'propose', seconds_ago: index * 60, times: 3 }));
  const html = card({ grant: grant(), activity });
  assert.match(html, /Watched the running stream \(3 times\)/);
  assert.match(html, /Read the log, without the names and addresses Rubylight knows \(3 times\)/);
  assert.match(html, /Suggested a settings change \(3 times\), refused/);
  assert.equal(lib.callText('live'), 'Watched the running stream');
  assert.equal(lib.callText('from_a_newer_host'), 'from_a_newer_host');
  assert.equal(lib.timeLeft(59), 'less than a minute');
  assert.equal(lib.timeLeft(3600), '60 min');
});

test('a remote browser never receives an install action, even with cached setup', () => {
  const setup = { cursor: 'cursor://local', vscode: 'vscode:mcp/install?test', codex: 'codex', claude_code: 'claude', other: 'other' };
  const remote = card({ local: false, connected: false, setup });
  assert.match(remote, /on the PC to connect an assistant/);
  assert.doesNotMatch(remote, /cursor:|vscode:|Copy command/);
  const local = card({ connected: false, setup });
  assert.match(local, /cursor:\/\/local/);
  assert.match(local, /vscode:mcp/);
  assert.match(local, /Claude Code/);
  assert.doesNotMatch(local, /token|password|--dev|--http|Claude Desktop|mcpServers/i);
  assert.doesNotMatch(card({requests: false, setup}), /Connect an assistant|Try asking/);
  assert.doesNotMatch(card({connected:true, setup}), /Copy command/);
});

test('one switch saves immediately, old links and Review open its own page', () => {
  const src = path => readFileSync(new URL(path, import.meta.url), 'utf8');
  assert.match(src('./src/pages/Settings.svelte'), /active.id === 'assistant'/);
  assert.equal(lib.ASSISTANT_PAGE, '/settings/assistant');
  assert.match(src('./src/components/settings/AssistantCard.svelte'), /action: 'requests'/);
  assert.match(src('./src/components/AssistantBanner.svelte'), /End access/);
  assert.match(src('./src/App.svelte'), /session.assistantAccess/);
  assert.match(src('./src/App.svelte'), /route.path !== '\/settings\/assistant'/);
});

test('an isolated-only request cannot silently become signed-in control', () => {
  const agent = { enabled: true, awaiting_approval: true, pending_request_id:'request', hotkey:'Ctrl+Shift+F12', takeover_hotkey_registered: true, reason:'<script>test</script>' };
  const blocked = card({agent, target:'isolated', separate_available:false});
  assert.doesNotMatch(blocked, /<script>|Use my signed-in desktop|Allow for one hour/);
  assert.match(blocked, /cannot be verified/);
  assert.match(card({agent, target:'ask', separate_available:false}),/Use my signed-in desktop/);
  const separate = card({agent,target:'isolated',separate_available:true});
  assert.match(separate, /Ctrl\+Shift\+F12/);
  assert.match(separate, /open files or send messages/);
  assert.match(separate, /Pictures may go to its provider/);
  assert.ok(separate.indexOf("Don't allow") < separate.indexOf("Allow for one hour"));
});
