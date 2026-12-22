import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { createTestServer } from './test-server.mjs';

// AI troubleshooting in the console: the owner sees who asks, what was read and what would change,
// and every step that matters is a click of theirs.
let server;
let render;
let lib;
let AssistantCard;

before(async () => {
  server = await createTestServer();
  ({ render } = await server.ssrLoadModule('svelte/server'));
  lib = await server.ssrLoadModule('/src/lib/assistant.ts');
  AssistantCard = (await server.ssrLoadModule('/src/components/settings/AssistantCard.svelte')).default;
});
after(() => server?.close());

const base = { enabled: true, pending: null, grant: null, activity: [], proposals: [], devices: [] };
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
  assert.match(html, /An AI assistant asks for access/);
  assert.match(html, /&lt;b>Claude|&lt;b&gt;Claude/);
  assert.doesNotMatch(html, /<b>Claude/);
  assert.match(html, /Allow for one hour/);
  assert.match(html, /Don't allow/);
  assert.match(html, /cannot see the screen, type, click or change a setting/);
  assert.match(html, /graphics card and monitors, and when devices streamed/);
  assert.match(html, /The log and suggesting settings stay off until you turn them on/);
  assert.match(html, /It usually sends what it reads to its provider\./);
});

test('an access in force shows what is left and can be ended', () => {
  const html = card({ grant: grant() });
  assert.match(html, /Has access/);
  assert.match(html, /42 min left/);
  assert.match(html, /End access/);
  assert.match(card({}), /No assistant has access now/);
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

test('the configuration offers troubleshooting only and holds no secret', () => {
  const { mcpServers } = JSON.parse(lib.assistantConfigSnippet());
  assert.deepEqual(Object.values(mcpServers).map(entry => entry.args), [['--troubleshoot']]);
  assert.doesNotMatch(lib.assistantConfigSnippet(), /token|password|--dev|--http/i);
});

test('the card sits under its switch, and the banner is on every other page', () => {
  const src = path => readFileSync(new URL(path, import.meta.url), 'utf8');
  assert.match(src('./src/pages/Settings.svelte'),
    /'mcp_troubleshooting_enabled' && flagOn\(values, 'mcp_troubleshooting_enabled', false\)\}\s*<AssistantCard/);
  assert.match(src('./src/components/AssistantBanner.svelte'), /has access to your stream measurements/);
  assert.match(src('./src/App.svelte'), /session\.assistantAccess/);
  assert.match(src('./src/App.svelte'), /\(session\.assistantWaiting \|\| session\.assistantAccess\) && route\.path !== '\/settings\/advanced'\}\s*<AssistantBanner waiting=\{session\.assistantWaiting\}/);
});
