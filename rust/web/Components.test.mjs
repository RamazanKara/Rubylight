import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { createTestServer, visible } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const load = async (path) => (await server.ssrLoadModule(path)).default;
const { render } = await server.ssrLoadModule('svelte/server');
const { createRawSnippet } = await server.ssrLoadModule('svelte');
const { returnFocus } = await server.ssrLoadModule('/src/lib/design/focus.ts');
/** What the host answers for every state of a PC, written down beside its rule and tested there too. */
const OFFERS = JSON.parse(readFileSync(new URL('../core/session/src/nucleus/offers.json', import.meta.url), 'utf8'));
const html = (text) => createRawSnippet(() => ({ render: () => `<span>${text}</span>` }));
const body = async (name, props) => render(await load(`/src/components/${name}.svelte`), { props }).body;

test('a status is always spelled out, never colour alone', async () => {
  assert.match(await body('StatusPill', { status: 'streaming' }), /Streaming/);
  assert.match(await body('StatusPill', { status: 'error', label: 'Encoder failed' }), /Encoder failed/);
});

test('banners announce themselves only when asked, and a failure as an alert', async () => {
  assert.doesNotMatch(await body('Banner', { title: 'Pairing is on' }), /role=/);
  assert.match(await body('Banner', { tone: 'danger', live: true, title: 'Capture failed' }), /role="alert"/);
  assert.match(await body('Banner', { tone: 'warn', live: true, title: 'No audio' }), /role="status"/);
  assert.match(await body('Banner', { title: 'x', ondismiss: () => {} }), /aria-label="Dismiss"/);
});

test('a dialog is named by its title and described by its description', async () => {
  const out = await body('Dialog', { open: true, title: 'Unpair Pixel 9?', description: 'It needs a new PIN.' });
  const label = out.match(/aria-labelledby="([^"]+)"/)[1];
  const description = out.match(/aria-describedby="([^"]+)"/)[1];
  assert.match(out, new RegExp(`id="${label}"[^>]*>Unpair Pixel 9\\?`));
  assert.match(out, new RegExp(`id="${description}"[^>]*>It needs a new PIN.`));
});

test('a dialog over a control starts with its field: the title is only spoken', async () => {
  const over = { left: 20, top: 80, width: 200, height: 40 };
  const out = await body('Dialog', { open: true, title: 'Search', over });
  const [dialog] = out.match(/<dialog [^>]*>/);
  assert.match(dialog, /class="md [^"]*\bover\b/);
  assert.match(dialog, /style="--over-left: 20px; --over-middle: 100px;"/);
  assert.match(out, /<header class="[^"]*visually-hidden/);
  const middle = await body('Dialog', { open: true, title: 'Search' });
  assert.doesNotMatch(middle, /\bover\b|--over|visually-hidden/);
});

test('a wide table scrolls in a named region that the keyboard can reach', async () => {
  const out = await body('Table', { caption: 'Connected devices', children: html('rows') });
  assert.match(out, /role="region" aria-label="Connected devices" tabindex="0"/);
  assert.match(out, /<caption class="[^"]*visually-hidden[^"]*">Connected devices<\/caption>/);
});

test('one skeleton per region speaks, the rest are hidden', async () => {
  assert.match(await body('Skeleton', { label: 'Loading devices' }), /role="status"[\s\S]*Loading devices/);
  assert.match(await body('Skeleton', { lines: 3 }), /aria-hidden="true"/);
});

test('inputs and selects report an invalid value to assistive tech', async () => {
  assert.match(await body('Input', { id: 'port', invalid: true, describedby: 'port-error' }),
    /aria-invalid="true"[^>]*aria-describedby="port-error"|aria-describedby="port-error"[^>]*aria-invalid="true"/);
  const select = await body('Select', { value: 'b', options: [{ value: 'a', label: 'A' }, { value: 'b', label: 'B' }] });
  assert.match(select, /<option value="b"[^>]*selected/);
  assert.doesNotMatch(select, /aria-invalid/);
});

