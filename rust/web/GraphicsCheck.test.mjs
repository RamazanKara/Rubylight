import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import { createTestServer } from './test-server.mjs';

// The graphics card check under Help: started by a click, and read in full before it is shared.
globalThis.location = new URL('http://localhost/');
let server;
let html;
let lib;

before(async () => {
  server = await createTestServer();
  const { render } = await server.ssrLoadModule('svelte/server');
  const { default: Panel } = await server.ssrLoadModule('/src/components/help/GraphicsCheckPanel.svelte');
  lib = await server.ssrLoadModule('/src/lib/graphics-check.ts');
  html = (initial) => render(Panel, { props: { initial } }).body;
});
after(() => server?.close());

const idle = { running: false, done: 0, total: 0, now: null, report: null };

test('before a check there is only its start, and the panel says that nothing is sent', () => {
  const out = html(idle);
  assert.match(out, /Start the check/);
  assert.match(out, /Nothing is sent anywhere/);
  assert.doesNotMatch(out, /Copy report|Save as a file|<pre/);
});

test('a running check says which stream it tries and can be stopped', () => {
  const running = { ...idle, running: true, done: 2, total: 8, now: 'HEVC 1920x1080 at 60 fps' };
  const out = html(running);
  assert.match(out, /Trying HEVC 1920x1080 at 60 fps \(3 of 8\)/);
  assert.match(out, /Stop/);
  assert.doesNotMatch(out, /Start the check|Copy report/);
  assert.equal(lib.progressText({ ...running, now: null }), 'Starting the check');
});

test('the whole report stands above the buttons that pass it on', () => {
  const out = html({ ...idle, report: 'Rubylight graphics card check\n<b>card</b>\nlast line' });
  assert.match(out, /last line/);
  assert.doesNotMatch(out, /<b>card/);
  assert.ok(out.indexOf('last line') < out.indexOf('Copy report'));
  assert.match(out, /Save as a file/);
  assert.match(out, /read it before you share it/);
});
