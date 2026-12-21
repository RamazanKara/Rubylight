import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

const server = await createTestServer();
const { CANVAS_KEY, canvasMirror, canvasMode, carBrowser, modeFromUrl } = await server.ssrLoadModule('/src/lib/webrtc/canvas-mirror.ts');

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

test('a malformed address is no choice, and the remembered one still counts', () => {
  assert.equal(modeFromUrl('https://host/play/?canvas=%'), null);
  assert.equal(modeFromUrl('https://host/play/?canvas=%E0%A4%A'), null);
  const storage = new MemoryStorage();
  assert.equal(canvasMode('https://host/play/?canvas=%', storage), 'auto');
  storage.setItem(CANVAS_KEY, 'off');
  assert.equal(canvasMode('https://host/play/?canvas=%', storage), 'off');
});

class FakeTrack {
  constructor(id) { this.id = id; this.readyState = 'live'; this.clones = []; }
  clone() { const copy = new FakeTrack(`${this.id}-copy`); this.clones.push(copy); return copy; }
  stop() { this.readyState = 'ended'; }
}

class FakeStream {
  constructor(...tracks) { this.tracks = tracks; }
  getVideoTracks() { return this.tracks; }
}

class FakeVideo extends EventTarget {
  constructor(track) { super(); this.srcObject = new FakeStream(track); this.videoWidth = 640; this.videoHeight = 360; this.canvas = null; }
  after(canvas) { this.canvas = canvas; canvas.remove = () => { this.canvas = null; }; }
}

const fakeFrame = () => ({ displayWidth: 640, displayHeight: 360, closed: 0, close() { this.closed += 1; } });
const settle = () => new Promise((resolve) => setTimeout(resolve, 5));

/** A page with just what the mirror touches. `page.sources` holds each processor's stream. */
function fakePage(t, { context = true, processor = 'works' } = {}) {
  const page = { draws: 0, drawError: null, sources: [], frames: new Map() };
  const globals = {
    MediaStream: FakeStream,
    document: {
      createElement: () => ({
        width: 0, height: 0, style: {}, setAttribute() {},
        getContext: () => (context ? { drawImage() { if (page.drawError) throw page.drawError; page.draws += 1; }, clearRect() {} } : null),
      }),
    },
    requestAnimationFrame: (callback) => { const id = page.frames.size + 1; page.frames.set(id, callback); return id; },
    cancelAnimationFrame: (id) => { page.frames.delete(id); },
    MediaStreamTrackProcessor: processor === 'none' ? undefined : class {
      constructor() {
        if (processor === 'throws') throw new Error('no processor for this track');
        const source = { cancelled: false };
        this.readable = new ReadableStream({
          start(controller) { source.controller = controller; },
          cancel() { source.cancelled = true; },
        });
        page.sources.push(source);
      }
    },
  };
  for (const [name, value] of Object.entries(globals)) {
    const before = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
    t.after(() => { if (before) Object.defineProperty(globalThis, name, before); else delete globalThis[name]; });
  }
  t.mock.method(console, 'info', () => {});
  t.mock.method(console, 'warn', () => {});
  return page;
}

const shown = (video) => video.canvas !== null && video.canvas.style.display !== 'none';

test('the canvas covers the video only once it has drawn a frame, and closes each frame', async (t) => {
  const page = fakePage(t);
  const track = new FakeTrack('a');
  const video = new FakeVideo(track);
  const mirror = canvasMirror(video, true);
  assert.equal(shown(video), false);
  const frame = fakeFrame();
  page.sources[0].controller.enqueue(frame);
  await settle();
  assert.equal(page.draws, 1);
  assert.equal(shown(video), true);
  assert.equal(frame.closed, 1);
  mirror.destroy();
  await settle();
  assert.equal(video.canvas, null);
  assert.equal(page.sources[0].cancelled, true);
  assert.equal(track.clones[0].readyState, 'ended');
  assert.equal(track.readyState, 'live');
});

test('a browser that gives no 2D context keeps its video and holds no track', (t) => {
  const page = fakePage(t, { context: false });
  const track = new FakeTrack('a');
  const video = new FakeVideo(track);
  const mirror = canvasMirror(video, true);
  assert.equal(video.canvas, null);
  assert.equal(track.clones.length, 0);
  assert.equal(page.sources.length, 0);
  mirror.destroy();
});

test('a processor that cannot start leaves the video showing and stops its copy of the track', (t) => {
  fakePage(t, { processor: 'throws' });
  const track = new FakeTrack('a');
  const video = new FakeVideo(track);
  const mirror = canvasMirror(video, true);
  assert.equal(shown(video), false);
  assert.equal(track.clones.length, 1);
  assert.equal(track.clones[0].readyState, 'ended');
  // The same track is not tried again on every event.
  video.dispatchEvent(new Event('timeupdate'));
  assert.equal(track.clones.length, 1);
  mirror.destroy();
});

test('a drawing failure uncovers the video, releases frame and track, and the next track is drawn', async (t) => {
  const page = fakePage(t);
  const track = new FakeTrack('a');
  const video = new FakeVideo(track);
  const mirror = canvasMirror(video, true);
  page.sources[0].controller.enqueue(fakeFrame());
  await settle();
  assert.equal(shown(video), true);
  page.drawError = new Error('drawing failed');
  const frame = fakeFrame();
  page.sources[0].controller.enqueue(frame);
  await settle();
  assert.equal(shown(video), false);
  assert.equal(frame.closed, 1);
  assert.equal(page.sources[0].cancelled, true);
  assert.equal(track.clones[0].readyState, 'ended');
  page.drawError = null;
  video.srcObject = new FakeStream(new FakeTrack('b'));
  video.dispatchEvent(new Event('loadedmetadata'));
  page.sources[1].controller.enqueue(fakeFrame());
  await settle();
  assert.equal(shown(video), true);
  mirror.destroy();
});

for (const [how, end] of [
  ['fails', (controller) => controller.error(new Error('processor failed'))],
  ['ends', (controller) => controller.close()],
]) {
  test(`a processor that ${how} mid-stream uncovers the video and stops its copy of the track`, async (t) => {
    const page = fakePage(t);
    const track = new FakeTrack('a');
    const video = new FakeVideo(track);
    const mirror = canvasMirror(video, true);
    page.sources[0].controller.enqueue(fakeFrame());
    await settle();
    assert.equal(shown(video), true);
    end(page.sources[0].controller);
    await settle();
    assert.equal(shown(video), false);
    assert.equal(track.clones[0].readyState, 'ended');
    mirror.destroy();
  });
}

test('without a processor, a drawing failure uncovers the video and stops the loop', (t) => {
  const page = fakePage(t, { processor: 'none' });
  const video = new FakeVideo(new FakeTrack('a'));
  const mirror = canvasMirror(video, true);
  const step = () => { const [id, callback] = [...page.frames][0]; page.frames.delete(id); callback(); };
  step();
  assert.equal(shown(video), true);
  page.drawError = new Error('drawing failed');
  step();
  assert.equal(shown(video), false);
  assert.equal(page.frames.size, 0);
  mirror.destroy();
});