test('a pairing request shows its address first and apart from the name it chose', async () => {
  const request = { uniqueid: 'a', name: 'Living room TV (from 192.168.6.20)', address: '127.0.0.1', age_seconds: 3, webrtc: true };
  for (const out of [await body('PairingBanner', { requests: [request] }), await body('devices/PendingRequest', { request })]) {
    const from = out.indexOf('Pairing request from this PC (a tunnel or proxy)');
    assert.ok(from >= 0, out);
    assert.ok(from < out.indexOf('Living room TV'), out);
    assert.match(out, /<span class="from[^"]*">Pairing request from this PC/);
    assert.doesNotMatch(out, /127\.0\.0\.1/);
  }
  const banner = await body('PairingBanner', { requests: [{ ...request, address: '192.168.6.30' }] });
  assert.match(banner, /<span class="from[^"]*">Pairing request from 192\.168\.6\.30<\/span>/);
  assert.match(banner.replace(/<!--.*?-->/g, ''), /<strong class="name[^"]*"><bdi>Living room TV \(from 192\.168\.6\.20\)<\/bdi> wants to connect\.<\/strong>/);
  assert.ok(banner.indexOf('Pairing request from') < banner.indexOf('Living room TV'), banner);
});

test('a pairing request from the internet asks the owner to expect it', async () => {
  const request = { uniqueid: 'a', name: 'Phone', address: '203.0.113.7', internet: true, age_seconds: 3 };
  const banner = await body('PairingBanner', { requests: [request] });
  assert.match(banner.replace(/<!--.*?-->/g, ''), /Phone<\/bdi> wants to connect from the internet\./);
  assert.match(banner, /only if you expect this device/);
  assert.match(await body('devices/PendingRequest', { request }), /From the internet: enter its PIN only if you expect this device\./);
  const tunnelled = await body('devices/PendingRequest', { request: { ...request, address: '127.77.3.4' } });
  assert.match(tunnelled, /Pairing request from a device over the internet/);
  const tailnet = { ...request, address: '127.78.3.4' };
  const overTailscale = await body('PairingBanner', { requests: [tailnet] });
  assert.match(overTailscale, /Pairing request from a device on Tailscale/);
  assert.match(overTailscale.replace(/<!--.*?-->/g, ''), /Phone<\/bdi> wants to connect over Tailscale\./);
  assert.match(overTailscale, /only if you expect this device/);
  const pending = await body('devices/PendingRequest', { request: tailnet });
  assert.match(pending, /Over Tailscale: enter its PIN only if you expect this device\./);
  assert.doesNotMatch(overTailscale + pending, /internet/);
  const local = await body('PairingBanner', { requests: [{ ...request, address: '192.168.6.30', internet: false }] });
  assert.doesNotMatch(local, /internet|expect/);
});

test('only a distinct PIN wait offers Decline, on both pairing surfaces', async () => {
  const plain = { uniqueid: 'tv', name: 'Den TV', age_seconds: 2, webrtc: true };
  const request = { ...plain, request_id: '4ccb916c-6ae5-4d86-b59c-d2b286a6305a' };
  for (const show of [item => body('PairingBanner', { requests: [item] }), item => body('devices/PendingRequest', { request: item })]) {
    assert.doesNotMatch(await show(plain), /Decline/);
    assert.doesNotMatch(await show({ ...plain, request_id: '' }), /Decline/);
    const form = (await show(request)).replaceAll(/<!--.*?-->/g, '');
    assert.match(form, /<button [^>]*type="button"[^>]*>\s*Decline</);
    assert.match(form, /Paired devices keep their access/);
    assert.doesNotMatch(form, new RegExp(request.request_id));
  }
});

