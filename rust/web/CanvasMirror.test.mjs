import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

const server = await createTestServer();
const { CANVAS_KEY, canvasMode, carBrowser, modeFromUrl } = await server.ssrLoadModule('/src/lib/webrtc/canvas-mirror.ts');

const TESLA_UA = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36';

class MemoryStorage {
  constructor() { this.map = new Map(); }
  getItem(key) { return this.map.has(key) ? this.map.get(key) : null; }
  setItem(key, value) { this.map.set(key, String(value)); }
  removeItem(key) { this.map.delete(key); }
}

test('desktop Linux with only a touch screen counts as a car browser; a mouse, a trackpad or no touch does not', () => {
  assert.equal(carBrowser(TESLA_UA, 10, false), true);
  // A laptop with a touch screen also reports its trackpad.
  assert.equal(carBrowser(TESLA_UA, 10, true), false);
  assert.equal(carBrowser(TESLA_UA, 0, false), false);
  assert.equal(carBrowser('Mozilla/5.0 (Linux; Android 14) Chrome/148.0', 5, false), false);
  assert.equal(carBrowser('Mozilla/5.0 (X11; CrOS x86_64 15000.0.0) Chrome/148.0', 5, false), false);
});

test('a user agent that names the car counts whatever its pointers are', () => {
  assert.equal(carBrowser('Mozilla/5.0 (X11; Linux) Tesla/2026.44', 0, true), true);
  assert.equal(carBrowser('Mozilla/5.0 (X11; Linux x86_64) QtCarBrowser Safari/534.34', 1, true), true);
});

test('the address switch reads on, off and auto, even after a second question mark', () => {
  assert.equal(modeFromUrl('https://host/play/?canvas=on'), 'on');
  assert.equal(modeFromUrl('https://host/play/?diag=1?canvas=1'), 'on');
  assert.equal(modeFromUrl('https://host/play/#canvas=off'), 'off');
  assert.equal(modeFromUrl('https://host/play/?canvas=auto'), 'auto');
  assert.equal(modeFromUrl('https://host/play/?canvas=sideways'), null);
  assert.equal(modeFromUrl('https://host/play/'), null);
});

test('the choice on the address is remembered until auto forgets it', () => {
  const storage = new MemoryStorage();
  assert.equal(canvasMode('https://host/play/', storage), 'auto');
  assert.equal(canvasMode('https://host/play/?canvas=off', storage), 'off');
  assert.equal(storage.getItem(CANVAS_KEY), 'off');
  assert.equal(canvasMode('https://host/play/', storage), 'off');
  assert.equal(canvasMode('https://host/play/?canvas=auto', storage), 'auto');
  assert.equal(storage.getItem(CANVAS_KEY), null);
});

test('a browser that blocks site data still takes the address', () => {
  const blocked = { getItem() { throw new Error('blocked'); }, setItem() { throw new Error('blocked'); }, removeItem() { throw new Error('blocked'); } };
  assert.equal(canvasMode('https://host/play/?canvas=on', blocked), 'on');
  assert.equal(canvasMode('https://host/play/', blocked), 'auto');
});
