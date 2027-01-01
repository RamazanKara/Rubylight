import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { render } = await server.ssrLoadModule('svelte/server');
const DeviceEditor = (await server.ssrLoadModule('/src/components/devices/DeviceEditor.svelte')).default;
const client = extra => ({ uuid: 'u', name: 'Phone', perm: 0x071f1f00, enabled: true, connected: false, ...extra });
const section = (body, name) => new RegExp(`<details class="override[^>]*><summary[^>]*>${name}`).exec(body)[0];
const editor = extra => render(DeviceEditor, { props: { client: client(extra), sleepUnavailable: null } }).body;

test('no section of the device editor closes under the cursor', async () => {
  // Display for this device followed `open={modeInvalid}`: typing a mode that turned valid shut it.
  const source = await readFile(new URL('./src/components/devices/DeviceEditor.svelte', import.meta.url), 'utf8');
  const tags = source.match(/<details\b[^>]*>/g);
  assert.ok(tags.length >= 5, String(tags.length));
  for (const tag of tags) assert.doesNotMatch(tag, /(?<!bind:)\bopen=\{/, tag);
});

test('an invalid display mode or an unknown preset still opens its section', () => {
  assert.match(section(editor({ display_mode: '1920x' }), 'Display for this device'), /\sopen/);
  assert.doesNotMatch(section(editor({ display_mode: '' }), 'Display for this device'), /\sopen/);
  assert.match(section(editor({ config_overrides: { stream_preset: 'gone' } }), 'Stream preset'), /\sopen/);
  assert.doesNotMatch(section(editor({}), 'Stream preset'), /\sopen/);
});

test('before the host answers, background games explain both ways and link to the choice', () => {
  const page = editor({});
  assert.match(page, /Stream in the background[\s\S]*Second desktop gives a game a Windows session of its own/);
  assert.match(page, /Co-op helper runs the games it supports, also on Windows Home/);
  assert.match(page, /<a href="\/settings\/games\?setting=background_mode"[^>]*>Background game mode<\/a>(?:<!--.*?-->)* decides how/);
  assert.match(page, /never grants access to the second desktop/);
});

test('the display scale says a scale the device asks for comes first', () => {
  // Nightjar's PC display scaling (rlDisplayScale) wins over this override on the virtual display.
  assert.match(editor({}), /a scale requested by Nightjar takes precedence on virtual displays\./);
});

test('a layout a stream learned is named on the device page, with a way to clear it', () => {
  // Issue #40: the host saved a layout a stream ended in; the page says so instead of showing it as the user's.
  const learned = editor({
    virtual_display_layout: 'extended_primary',
    virtual_display_layout_learned_over: 'extended',
  });
  assert.match(learned, /Learned from your last stream: Extend — make virtual display primary\./);
  assert.match(learned, /<button[^>]*>Clear<\/button>/);
  // A layout the user picked, or none at all, has nothing learned to say.
  assert.doesNotMatch(
    editor({
      virtual_display_layout: 'extended_primary',
      virtual_display_layout_learned_over: 'extended',
      virtual_display_layout_set_by_user: true,
    }),
    /Learned from your last stream/,
  );
  assert.doesNotMatch(editor({}), /Learned from your last stream/);
});