test('a button removed under the focus hands it on, and one the focus has left does not', () => {
  const saved = [globalThis.document, globalThis.requestAnimationFrame];
  const body = {};
  const run = (moves, activeElement = body) => {
    globalThis.document = { body, activeElement };
    const on = {};
    const node = { closest: () => null, parentElement: null, contains: () => false,
      addEventListener: (type, handler) => (on[type] = handler), removeEventListener() {} };
    let focused = 0;
    const target = { focus() { focused++; document.activeElement = this; } };
    const action = returnFocus(node, () => target);
    for (const [type, event] of moves) on[type](event);
    action.destroy();
    return focused;
  };
  try {
    globalThis.requestAnimationFrame = (step) => step();
    // Chromium reports the focus leaving, to nowhere, while it removes or disables the button.
    assert.equal(run([['focusin', {}], ['focusout', { relatedTarget: null }]]), 1);
    assert.equal(run([['focusin', {}], ['focusout', { relatedTarget: {} }]]), 0);
    assert.equal(run([]), 0);
    // Another control took the focus meanwhile and keeps it.
    assert.equal(run([['focusin', {}], ['focusout', { relatedTarget: null }]], {}), 0);
  } finally {
    [globalThis.document, globalThis.requestAnimationFrame] = saved;
  }
});

