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

/** Seconds until the verdict for a stream of `fps`, or null: `at(second)` gives each frame's cost and whether the card was stuck. */
function verdict(fps, seconds, at) {
  const load = new Load();
  for (let i = 0; i < fps * seconds; i++) {
    const { cost = 1, late = false } = at(i / fps);
    load.cost = cost;
    if (load.frame((i * 1000) / fps, late)) return i / fps;
  }
  return null;
}

test('a hitch, even a long one, is no slow card', () => {
  for (const fps of [30, 60, 120, 240]) {
    for (const from of [2, 2.5, 2.9]) {
      assert.equal(verdict(fps, 20, (s) => ({ late: s >= from && s < from + 1 })), null, `one second stuck at ${fps} fps`);
    }
    assert.equal(verdict(fps, 20, (s) => ({ late: Math.floor(s * 10) % 10 === 0 })), null, `a short hitch each second at ${fps} fps`);
    assert.equal(verdict(fps, 20, (s) => ({ cost: s < 1.5 ? 900 / fps : 200 / fps })), null, `a card that wakes up at ${fps} fps`);
  }
});

test('a card that stays behind is told by its queue or by its own time', () => {
  for (const fps of [30, 60, 120, 240]) {
    const stuck = verdict(fps, 20, () => ({ late: true }));
    assert.ok(stuck >= 2.9 && stuck < 4, `stuck at ${fps} fps: ${stuck}`);
    const busy = verdict(fps, 20, () => ({ cost: 500 / fps }));
    assert.ok(busy >= 2.9 && busy < 4, `busy at ${fps} fps: ${busy}`);
    assert.equal(verdict(fps, 20, () => ({ cost: 350 / fps })), null, `room to spare at ${fps} fps`);
  }
  // The card holds the whole page back: each frame is done in time, there are just fewer of them.
  assert.ok(verdict(24, 20, () => ({ cost: 23 })) < 4);
  // The stream has 120 fps, the screen shows 60 of them: 6 ms each are no trouble.
  assert.equal(verdict(60, 20, () => ({ cost: 6 })), null);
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
