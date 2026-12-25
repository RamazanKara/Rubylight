// The sharper picture of the play and guest pages: where its canvas goes, when it gives up, and that both pages have it.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, test } from 'node:test';
import { createTestServer } from './test-server.mjs';

const server = await createTestServer();
after(() => server.close());
const { Load, canSharpen, placement, savedSharper, saveSharper } = await server.ssrLoadModule('/src/lib/webrtc/sharper.ts');

const FULL_HD = { width: 1920, height: 1080 };
const LIMIT = 8192;

test('the canvas covers the picture on whole pixels of the screen', () => {
  assert.deepEqual(placement({ width: 3840, height: 2160 }, FULL_HD, 1, LIMIT), { width: 3840, height: 2160, left: 0, top: 0, same: false });
  // A 4K screen at 150 %: the page counts 2560 pixels, the canvas has all 3840.
  assert.deepEqual(placement({ width: 2560, height: 1440 }, FULL_HD, 1.5, LIMIT), { width: 3840, height: 2160, left: 0, top: 0, same: false });
  // Bars at the sides and above.
  assert.deepEqual(placement({ width: 3440, height: 1440 }, FULL_HD, 1, LIMIT), { width: 2560, height: 1440, left: 440, top: 0, same: false });
  assert.deepEqual(placement({ width: 2560, height: 1600 }, FULL_HD, 1, LIMIT), { width: 2560, height: 1440, left: 0, top: 80, same: false });
  assert.deepEqual(placement(FULL_HD, FULL_HD, 1, LIMIT), { width: 1920, height: 1080, left: 0, top: 0, same: true });
  assert.equal(placement({ width: 1280.4, height: 720.2 }, FULL_HD, 1.5, LIMIT).same, true);
});

test('the browser keeps a picture it makes smaller, one too large to draw and one without a size', () => {
  assert.equal(placement({ width: 1280, height: 720 }, FULL_HD, 1, LIMIT), null);
  assert.equal(placement({ width: 7680, height: 4320 }, FULL_HD, 1, 4096), null);
  assert.equal(placement(FULL_HD, { width: 0, height: 0 }, 1, LIMIT), null);
  assert.equal(placement({ width: 0, height: 0 }, FULL_HD, 1, LIMIT), null);
});

test('a hitch now and then is fine, a card that stays behind is not', () => {
  const steady = new Load();
  for (let i = 0; i < 5000; i++) assert.equal(steady.frame(i % 10 === 0), false);
  const slow = new Load();
  let frames = 1;
  while (!slow.frame(true)) frames++;
  assert.ok(frames < 60, `gave up after ${frames} frames`);
});

test('the choice is remembered, and a browser without WebGPU or storage goes without', async () => {
  const kept = new Map();
  const storage = { getItem: (key) => kept.get(key) ?? null, setItem: (key, value) => kept.set(key, value) };
  assert.equal(savedSharper(storage), false, 'off until it is chosen');
  saveSharper(true, storage);
  assert.equal(savedSharper(storage), true);
  const blocked = { getItem() { throw new Error('blocked'); }, setItem() { throw new Error('blocked'); } };
  assert.equal(savedSharper(blocked), false);
  saveSharper(true, blocked);
  assert.equal(await canSharpen(), false);
});

test('both pages draw over the video and offer the switch only where it works', () => {
  for (const file of ['./src/play/Play.svelte', './src/guest/Guest.svelte']) {
    const page = readFileSync(new URL(file, import.meta.url), 'utf8');
    assert.match(page, /<\/video>\s*<canvas bind:this=\{canvas\}/, file);
    assert.match(page, /return sharpen\(video, canvas, /, file);
    assert.match(page, /canSharper/, file);
  }
});