test('a background switch says what the host says: how games run, or why none can and where to change it', async () => {
  const hint = (host, on) => body('BackgroundGameHint', { host, on, blocks: 'Nothing starts on this device while this is on' });
  // The co-op helper and Workstation both need an installed Rubylight, which no setting here brings.
  const guide = 'docs/getting-started.md#install-or-run-portable';
  assert.match(readFileSync(new URL('../../docs/getting-started.md', import.meta.url), 'utf8'), /^## Install or run portable\r?$/m);
  const places = {
    invalid_mode: 'setting=background_mode', helper_cant_run: guide, windows_home: 'setting=background_mode', no_helper: 'setting=nucleus_path',
    no_workstation: 'workstations', games_off: 'workstations', no_driver: 'workstations', checking: 'workstations', not_ready: 'workstations',
  };
  const seen = new Set();
  for (const { pc, mode, offer } of OFFERS) {
    const host = { background_mode: mode, background_start: offer };
    const on = await hint(host, true);
    const off = await hint(host, false);
    assert.doesNotMatch(off, /Nothing starts/, pc);
    if (offer.open) {
      assert.equal(on, off, pc);
      assert.match(on, mode === 'coop_helper' ? /The co-op helper runs these games/ : /The second desktop runs these games/, pc);
      continue;
    }
    seen.add(offer.closed);
    assert.match(on, /role="status"[\s\S]*Nothing starts on this device while this is on/, pc);
    assert.match(on, /To stream as usual, turn this off/, pc);
    for (const text of [on, off]) {
      assert.ok(text.includes(offer.reason), pc);
      const place = places[offer.closed];
      const [, href, attributes] = /<a (?:class="[^"]*" )?href="([^"]*)"([^>]*)>/.exec(text) ?? [];
      assert.ok(href?.endsWith(place), `${pc}: ${href}`);
      // A page outside the console opens beside it.
      assert.equal(href.startsWith('/'), place !== guide, pc);
      assert.equal(attributes.includes('target="_blank" rel="noreferrer"'), place === guide, pc);
    }
  }
  assert.deepEqual([...seen].sort(), Object.keys(places).sort());
  // Before the host answered it only explains, and promises nothing for this PC.
  for (const quiet of [await hint(null, true), await hint({}, true), await hint({}, false)]) {
    assert.doesNotMatch(quiet, /Nothing starts|runs these games/);
    assert.match(quiet, /setting=background_mode"[^>]*>Background game mode<\/a>[\s\S]*decides how these games run/);
  }
});

test('the Workstation game hint keeps the setup warning once, alongside the editor restrictions', async () => {
  const { DEFAULT_WORKSTATION_PROVISIONING: saved, cloneProvisioning } = await server.ssrLoadModule('/src/lib/workstations.ts');
  const setup = visible(await body('workstations/SetupPanel', {
    saved, draft: cloneProvisioning(saved), checks: [], open: true, onsave() {}, onreset() {},
  })).replace(/\s+/g, ' ');
  const limits = setup.match(/<p [^>]*id="[^"]+-background-games-limits"[^>]*>([^<]+)<\/p>/)?.[1].trim();
  assert.match(limits, /change of this PC’s speakers.*ordinary stream.*starts and ends.*Progress the game has not saved is lost/);
  const { offer, mode } = OFFERS.find((one) => one.offer.open && one.mode === 'workstation');
  const hint = async host => visible(await body('BackgroundGameHint', { host, on: true })).replace(/\s+/g, ' ');
  const text = await hint({ background_mode: mode, background_start: offer });
  assert.equal(await hint({ background_start: offer }), text, 'the host omits the default mode from /api/config');
  assert.equal(await hint({ background_start: { open: true } }), text);
  assert.equal(await hint({ background_mode: '', background_start: offer }), text);
  assert.equal(await hint({ background_mode: ' COOP_HELPER ', background_start: offer }),
    await hint({ background_mode: 'coop_helper', background_start: offer }));
  assert.equal(text.split(limits).length, 2, 'show the same warning exactly once');
  for (const limit of ['one controller and stereo sound', 'keyboard, mouse and touch don’t reach the game', 'One device at a time',
    'not while the second desktop is in use', 'connected to this PC or used in another stream', 'Connecting one later ends the game', 'Nightjar',
    'game’s own .exe without extra options', 'games with anti-cheat stay closed', 'So does everything else']) {
    assert.ok(text.toLowerCase().includes(limit.toLowerCase()), limit);
  }
  for (const host of [null, { background_mode: mode }, { background_mode: 'coop_helper', background_start: offer },
    { background_mode: mode, background_start: OFFERS.find(one => one.offer.closed === 'checking').offer }]) {
    assert.doesNotMatch(await hint(host), /change of this PC’s speakers|Progress the game has not saved/);
  }
});

test('a game that needs a real HDR display says what to do on this PC, one click away', async () => {
  const card = (view, edited = false) => body('library/HdrDisplayCard', {
    app: { name: 'Atomfall', uuid: 'a', ...(view ? { 'hdr-display': view } : {}) }, edited, onchanged: async () => {},
  });
  assert.doesNotMatch(await card(null), /HDR|<button/);
  const play = await card({ state: 'play', display: 'Living room TV' });
  assert.match(play, /only offers HDR on a real HDR display/);
  assert.match(play, /<button[\s\S]*Play it on Living room TV/);
  assert.match(await card({ state: 'play', display: 'Living room TV' }, true), /<button[^>]*disabled/);
  const ready = await card({ state: 'ready', display: 'Living room TV', hdr10: false, undo: true });
  assert.match(ready, /Plays on Living room TV[\s\S]*turn HDR on[\s\S]*<button[\s\S]*Read as HDR10[\s\S]*Undo/);
  const read = await card({ state: 'ready', display: 'Living room TV', hdr10: true, undo: false });
  assert.match(read, /Keep HDR on in the game[\s\S]*Read as Windows reports it/);
  // Set up by hand: there is no click to undo.
  assert.doesNotMatch(read, /Undo/);
  const connect = await card({ state: 'connect' });
  assert.match(connect, /dummy plug that reports HDR/);
  assert.doesNotMatch(connect, /<button/);
});

test('a background switch opens exactly when the host says a game can start, and can always be turned off', async () => {
  const { backgroundSwitchLocked: locked } = await server.ssrLoadModule('/src/lib/background-start.ts');
  for (const { pc, mode, offer } of OFFERS) {
    // The mode's name decides nothing, only the answer does.
    for (const background_mode of [mode, 'workstation', 'coop_helper']) {
      const host = { background_mode, background_start: offer };
      assert.equal(locked(host, false, false), !offer.open, pc);
      assert.equal(locked(host, true, true), false, pc);
      // Turned off but not saved yet: turning it back on only undoes the edit.
      assert.equal(locked(host, true, false), false, pc);
      // On in the draft before the host answered: it has to come off.
      assert.equal(locked(host, false, true), false, pc);
    }
  }
  // Settings that were not read, or not understood, must not lock a switch.
  for (const host of [null, {}, { background_start: 'no' }, { background_start: { open: false } }]) assert.equal(locked(host, false, false), false);
  for (const editor of ['devices/DeviceEditor', 'library/AppEditor']) {
    const source = await readFile(new URL(`./src/components/${editor}.svelte`, import.meta.url), 'utf8');
    assert.match(source, /backgroundSwitchLocked\((?:hostConfig, saved\.|host, draft\.savedFlag\()/, editor);
  }
});
