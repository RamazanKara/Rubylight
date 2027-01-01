// What a player notices in a browser stream that the wire alone does not show: keys that stay
// down, rumble that lasts and input that waits for the next frame.
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { WebIdlGamepad } from './test-gamepad.mjs';
import { createTestServer } from './test-server.mjs';

globalThis.location ??= new URL('http://localhost/');
const server = await createTestServer();
const input = await server.ssrLoadModule('/src/lib/webrtc/input.ts');
const client = await server.ssrLoadModule('/src/lib/webrtc/client.ts');
const access = await server.ssrLoadModule('/src/lib/webrtc/access.ts');
const signalling = await server.ssrLoadModule('/src/lib/webrtc/signalling.ts');
const guest = await server.ssrLoadModule('/src/lib/webrtc/guest.ts');
const gamepad = await server.ssrLoadModule('/src/lib/webrtc/gamepad.ts');
const play = await server.ssrLoadModule('/src/lib/webrtc/play.ts');
const { PadReads } = await server.ssrLoadModule('/src/lib/webrtc/gamepad-loop.ts');
const { onTv } = await server.ssrLoadModule('/src/play/play-input-source.ts');
const typed = await server.ssrLoadModule('/src/lib/webrtc/type-text.ts');
const touchpad = await server.ssrLoadModule('/src/lib/webrtc/trackpad.ts');
const screen = await server.ssrLoadModule('/src/lib/webrtc/screen-pad.ts');
const { createSurfaceInput } = await server.ssrLoadModule('/src/lib/webrtc/surface-input.ts');

const { default: ReplaceCard } = await server.ssrLoadModule('/src/play/PlayReplaceCard.svelte');
const picture = await server.ssrLoadModule('/src/play/play-picture.ts');
const library = await server.ssrLoadModule('/src/play/play-library.ts');
const { default: Library } = await server.ssrLoadModule('/src/play/PlayLibrary.svelte');
const { default: ScreenPadView } = await server.ssrLoadModule('/src/play/PlayScreenPad.svelte');
const { default: TypeText } = await server.ssrLoadModule('/src/play/PlayTypeText.svelte');
const { default: Dock } = await server.ssrLoadModule('/src/play/PlayDock.svelte');
const { default: Stream } = await server.ssrLoadModule('/src/pages/Stream.svelte');
const { render } = await server.ssrLoadModule('svelte/server');

/** A data channel that keeps what was sent. */
const channel = () => ({ readyState: 'open', bufferedAmount: 0, sent: [], send(data) { this.sent.push(JSON.parse(data)); }, close() {} });
const key = (code, down) => ({ v: 1, type: 'key', code, down });
/** Lets mocked time go by in steps, so a timer that sets itself again keeps its pace. */
const pass = (t, ms, step = 10) => {
  for (; ms > 0; ms -= step) t.mock.timers.tick(step);
};

test('a page that holds a key or button says it is there, and stops once it lets go', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const alive = { v: 1, type: 'mouse-move', dx: 0, dy: 0 };
  // The host lets go of everything after two seconds of silence.
  assert.ok(input.HOLD_ALIVE_MS * 3 < 2000);
  const pages = {
    console: new client.ConsoleStream({ on: () => () => {}, onclose: null, closeReason: '' }),
    guest: new guest.GuestStream({ send() {}, close() {} }),
  };
  for (const [name, stream] of Object.entries(pages)) {
    const sent = channel();
    stream.input = sent;
    pass(t, 5000);
    assert.deepEqual(sent.sent, [], `${name}: nothing is held`);

    stream.send({ v: 1, type: 'mouse-button', button: 2, down: true });
    stream.send(key('KeyW', true));
    pass(t, 2000);
    assert.deepEqual(sent.sent.slice(2), Array(4).fill(alive), name);

    // One of the two is still held.
    stream.send(key('KeyW', false));
    sent.sent.length = 0;
    pass(t, input.HOLD_ALIVE_MS);
    assert.deepEqual(sent.sent, [alive], name);

    stream.releaseAll();
    assert.deepEqual(sent.sent.at(-1), { v: 1, type: 'mouse-button', button: 2, down: false }, name);
    sent.sent.length = 0;
    pass(t, 5000);
    assert.deepEqual(sent.sent, [], `${name}: everything was let go`);
  }
});

test('on a Mac, Command lets go of the keys macOS keeps quiet about, and Caps Lock is one press', () => {
  const typed = (appleKeyboard, localKeys) => {
    const sent = [];
    const controls = createSurfaceInput({
      isActive: () => true,
      getSurface: () => undefined,
      getStream: () => ({ send: (message) => sent.push([message.code, message.down]), releaseAll() {} }),
      appleKeyboard, localKeys,
    });
    const press = (code, down) => controls.key({ code, preventDefault() {} }, down);
    return { sent, press, controls };
  };

  const mac = typed(true);
  mac.press('ShiftLeft', true);
  mac.press('KeyA', true);
  mac.press('KeyA', false);
  mac.press('MetaLeft', true);
  mac.press('KeyC', true);
  mac.press('KeyC', true);
  // The browser never says that C went up.
  mac.press('MetaLeft', false);
  assert.deepEqual(mac.sent.slice(-2), [['MetaLeft', false], ['KeyC', false]]);
  assert.equal(mac.sent.filter(([code]) => code === 'ShiftLeft').length, 1, 'Shift is still down');
  assert.equal(mac.sent.filter(([code, down]) => code === 'KeyA' && !down).length, 1, 'A went up once');
  mac.sent.length = 0;
  mac.press('MetaLeft', true);
  mac.press('MetaLeft', false);
  assert.deepEqual(mac.sent, [['MetaLeft', true], ['MetaLeft', false]]);

  // Caps Lock on, then off.
  mac.sent.length = 0;
  mac.press('CapsLock', true);
  mac.press('CapsLock', false);
  assert.deepEqual(mac.sent, [['CapsLock', true], ['CapsLock', false], ['CapsLock', true], ['CapsLock', false]]);

  // What the host already let go of when the page lost the focus is not let go of again.
  mac.press('KeyW', true);
  mac.controls.resetButtons();
  mac.sent.length = 0;
  mac.press('MetaRight', false);
  assert.deepEqual(mac.sent, [['MetaRight', false]]);

  // Command began in the menu. The game gets C, but macOS only reports Command going up.
  const resumed = typed(true, new Set(['MetaLeft']));
  resumed.press('MetaLeft', true); // a repeat after resuming
  resumed.press('KeyC', true);
  resumed.press('MetaLeft', false);
  assert.deepEqual(resumed.sent, [['KeyC', true], ['KeyC', false]]);

  // Everywhere else the browser reports every key itself.
  const other = typed(false);
  other.press('MetaLeft', true);
  other.press('KeyC', true);
  other.press('MetaLeft', false);
  other.press('CapsLock', true);
  assert.deepEqual(other.sent, [['MetaLeft', true], ['KeyC', true], ['MetaLeft', false], ['CapsLock', true]]);
});

test('a rumble lasts until the host changes it, the pad goes or the stream ends', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const motors = () => ({ played: [], stopped: 0, async playEffect(_, effect) { this.played.push([effect.strongMagnitude, effect.duration]); }, async reset() { this.stopped++; } });
  const pads = [{ vibrationActuator: motors() }, { vibrationActuator: motors() }];
  const [first, second] = pads.map((pad) => pad.vibrationActuator);
  const real = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { getGamepads: () => pads } });
  t.after(() => Object.defineProperty(globalThis, 'navigator', real));
  let connected = true;
  const say = (controllerId, strongMagnitude) => gamepad.rumble(JSON.stringify({ v: 2, type: 'rumble', controllerId, strongMagnitude, weakMagnitude: 0 }), () => connected);

  // The host sends a rumble once; each effect is followed by the next before it ends.
  say(0, 0.5);
  pass(t, 4000);
  assert.ok(first.played.length * first.played[0][1] > 4000, `${first.played.length} effects`);
  assert.ok(first.played.every(([strong]) => strong === 0.5));

  // A stronger one takes its place, and the other pad rumbles on its own.
  first.played.length = 0;
  say(0, 1);
  say(1, 0.25);
  pass(t, 2000);
  assert.ok(first.played.every(([strong]) => strong === 1));
  say(0, 0);
  assert.equal(first.stopped, 1);
  first.played.length = 0;
  second.played.length = 0;
  pass(t, 2000);
  assert.deepEqual(first.played, []);
  assert.ok(second.played.length >= 2);

  // Nothing can end it while the connection is down.
  connected = false;
  second.played.length = 0;
  pass(t, 2000);
  assert.deepEqual(second.played, []);
  connected = true;
  pass(t, 1000);
  assert.ok(second.played.length > 0);

  gamepad.stopRumble();
  assert.equal(second.stopped, 1);
  second.played.length = 0;
  pass(t, 2000);
  assert.deepEqual(second.played, []);

  // Out of the game it stops at once, and nothing the host says starts it.
  say(0, 0.5);
  first.stopped = 0;
  first.played.length = 0;
  gamepad.pauseRumble(true);
  assert.equal(first.stopped, 1);
  say(1, 0.75);
  pass(t, 3000);
  assert.deepEqual([first.played, second.played], [[], []]);
  // Back in it the current one goes on, and one that ended meanwhile does not.
  say(0, 0);
  gamepad.pauseRumble(false);
  assert.deepEqual([first.played, second.played.map(([strong]) => strong)], [[], [0.75]]);
  pass(t, 2000);
  assert.ok(second.played.length > 2);

  // A hidden tab lists no pads, also for a moment after the return. The newest level counts, and no timer runs.
  const listed = pads.splice(0);
  gamepad.pauseRumble(true);
  say(1, 0.5);
  say(1, 0.25);
  second.played.length = 0;
  let timers = 0;
  const { setTimeout: mocked } = globalThis;
  globalThis.setTimeout = (...args) => (timers++, mocked(...args));
  pass(t, 60_000);
  globalThis.setTimeout = mocked;
  assert.equal(timers, 0);
  gamepad.pauseRumble(false);
  pads.push(...listed);
  pass(t, 1000);
  assert.ok(second.played.length > 0);
  assert.ok(second.played.every(([strong]) => strong === 0.25));

  // A pad that stays away is forgotten.
  pads.length = 0;
  pass(t, 1000);
  pads.push(...listed);
  second.played.length = 0;
  pass(t, 3000);
  assert.deepEqual(second.played, []);
  gamepad.stopRumble();
});

test('both pages keep the pads still in the menu, behind another window and in a hidden tab', () => {
  for (const [file, when] of [['play/Play.svelte', 'menu || isPlayGamepadPaused'], ['guest/Guest.svelte', 'isGuestGamepadPaused']]) {
    const page = readFileSync(new URL(`./src/${file}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
    assert.ok(page.includes(`pauseRumble(${when}(document.hidden, windowFocused))`), file);
    // Whatever changes the focus says so before anything else.
    const changes = page.match(/^ +windowFocused = .*;\n.*$/gm);
    assert.equal(changes.length, 4, file);
    for (const change of changes) assert.match(change, /syncRumble\(\);$/, file);
  }
  const player = readFileSync(new URL('./src/play/Play.svelte', import.meta.url), 'utf8');
  assert.match(player, /\$effect\(\(\) => \{\s*void menu;\s*syncRumble\(\);/);
});

test('the Stream page offers full screen only where the browser has it', () => {
  // An iPhone's browsers have none, as here: the button did nothing there.
  assert.doesNotMatch(render(Stream).body, /Full screen/);
});

test('a guest’s page waits for the host’s stream as long as the link works, and gives up on a lost connection', () => {
  const none = guest.ending({ type: 'error', code: 'not-streaming', message: 'The host is not streaming right now. This page joins when the stream starts.' });
  const lost = guest.ending({});
  const rejoins = new guest.Rejoins();
  assert.deepEqual([1, 2, 3, 4, 5].map(() => rejoins.next(none)), [5000, 10_000, 20_000, 30_000, 30_000]);
  // An hour before the host starts.
  for (let i = 0; i < 120; i++) assert.equal(rejoins.next(none), 30_000);
  // Then the stream runs, but this guest cannot reach it.
  for (let i = 0; i < guest.LOST_MAX; i++) assert.equal(rejoins.next(lost), 30_000);
  assert.equal(rejoins.next(lost), null);
  // Join again starts over.
  assert.equal(rejoins.next(lost), 5000);
  rejoins.reset();
  assert.equal(rejoins.next(guest.ending({ type: 'ended', reason: 'kicked', message: 'Gone' })), null);
});

test('a second finger neither moves the pointer nor lets go of a drag', (t) => {
  const real = Object.getOwnPropertyDescriptor(globalThis, 'document');
  const surface = { focus() {}, setPointerCapture() {} };
  Object.defineProperty(globalThis, 'document', { configurable: true, writable: true, value: { activeElement: surface } });
  t.after(() => (real ? Object.defineProperty(globalThis, 'document', real) : delete globalThis.document));
  const sent = [];
  const controls = createSurfaceInput({
    isActive: () => true,
    getSurface: () => surface,
    getVideo: () => ({ videoWidth: 1000, videoHeight: 1000 }),
    getVideoRect: () => ({ read: () => ({ left: 0, top: 0, width: 1000, height: 1000 }) }),
    getTargetSize: () => null,
    getPointerLocked: () => false,
    getPointerLockPref: () => false,
    getStream: () => ({ send: (message) => sent.push(message), releaseAll() {} }),
    appleKeyboard: false,
  });
  const touch = (type, finger, clientX, buttons) =>
    controls.pointer({ type, pointerType: 'touch', pointerId: finger, isPrimary: finger === 1, clientX, clientY: 0, buttons, preventDefault() {} });
  touch('pointerdown', 1, 100, 1);
  touch('pointerdown', 2, 900, 1);
  touch('pointermove', 2, 800, 1);
  touch('pointerup', 2, 800, 0);
  touch('pointermove', 1, 200, 1);
  touch('pointerup', 1, 200, 0);
  assert.deepEqual(sent.filter((message) => message.type === 'mouse-position').map((message) => message.x), [0.1, 0.2, 0.2]);
  assert.deepEqual(sent.filter((message) => message.type === 'mouse-button').map((message) => message.down), [true, false]);
  // Nor does a second finger the browser takes away; losing the first one does.
  sent.length = 0;
  const cancel = (finger) => controls.cancelled({ type: 'pointercancel', pointerType: 'touch', pointerId: finger, isPrimary: finger === 1 });
  touch('pointerdown', 1, 100, 1);
  cancel(2);
  assert.deepEqual(sent.filter((message) => message.type === 'mouse-button').map((message) => message.down), [true]);
  cancel(1);
  assert.deepEqual(sent.filter((message) => message.type === 'mouse-button').map((message) => message.down), [true, false]);
  for (const file of ['./src/pages/Stream.svelte', './src/guest/Guest.svelte', './src/play/Play.svelte', './src/work/Work.svelte']) {
    assert.match(readFileSync(new URL(file, import.meta.url), 'utf8'), /onpointercancel=\{surfaceInput\.cancelled\}/, file);
  }
});

test('any finger the browser takes from the touchpad ends its drag', (t) => {
  const page = globalThis.document;
  t.after(() => (page === undefined ? delete globalThis.document : (globalThis.document = page)));
  const surface = { focus() {}, setPointerCapture() {} };
  globalThis.document = { activeElement: surface };
  const sent = [];
  const controls = createSurfaceInput({
    isActive: () => true,
    getSurface: () => surface,
    getVideo: () => ({ videoWidth: 1000, videoHeight: 1000 }),
    getStream: () => ({ send: (message) => sent.push(message), releaseAll() {} }),
    getTrackpad: () => true,
    appleKeyboard: false,
  });
  const touch = (type, finger, timeStamp) =>
    controls.pointer({ type, pointerType: 'touch', pointerId: finger, isPrimary: finger === 1, clientX: 100, clientY: 100, timeStamp, buttons: 1, preventDefault() {} });
  // A tap and a finger down again drags; a second finger joins and the browser takes that one.
  touch('pointerdown', 1, 0);
  touch('pointerup', 1, 50);
  touch('pointerdown', 1, 150);
  touch('pointerdown', 2, 200);
  sent.length = 0;
  controls.cancelled({ type: 'pointercancel', pointerType: 'touch', pointerId: 2, isPrimary: false });
  assert.deepEqual(sent.map((message) => [message.type, message.down]), [['mouse-button', false]]);
  // The finger that stays does nothing more, and the next one is a gesture of its own.
  touch('pointerup', 1, 900);
  assert.equal(sent.length, 1);
});

test('a game’s controller is read every 4 ms, but only what changed is sent', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  let now = 0;
  const step = (ms) => {
    for (; ms > 0; ms -= 1) {
      now += 1;
      t.mock.timers.tick(1);
    }
  };
  t.mock.method(performance, 'now', () => now);
  const stream = Object.assign(Object.create(play.PlayStream.prototype), { control: channel(), pad: channel(), pads: new gamepad.Pads() });
  const pad = new WebIdlGamepad();
  let reads = 0;
  const loop = new PadReads((at) => {
    reads++;
    if (!stream.padsWaiting) stream.pollPads([pad], at);
  }, true);
  loop.run(true);
  loop.run(true);
  step(200);
  assert.equal(reads, 50);
  assert.equal(stream.pad.sent.length, 1, 'a held state is not sent again on every read');
  step(100);
  assert.equal(stream.pad.sent.length, 2, 'the host still hears from a held pad four times a second');

  pad.axes[0] = 0.5;
  step(4);
  assert.equal(stream.pad.sent.at(-1).leftStickX, 0.5, 'a change goes with the next read');

  // A link too slow for this keeps the newest state here instead of a line of old ones.
  stream.pad.bufferedAmount = 200;
  pad.axes[0] = 0.75;
  step(40);
  pad.axes[0] = 1;
  step(40);
  assert.equal(stream.pad.sent.at(-1).leftStickX, 0.5);
  stream.pad.bufferedAmount = 0;
  step(4);
  assert.equal(stream.pad.sent.at(-1).leftStickX, 1);

  loop.run(false);
  reads = 0;
  step(100);
  assert.equal(reads, 0, 'nothing is read once the game no longer has the pads');
});

test('a failed controller read stops the reads until the next frame, and TVs keep to frames', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const told = t.mock.method(console, 'error', () => {});
  let reads = 0;
  const broken = new PadReads(() => {
    reads++;
    throw new Error('blocked');
  }, true);
  broken.run(true);
  pass(t, 100, 1);
  assert.deepEqual([reads, told.mock.callCount()], [1, 1]);
  broken.run(true);
  pass(t, 100, 1);
  assert.equal(reads, 2);

  const tv = new PadReads(() => assert.fail('read between frames'), false);
  tv.run(true);
  pass(t, 100, 1);
  assert.equal(onTv('Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 Chrome/94.0'), true);
  assert.equal(onTv('Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/143.0'), false);
});

test('the player and guest pages read pads between frames only while a game has them', () => {
  const source = (file) => readFileSync(new URL(file, import.meta.url), 'utf8');
  const player = source('./src/play/Play.svelte');
  assert.match(player, /padReads\.run\(phase === 'stream' && !menu && connectedPads > 0\);/);
  assert.match(player, /new PadReads\(\(now\) => \{\s*if \([^)]*phase !== 'stream' \|\| menu \|\| menuPress \|\|[^)]*stream\.padsWaiting\) return;\s*if \(isPlayGamepadPaused\(document\.hidden, windowFocused\)\) return;/);
  const page = source('./src/guest/Guest.svelte');
  assert.match(page, /new PadReads\(\(now\) => \{\s*if \([^{]*stream\.padsWaiting \|\| isGuestGamepadPaused\(document\.hidden, windowFocused\)\) return;/);
  for (const [name, text] of Object.entries({ player, page })) {
    assert.match(text, /\}, !onTv\(/, `${name}: a TV’s browser keeps to frames`);
    assert.ok(text.match(/padReads\.run\(false\);/g).length >= 2, `${name}: the reads stop`);
  }
});

/** A surface that has the focus, and what a page on it sends. */
function focusedSurface(t, pointerLocked, preferLock = pointerLocked) {
  const real = Object.getOwnPropertyDescriptor(globalThis, 'document');
  const surface = { focus() {}, setPointerCapture: t.mock.fn(), requestPointerLock: t.mock.fn() };
  Object.defineProperty(globalThis, 'document', { configurable: true, writable: true, value: { activeElement: surface } });
  t.after(() => (real ? Object.defineProperty(globalThis, 'document', real) : delete globalThis.document));
  const sent = [];
  const controls = createSurfaceInput({
    isActive: () => true,
    getSurface: () => surface,
    getVideo: () => ({ videoWidth: 1000, videoHeight: 1000 }),
    getVideoRect: () => ({ read: () => ({ left: 0, top: 0, width: 1000, height: 1000 }) }),
    getTargetSize: () => null,
    getPointerLocked: () => pointerLocked,
    getPointerLockPref: () => preferLock,
    getStream: () => ({ send: (message) => sent.push(message), releaseAll() {} }),
    appleKeyboard: false,
  });
  return { controls, sent, surface };
}

function assertAbsoluteDrag({ controls, sent, surface }, pointerType, capture) {
  surface.setPointerCapture.mock.resetCalls();
  const event = { pointerType, pointerId: 1, isPrimary: true, clientY: 500, movementX: 8, movementY: -2, preventDefault() {} };
  controls.pointer({ ...event, type: 'pointerdown', buttons: 1, clientX: 250 });
  assert.equal(surface.setPointerCapture.mock.callCount(), capture ? 1 : 0, pointerType);
  controls.pointer({ ...event, type: 'pointermove', buttons: 1, clientX: 750 });
  controls.pointer({ ...event, type: 'pointerup', buttons: 0, clientX: 750 });
  assert.equal(surface.setPointerCapture.mock.callCount(), capture ? 1 : 0, pointerType);
  assert.deepEqual(sent.splice(0), [
    { v: 1, type: 'mouse-position', x: 0.25, y: 0.5 },
    { v: 1, type: 'mouse-button', button: 0, down: true },
    { v: 1, type: 'mouse-position', x: 0.75, y: 0.5 },
    { v: 1, type: 'mouse-position', x: 0.75, y: 0.5 },
    { v: 1, type: 'mouse-button', button: 0, down: false },
  ], pointerType);
}

test('an unlocked mouse drag captures the pointer and sends absolute positions', (t) => {
  const page = focusedSurface(t, false);
  assertAbsoluteDrag(page, 'mouse', true);
  assert.equal(page.surface.requestPointerLock.mock.callCount(), 0);
});

test('with pointer lock preferred only a mouse click requests lock and skips capture', (t) => {
  const page = focusedSurface(t, false, true);
  page.controls.pointer({ type: 'pointerdown', pointerType: 'mouse', buttons: 1, preventDefault() {} });
  assert.equal(page.surface.requestPointerLock.mock.callCount(), 1);
  assert.equal(page.surface.setPointerCapture.mock.callCount(), 0);
  assert.deepEqual(page.sent, []);
  for (const type of ['touch', 'pen']) assertAbsoluteDrag(page, type, true);
  assert.equal(page.surface.requestPointerLock.mock.callCount(), 1);
});

test('while locked, touch and pen still send absolute positions without capture', (t) => {
  const page = focusedSurface(t, true);
  for (const type of ['touch', 'pen']) assertAbsoluteDrag(page, type, false);
  assert.equal(page.surface.requestPointerLock.mock.callCount(), 0);
});

test('the mouse is heard between frames, and none of its motion counts twice', (t) => {
  const { controls, sent, surface } = focusedSurface(t, true);
  const mouse = (type, movementX, buttons = 0) =>
    controls.pointer({ type, pointerType: 'mouse', pointerId: 1, isPrimary: true, movementX, movementY: 0, buttons, preventDefault() {} });
  const moved = () => sent.splice(0).filter((message) => message.type === 'mouse-move').map((message) => message.dx);

  // Only moves contribute motion, even when the browser reports deltas on button events.
  mouse('pointerdown', 5, 1);
  mouse('pointerup', 5);
  assert.equal(surface.setPointerCapture.mock.callCount(), 0);
  assert.deepEqual(sent.splice(0), [
    { v: 1, type: 'mouse-button', button: 0, down: true },
    { v: 1, type: 'mouse-button', button: 0, down: false },
  ]);

  // Firefox before 148: the raw event says nothing of the way, the frame's event does.
  mouse('pointerrawupdate', 0);
  mouse('pointermove', 7);
  assert.deepEqual(moved(), [7]);

  // Everywhere else the frame's event sums up what the raw ones said.
  mouse('pointerrawupdate', 3);
  mouse('pointerrawupdate', 4);
  mouse('pointermove', 7);
  mouse('pointerrawupdate', 0);
  mouse('pointermove', 0);
  assert.deepEqual(moved(), [3, 4]);

  // Buttons stay with the events that are about them.
  mouse('pointerdown', 0, 1);
  mouse('pointerrawupdate', 2, 0);
  mouse('pointermove', 2, 3);
  mouse('pointerup', 0, 0);
  assert.deepEqual(sent.map((m) => (m.type === 'mouse-move' ? m.dx : [m.button, m.down])), [[0, true], 2, [2, true], [0, false], [2, false]]);
});

test('without pointer lock the mouse’s place is told between frames, a finger’s per frame', (t) => {
  const { controls, sent } = focusedSurface(t, false);
  const at = (type, pointerType, clientX) =>
    controls.pointer({ type, pointerType, pointerId: 1, isPrimary: true, clientX, clientY: 0, buttons: 0, preventDefault() {} });
  at('pointerrawupdate', 'mouse', 100);
  at('pointerrawupdate', 'touch', 500);
  at('pointerrawupdate', 'pen', 600);
  at('pointermove', 'touch', 700);
  assert.deepEqual(sent.map((message) => message.x), [0.1, 0.7]);
});

test('motion between frames goes at once, then summed every 4 ms, and waits for a full channel', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  let now = 1000;
  t.mock.method(performance, 'now', () => now);
  const step = (ms) => {
    for (; ms > 0; ms -= 1) {
      now += 1;
      t.mock.timers.tick(1);
    }
  };
  const sent = [];
  let buffered = 0;
  const queue = new input.MoveQueue((message) => sent.push(message.dx ?? message.type), () => buffered, input.motionClock(true));
  const move = (dx) => queue.push({ v: 1, type: 'mouse-move', dx, dy: 0 });

  move(1);
  assert.deepEqual(sent, [1], 'the first motion does not wait');
  // A mouse that reports every millisecond.
  for (let i = 0; i < 40; i++) {
    step(1);
    move(1);
  }
  step(input.RAW_MOTION_MS);
  assert.equal(sent.reduce((sum, dx) => sum + dx), 41, 'nothing is lost');
  assert.ok(sent.length <= 12, `${sent.length} messages`);

  // The last motion before a rest goes by itself, and a button never overtakes motion.
  sent.length = 0;
  step(100);
  move(1);
  move(5);
  queue.push({ v: 1, type: 'mouse-button', button: 0, down: true });
  assert.deepEqual(sent, [1, 5, 'mouse-button']);
  step(100);
  assert.equal(sent.length, 3);

  sent.length = 0;
  buffered = input.MAX_BUFFERED_AMOUNT + 1;
  move(2);
  step(50);
  move(3);
  assert.deepEqual(sent, []);
  buffered = 0;
  step(input.RAW_MOTION_MS);
  assert.deepEqual(sent, [5]);
});

test('each page hears the mouse between frames, and each stream sends it so', () => {
  for (const file of ['./src/pages/Stream.svelte', './src/guest/Guest.svelte', './src/play/Play.svelte']) {
    assert.match(readFileSync(new URL(file, import.meta.url), 'utf8'), /onpointerrawupdate=\{pointer\}/, file);
  }
  for (const file of ['./src/lib/webrtc/client.ts', './src/lib/webrtc/guest.ts']) {
    assert.match(readFileSync(new URL(file, import.meta.url), 'utf8'), /bufferedAmount \?\? 0,\s*motionClock\(\),/, file);
  }
});

/** A signed-in stream to a made-up host: what the page `sent`, and `receive` for what the host says. */
async function connected(t) {
  let socket;
  const globals = {
    WebSocket: class {
      sent = [];
      constructor() { socket = this; }
      send(data) { this.sent.push(JSON.parse(data)); }
      close() {}
    },
    MediaStream: class {},
    RTCRtpReceiver: { getCapabilities: () => ({ codecs: [{ mimeType: 'video/H264' }] }) },
  };
  for (const [name, value] of Object.entries(globals)) {
    const real = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => (real ? Object.defineProperty(globalThis, name, real) : delete globalThis[name]));
  }
  const receive = (message) => socket.onmessage({ data: JSON.stringify({ version: 2, ...message }) });
  const opening = client.ConsoleStream.connect('token', 'wss://pc/api/webrtc/signal');
  socket.protocol = signalling.PROTOCOL;
  socket.onopen();
  receive({ type: 'authenticated' });
  receive({ type: 'capabilities', videoModes: [{ width: 1920, height: 1080, frameRates: [60], codecs: ['h264'], defaultBitrateKbps: 20000 }], extensions: { input: { label: 'input', version: 1, keyboard: true, mouse: true } } });
  const stream = await opening;
  // The socket goes with the test, or a request nobody answered keeps the process for its 60 seconds.
  t.after(() => socket.onclose({ reason: '' }));
  return { stream, sent: socket.sent, receive };
}

test('the play page says what this device may do, and hears when the console changes it', async (t) => {
  const { stream, receive } = await connected(t);
  assert.deepEqual(stream.access, access.UNKNOWN_ACCESS, 'a host that says nothing refuses by itself');
  const watching = { launch: false, keyboard: false, mouse: false, controllers: false };
  const heard = [];
  stream.onaccess = (now) => heard.push(now);
  receive({ type: 'capabilities', extensions: { access: watching } });
  assert.deepEqual([stream.access, heard], [watching, [watching]]);

  assert.equal(access.droppedControls(access.UNKNOWN_ACCESS), '');
  assert.match(access.droppedControls(watching), /^The PC takes no input from this device\. You can change that /);
  assert.match(access.droppedControls({ ...watching, mouse: true, controllers: true }), /^The PC takes no keyboard input from this device\. You can change that /);

  const app = { id: '1', title: 'Portal 2', artworkAvailable: false, running: false };
  const show = (locked) => render(Library, { props: { apps: [app], covers: {}, loading: false, locked, onstart() {} } }).body;
  assert.ok(show(access.HOW_TO_PLAY).includes(access.HOW_TO_PLAY));
  assert.match(show(access.HOW_TO_PLAY), /aria-disabled="true"/);
  assert.doesNotMatch(show(access.HOW_TO_PLAY), /Ready to play/);
  assert.match(show(''), /Ready to play/);
  assert.doesNotMatch(show(''), /aria-disabled/);

  const dock = { title: 'Portal 2', picture: '', muted: false, stats: false, fullscreen: false, canFullscreen: false, source: 'touch' };
  const menu = (props) => render(Dock, { props: { ...dock, ...props } }).body;
  const all = { ontrackpad() {}, onscreenpad() {} };
  assert.match(menu(all), />Trackpad<[\s\S]*>On-screen controls</);
  assert.doesNotMatch(menu({ dropped: access.droppedControls(watching) }), />Trackpad<|>On-screen controls</);
  assert.ok(menu({ dropped: access.droppedControls(watching) }).includes('The PC takes no input from this device.'));

  // The host's own words, and the name the console gives the choice.
  assert.ok(rustText('webrtc/src/session/actor.rs').includes(`"${access.MAY_NOT_START}"`));
  assert.match(readFileSync(new URL('./src/components/devices/access.ts', import.meta.url), 'utf8'), /label: 'Play games'/);
  const page = readFileSync(new URL('./src/play/Play.svelte', import.meta.url), 'utf8');
  assert.match(page, /\|\| !access\.launch\) return;\r?\n    streamAccess = access;/);
});

test('a start that was stopped cannot fail the one after it', async (t) => {
  const { stream, sent, receive } = await connected(t);
  const choice = { codec: 'h264', width: 1920, height: 1080, fps: 60 };
  const begin = (app) => stream.start(app, choice, { play: async () => {}, srcObject: null }, () => {});
  const refuse = (message) => receive({ type: 'error', requestType: 'start-session', code: 'internal-error', message });

  // The host still launches the first game when the player stops it and picks another.
  const first = begin('1');
  stream.disconnect();
  await assert.rejects(first, /The stream was stopped/);
  const second = begin('2');
  refuse('The first game did not start');
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(sent.at(-1).type, 'start-session', 'the second start goes on');
  refuse('The second game did not start');
  await assert.rejects(second, /The second game did not start/);
  assert.equal(sent.at(-1).type, 'stop-session');
});

test('of two reconnect offers only the newest is answered', async () => {
  const ANSWER = 'v=0\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 stereo=1;sprop-stereo=1\r\n';
  const peer = (onanswer) => ({
    localDescription: null,
    async setRemoteDescription({ sdp }) { this.remote = sdp; },
    async createAnswer() {
      onanswer(this.remote);
      return { type: 'answer', sdp: `${ANSWER}a=x-for:${this.remote.trim()}\r\n` };
    },
    async setLocalDescription(description) { this.localDescription = description; },
    close() {},
  });
  const pages = {
    console: (pc, sent) => {
      const stream = new client.ConsoleStream({ on: () => () => {}, closed: false, closeReason: '', send: (type, fields) => sent.push({ type, ...fields }) });
      Object.assign(stream, { pc, sessionId: 7 });
      return (sdp) => stream.renegotiate(pc, 7, sdp);
    },
    guest: (pc, sent) => {
      const stream = new guest.GuestStream({ send: (data) => sent.push(JSON.parse(data)), close() {} });
      Object.assign(stream, { pc });
      return (sdp) => stream.renegotiate(sdp);
    },
  };
  for (const [name, page] of Object.entries(pages)) {
    const sent = [];
    let late;
    // The second offer arrives while the browser works on the first, the last two together.
    const pc = peer((remote) => remote === 'first' && (late = offer('second')));
    const offer = page(pc, sent);
    await offer('first');
    await late;
    assert.deepEqual(sent.map((m) => [m.type, /x-for:(\w+)/.exec(m.sdp)[1]]), [['answer', 'second']], name);
    await Promise.all([offer('third'), offer('fourth')]);
    assert.deepEqual(sent.map((m) => /x-for:(\w+)/.exec(m.sdp)[1]), ['second', 'fourth'], name);
  }
});

test('a pad the PC had no room for is offered again until it has', () => {
  const pads = new gamepad.Pads();
  const pad = new WebIdlGamepad({ index: 1 });
  const announced = [];
  for (let now = 0; now <= 3 * gamepad.ANNOUNCE_MS; now += 100) {
    for (const message of pads.poll([pad], now).control) announced.push([now, message]);
  }
  assert.deepEqual(announced.map(([now]) => now), [0, 2000, 4000, 6000]);
  // Word for word the same: the host takes a different announcement for another pad.
  for (const [, message] of announced) assert.deepEqual(message, gamepad.connectedMessage(pad));
});

test('two Shift keys held together do not leave one down', () => {
  const sent = [];
  const localKeys = new Set();
  const controls = createSurfaceInput({
    isActive: () => true,
    localKeys,
    getStream: () => ({ send: (message) => sent.push([message.code, message.down]), releaseAll() {} }),
    appleKeyboard: false,
  });
  const press = (code, down, shiftKey) => {
    sent.length = 0;
    controls.key({ code, shiftKey, preventDefault() {} }, down);
    return [...sent];
  };
  press('ShiftLeft', true, true);
  press('ShiftRight', true, true);
  // Windows is silent about the first one let go; the browser says no Shift is down any more.
  assert.deepEqual(press('ShiftRight', false, false), [['ShiftRight', false], ['ShiftLeft', false]]);
  // Where each key is reported, the other one stays down.
  press('ShiftLeft', true, true);
  press('ShiftRight', true, true);
  assert.deepEqual(press('ShiftRight', false, true), [['ShiftRight', false]]);
  assert.deepEqual(press('KeyA', true, true), [['KeyA', true]]);
  assert.deepEqual(press('ShiftLeft', false, false), [['ShiftLeft', false]]);

  // Right Shift began in the menu. The only release Windows reports must let go of Left Shift.
  localKeys.add('ShiftRight');
  assert.deepEqual(press('ShiftRight', true, true), []);
  assert.deepEqual(press('ShiftLeft', true, true), [['ShiftLeft', true]]);
  assert.deepEqual(press('ShiftRight', false, false), [['ShiftLeft', false]]);
});

test('the press that closes the stream menu is not the game’s', () => {
  const page = readFileSync(new URL('./src/play/Play.svelte', import.meta.url), 'utf8');
  const closeMenu = page.slice(page.indexOf('function closeMenu()'), page.indexOf('function disconnect()'));
  assert.match(closeMenu, /menuPress = connectedPads > 0;/);
  const loop = page.slice(page.indexOf('function loop('));
  // Let go for the game until every button is up, on frames and between them (see above).
  assert.match(
    loop,
    /if \(menuPress\) menuPress = pads\.some\(\(p\) => p\?\.buttons\.some\(\(button\) => button\.pressed\)\);\s*if \(phase === 'stream'\) stream\.pollPads\(pads, now, paused \|\| menuPress\);/,
  );
});

/** The sentences of a Rust source file, to hold the pages to the host's own words. */
const rustText = (path) => readFileSync(new URL(`../host/${path}`, import.meta.url), 'utf8');

/** Starts game 2 on a made-up host, and answers what the start asks. */
async function switching(t) {
  const { stream, sent, receive } = await connected(t);
  const choice = { codec: 'h264', width: 1920, height: 1080, fps: 60 };
  const said = [];
  const game = (id, title, running = false) => ({ id, title, artworkAvailable: false, running });
  return {
    stream, sent, receive, said, game,
    begin: (quits, pauseAndPlay) => stream.start('2', choice, { play: async () => {}, srcObject: null }, (text) => said.push(text), { quits: typeof quits === 'string' ? game(quits, 'First', true) : quits, pauseAndPlay }),
    /** The host's list, and what the page asks for once it has read it. */
    list: async (...apps) => {
      assert.equal(sent.at(-1).type, 'get-apps');
      receive({ type: 'apps', apps });
      await new Promise((resolve) => setTimeout(resolve, 0));
      return sent.at(-1);
    },
    refuse: (requestType, message) => receive({ type: 'error', requestType, code: 'session-active', message }),
  };
}
/** A start that waits for an answer it never gets fails at once, not after the page's two minutes. */
const ANSWERED = { timeout: 5000 };
const failure = (start) => start.then(() => assert.fail('it started'), (error) => error);

test('a game that is in the way quits only after the player agreed', ANSWERED, async (t) => {
  const { begin, list, refuse, receive, sent, said, game } = await switching(t);
  // The first try never quits anything: a co-op game may start beside the running one.
  const plain = begin();
  assert.equal(sent.at(-1).type, 'start-session');
  refuse('start-session', client.ANOTHER_GAME_RUNS);
  const refused = await failure(plain);
  const running = game('1', 'Portal 2', true);
  const wanted = game('2', 'Skybound');
  assert.equal(client.inTheWay(refused, [wanted, running], wanted), running);
  // Another device streams the wanted game itself, nothing runs any more, or it failed for another reason.
  assert.equal(client.inTheWay(refused, [{ ...wanted, running: true }], wanted), null);
  assert.equal(client.inTheWay(refused, [wanted], wanted), null);
  assert.equal(client.inTheWay(new signalling.SignallingError(client.ANOTHER_GAME_RUNS, 'internal-error'), [wanted, running], wanted), null);

  // Agreed: the host quits the other game first, and says so when it could not.
  const replaced = begin('1');
  const request = await list(running, wanted);
  assert.deepEqual([request.type, request.appId], ['switch-session', '2']);
  assert.equal(said.at(-1), 'Quitting the running game…');
  receive({ type: 'host-session-status', state: 'switching' });
  receive({ type: 'host-session-status', state: 'starting' });
  assert.equal(said.at(-1), 'Starting the app…');
  receive({ type: 'host-session-status', state: 'failed', message: 'The previous stream did not stop in time' });
  await assert.rejects(replaced, /The previous stream did not stop in time/);

  const body = render(ReplaceCard, { props: { next: 'Skybound', running: 'Portal 2', onkeep() {}, onreplace() {} } }).body;
  assert.match(body, /Quit Portal 2 and start Skybound\?/);
  assert.match(body, /Unsaved progress may be lost/);
  // The focus goes to the first button, which must not be the one that quits a game.
  assert.match(body, /<button class="action[^"]*" data-nav[^>]*>Back to games<[\s\S]*data-nav[^>]*>Quit game</);
});

test('after a failed switch the next start gets its own offer', ANSWERED, async (t) => {
  const { begin, list, receive, game } = await switching(t);
  for (const quits of [undefined, '1']) {
    const failed = begin('1');
    assert.equal((await list(game('1', 'Portal 2', true))).type, 'switch-session');
    receive({ type: 'host-session-status', state: 'failed', message: 'The host is busy; try again shortly' });
    await assert.rejects(failed, /The host is busy/);
    const next = begin(quits);
    if (quits) await list(game('1', 'Portal 2', true));
    // The offer reaches this start: it goes on to the connection, which Node does not have.
    receive({ type: 'offer', sessionId: 's', sdp: 'v=0' });
    await assert.rejects(next, /RTCPeerConnection/);
  }
});

test('the page asks about quitting only where quitting helps, and shows every other refusal', ANSWERED, async (t) => {
  const { begin, list, refuse, game } = await switching(t);
  const running = game('1', 'Portal 2', true);
  const wanted = game('2', 'Skybound');
  const launch = rustText('stream/src/launch.rs');
  assert.ok(launch.includes(`"${client.ANOTHER_GAME_RUNS}"`), 'the host still says it in these words');
  const actor = rustText('webrtc/src/session/actor.rs');

  // The host refuses the switch itself: the same question again would lead nowhere.
  const others = "Another device's game is running";
  assert.ok(actor.includes(`"${others}"`));
  const switched = begin('1');
  await list(running, wanted);
  refuse('switch-session', others);
  const refused = await failure(switched);
  assert.equal(refused.message, others, 'the player reads why');
  assert.equal(client.inTheWay(refused, [wanted, running], wanted), null);

  // Quitting the PC's game does not end a co-op session or another device's stream.
  const device = 'Another device is streaming over WebRTC';
  assert.ok(launch.includes(`"${device}"`));
  for (const words of [device, 'The co-op helper is running Racer for a co-op session; it runs one game at a time. End it in the web console first']) {
    assert.equal(client.inTheWay(new signalling.SignallingError(words, 'session-active'), [wanted, running], wanted), null, words);
  }

  // Once the pages translate what the host says, the comparison needs the host's English back.
  if (existsSync(new URL('./src/lib/i18n.ts', import.meta.url))) {
    assert.match(readFileSync(new URL('./src/lib/webrtc/client.ts', import.meta.url), 'utf8'), /sourceText\(error\.message\) !== ANOTHER_GAME_RUNS/);
  }
});

test('yes quits the game the question named, never one that was started since', ANSWERED, async (t) => {
  const { begin, list, refuse, sent, game } = await switching(t);
  const portal = game('1', 'Portal 2');
  const wanted = game('2', 'Skybound');
  const racer = game('3', 'Racer', true);
  const start = begin('1');
  // Portal 2 was quit long ago and Racer runs: nothing quits, and the next question names Racer.
  assert.equal((await list(portal, wanted, racer)).type, 'start-session');
  refuse('start-session', client.ANOTHER_GAME_RUNS);
  assert.equal(client.inTheWay(await failure(start), [portal, wanted, racer], wanted), racer);

  // Nothing runs any more: a plain start.
  const free = begin('1');
  assert.equal((await list(portal, wanted)).type, 'start-session');
  refuse('start-session', 'Another device is streaming over WebRTC');
  await failure(free);

  // Without a list nothing quits either.
  const blind = begin('1');
  const before = sent.length;
  refuse('get-apps', 'This device may not list applications');
  await assert.rejects(blind, /may not list/);
  assert.deepEqual(sent.slice(before).map((message) => message.type), ['stop-session']);

  // Both pages say which game the player agreed to.
  assert.match(readFileSync(new URL('./src/play/Play.svelte', import.meta.url), 'utf8'), /start\(replacing\.app, true, gesture, replacing\.running\)/);
  assert.match(readFileSync(new URL('./src/pages/Stream.svelte', import.meta.url), 'utf8'), /if \(agreed && [^)]*\) void start\(app, running\);/);
});

test('a held Enter or OK presses Enter on the PC once', () => {
  const pressed = (over, inField = true, text = '') => typed.panelKey({ key: 'Enter', keyCode: 13, isComposing: false, repeat: false, shiftKey: false, ...over }, inField, text);
  assert.equal(pressed({}, true, 'hello'), 'send');
  // The field is empty after the first press, or was from the start when OK opened it.
  assert.equal(pressed({ repeat: true }), 'nothing');
  assert.equal(pressed({}), 'enter', 'pressed anew');
  // On a button the browser clicks for each repeat, so those are taken from it too.
  assert.equal(pressed({}, false), null);
  assert.equal(pressed({ repeat: true }, false), 'nothing');
  assert.equal(pressed({ shiftKey: true }, true, 'a'), null, 'a new line in the field');
  assert.equal(pressed({ isComposing: true }, true, 'a'), null);
  assert.equal(pressed({ keyCode: 229 }, true, 'a'), null, 'Safari ends the composition first');
  assert.equal(pressed({ key: 'Escape', keyCode: 27 }), 'close');
  assert.equal(pressed({ key: 'a', keyCode: 65 }), null);
});

test('typed and pasted text reaches the PC in order, in parts the host takes', (t) => {
  const text = (value) => ({ v: 1, type: 'text', text: value });
  const press = (code) => [key(code, true), key(code, false)];
  assert.deepEqual(typed.textMessages('Grüße\tan\r\nalle\n'), [text('Grüße'), ...press('Tab'), text('an'), ...press('Enter'), text('alle'), ...press('Enter')]);
  assert.deepEqual(typed.textMessages('a\u0000\u001b[31mb\u007f'), [text('a[31mb')], 'control characters press nothing');
  assert.deepEqual(typed.textMessages(''), []);
  // The host counts characters, not UTF-16 units, and refuses a 33rd.
  const smile = String.fromCodePoint(0x1f600);
  assert.deepEqual(typed.textMessages(smile.repeat(33)), [text(smile.repeat(32)), text(smile)]);
  const rust = readFileSync(new URL('../core/session/src/webrtc/input.rs', import.meta.url), 'utf8');
  assert.match(rust, new RegExp(`MAX_TEXT_CHARS: usize = ${typed.MAX_TEXT_CHARS};`));

  // A long text goes in parts, and a key pressed meanwhile waits for its turn.
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const sent = [];
  const queue = new typed.TextQueue((message) => sent.push(message));
  queue.text('x'.repeat(typed.MAX_TYPED_CHARS));
  queue.key('Enter');
  assert.ok(sent.length < 64, `${sent.length} at once`);
  pass(t, 1000);
  assert.equal(sent.filter((message) => message.type === 'text').map((message) => message.text).join('').length, typed.MAX_TYPED_CHARS);
  assert.deepEqual(sent.slice(-2), press('Enter'));
});

test('the field for text is offered where it can send, and every part of it can be reached', () => {
  const dock = { title: 'Portal 2', picture: '', muted: false, stats: false, fullscreen: false, canFullscreen: false, source: 'touch' };
  assert.match(render(Dock, { props: { ...dock, ontype() {} } }).body, /data-nav[^>]*>(?:(?!<\/button>)[\s\S])*>Type text</);
  assert.doesNotMatch(render(Dock, { props: dock }).body, /Type text/, 'not before the stream runs');
  const body = render(TypeText, { props: { send() {}, onclose() {} } }).body;
  assert.match(body, /<textarea data-nav[^>]*aria-label="Text for the PC"/);
  for (const label of ['Send', 'Enter', 'Backspace', 'Back to game']) assert.match(body, new RegExp(`data-nav[^>]*>${label}<`));
  // A guest gets it only with an invite for the keyboard, and the game no keys while it is open.
  const page = readFileSync(new URL('./src/guest/Guest.svelte', import.meta.url), 'utf8');
  assert.match(page, /\{#if typing\}<Button icon="keyboard" onclick=\{write\}>Type text</);
  assert.match(page, /isActive: \(\) => phase === 'streaming' && typing && !writing/);
});

test('the player’s bitrate is what the host is asked for, and automatic follows the resolution', async (t) => {
  const { stream, sent, receive } = await connected(t);
  const choice = { codec: 'h264', width: 1920, height: 1080, fps: 60 };
  for (const [bitrateKbps, asked] of [[undefined, 20000], [50000, 50000]]) {
    const start = stream.start('1', { ...choice, bitrateKbps }, { play: async () => {}, srcObject: null }, () => {});
    assert.equal(sent.at(-1).video.bitrateKbps, asked);
    receive({ type: 'error', requestType: 'start-session', code: 'internal-error', message: 'No' });
    await assert.rejects(start);
  }

  // What the page offers is in the host's list and its accepted range (capabilities.rs).
  const rust = readFileSync(new URL('../core/session/src/webrtc/capabilities.rs', import.meta.url), 'utf8');
  const offered = rust.match(/SELECTABLE_BITRATES_KBPS: \[u32; 11\] = \[([^\]]*)\]/)[1].split(',').map((n) => Number(n.replaceAll('_', ''))).filter(Boolean);
  const options = [{ ...choice, frameRates: [60], bitrateKbps: 20000 }];
  const shown = picture.bitrateOptionsFor(offered, options, choice);
  assert.deepEqual(shown[0], { kbps: 0, label: 'Automatic (20 Mbps)' });
  assert.deepEqual(shown.slice(1).map((item) => item.kbps), [10000, 15000, 20000, 30000, 50000, 80000, 100000]);
  assert.deepEqual(picture.bitrateOptionsFor(undefined, options, choice), [], 'a host that lists none');
  assert.deepEqual(picture.bitrateOptionsFor([30000], options, choice).map((item) => item.kbps), [0, 30000]);

  const items = new Map();
  const store = { getItem: (k) => items.get(k) ?? null, setItem: (k, v) => items.set(k, v), removeItem: (k) => items.delete(k) };
  picture.saveBitrate(50000, store);
  assert.equal(picture.loadSavedBitrate(store), 50000);
  picture.saveBitrate(0, store);
  assert.equal(items.size, 0);
  store.setItem(picture.BITRATE_KEY, '999999');
  assert.equal(picture.loadSavedBitrate(store), 0, 'a bitrate the host would refuse is not kept');

  const dock = { title: 'Portal 2', picture: '', muted: false, stats: false, fullscreen: false, canFullscreen: false, source: 'xbox' };
  const body = render(Dock, { props: { ...dock, bitrates: shown, bitrate: 30000, onbitrate() {} } }).body;
  assert.match(body, /aria-label="Bitrate in Mbps"/);
  assert.match(body, /data-nav[^>]*aria-pressed="true"[^>]*>30</);
});

test('a finger on the trackpad moves, clicks, right-clicks, scrolls and drags', () => {
  const did = [];
  const pad = new touchpad.Trackpad({
    move: (dx, dy) => did.push(['move', dx, dy]),
    scroll: (dx, dy) => did.push(['scroll', dx, dy]),
    button: (button, down) => did.push([down ? 'down' : 'up', button]),
  });
  const done = () => did.splice(0);

  pad.down(1, 100, 100, 0);
  pad.move(1, 100.4, 100, 100);
  assert.deepEqual(done(), [], 'less than a pixel is kept');
  pad.move(1, 101.2, 98, 200);
  assert.deepEqual(done(), [['move', 1, -2]]);
  pad.up(1, 1000);
  assert.deepEqual(done(), [], 'a slow touch is no tap');

  pad.down(2, 100, 100, 2000);
  pad.up(2, 2100);
  assert.deepEqual(done(), [['down', 0], ['up', 0]]);
  // Down again at once: a drag, which a second finger neither ends nor turns into scrolling.
  pad.down(3, 110, 100, 2300);
  pad.move(3, 140, 100, 2310);
  pad.down(4, 300, 300, 2320);
  pad.move(4, 300, 360, 2330);
  pad.up(4, 2340);
  assert.deepEqual(done(), [['down', 0], ['move', 72, 0]]);
  pad.up(3, 2400);
  assert.deepEqual(done(), [['up', 0]]);

  pad.down(5, 100, 100, 5000, true);
  pad.down(6, 200, 100, 5010);
  pad.up(5, 5100);
  pad.move(6, 205, 100, 5110);
  pad.up(6, 5120);
  assert.deepEqual(done(), [['down', 2], ['up', 2]], 'two fingers right-click, and the last one lifted moves nothing');

  pad.down(7, 100, 100, 6000);
  pad.down(8, 200, 100, 6000);
  pad.move(7, 100, 130, 6020);
  pad.move(8, 200, 130, 6020);
  pad.up(7, 6100);
  pad.up(8, 6100);
  assert.deepEqual(done(), [['scroll', -0, -120], ['scroll', -0, -120]], 'the page follows the fingers, and no click comes after');

  // The browser takes the finger away in a drag: the button goes up, and nothing is clicked.
  pad.down(9, 0, 0, 7000);
  pad.up(9, 7010);
  pad.down(9, 0, 0, 7100);
  pad.cancel();
  pad.up(9, 7110);
  assert.deepEqual(done(), [['down', 0], ['up', 0], ['down', 0], ['up', 0]]);
  // A finger lifted unseen does not make the next one the second.
  pad.down(10, 0, 0, 8000, true);
  pad.down(11, 0, 0, 9000, true);
  pad.up(11, 9010);
  assert.deepEqual(done(), [['down', 0], ['up', 0]]);
});

test('fingers are a trackpad only where the player turned it on, and never the mouse’s place', (t) => {
  const real = Object.getOwnPropertyDescriptor(globalThis, 'document');
  const surface = { focus() {}, setPointerCapture() {} };
  Object.defineProperty(globalThis, 'document', { configurable: true, writable: true, value: { activeElement: surface } });
  t.after(() => (real ? Object.defineProperty(globalThis, 'document', real) : delete globalThis.document));
  const sent = [];
  let on = true;
  const controls = createSurfaceInput({
    isActive: () => true,
    getSurface: () => surface,
    getVideo: () => ({ videoWidth: 1000, videoHeight: 1000 }),
    getVideoRect: () => ({ read: () => ({ left: 0, top: 0, width: 1000, height: 1000 }) }),
    getTargetSize: () => null,
    getTrackpad: () => on,
    getPointerLocked: () => false,
    getPointerLockPref: () => false,
    getStream: () => ({ send: (message) => message && sent.push(message), releaseAll() {} }),
    appleKeyboard: false,
  });
  const at = (type, clientX, timeStamp, pointerType = 'touch') =>
    controls.pointer({ type, pointerType, pointerId: 1, isPrimary: true, clientX, clientY: 0, buttons: type === 'pointerup' ? 0 : 1, timeStamp, preventDefault() {} });
  at('pointerdown', 100, 0);
  at('pointerup', 100, 50);
  at('pointerdown', 100, 100);
  at('pointermove', 110, 200);
  controls.pressed(0);
  assert.deepEqual(sent.splice(0).map(({ type, dx, down }) => [type, dx ?? down]), [
    ['mouse-button', true], ['mouse-button', false], ['mouse-button', true], ['mouse-move', 10], ['mouse-button', false],
  ]);
  // A pen keeps its place, and so does a finger once it is off again.
  at('pointerdown', 500, 1000, 'pen');
  at('pointerup', 500, 1050, 'pen');
  on = false;
  at('pointerdown', 500, 2000);
  assert.deepEqual(sent.map((message) => message.type), ['mouse-position', 'mouse-button', 'mouse-position', 'mouse-button', 'mouse-position', 'mouse-button']);

  const dock = { title: 'Portal 2', picture: '', muted: false, stats: false, fullscreen: false, canFullscreen: false, ontrackpad() {} };
  assert.match(render(Dock, { props: { ...dock, source: 'touch' } }).body, />Trackpad</);
  assert.doesNotMatch(render(Dock, { props: { ...dock, source: 'mouse' } }).body, />Trackpad</);
});

test('the play page finds a game by its name and shows the last played ones first', () => {
  const app = (id, title, running = false) => ({ id, title, artworkAvailable: false, running });
  const apps = [app('1', 'Astro Bot'), app('2', 'Pokémon Violet'), app('3', 'Portal 2'), app('4', 'The Portal Chronicles', true)];
  const ids = (list) => list.map((entry) => entry.id).join('');
  assert.equal(ids(library.recentFirst(apps, [])), '4123');
  assert.equal(ids(library.recentFirst(apps, ['3', '9', '4', '2'])), '4321');
  assert.equal(ids(apps), '1234', 'the PC’s list itself stays');

  assert.equal(ids(library.matching(apps, 'pokemon')), '2');
  assert.equal(ids(library.matching(apps, ' PORTAL  chron ')), '4');
  assert.equal(ids(library.matching(apps, '  ')), '1234');
  assert.equal(ids(library.matching(apps, 'zelda')), '');

  const items = new Map();
  const store = { getItem: (k) => items.get(k) ?? null, setItem: (k, v) => items.set(k, v) };
  for (const id of ['1', '2', '1']) library.savePlayed(id, store);
  assert.deepEqual(library.loadRecent(store), ['1', '2']);
  for (let id = 0; id < 100; id++) library.savePlayed(`${id}`, store);
  assert.equal(library.loadRecent(store).length, 24);
  for (const broken of ['{', '{"a":1}', '[1,null]']) {
    items.set(library.RECENT_KEY, broken);
    assert.deepEqual(library.loadRecent(store), [], broken);
  }

  const many = Array.from({ length: library.SEARCH_FROM }, (_, i) => app(`${i}`, `Game ${i}`));
  const show = (list) => render(Library, { props: { apps: list, covers: {}, loading: false, onstart() {} } }).body;
  assert.match(show(many), /<input type="search" data-nav[^>]*aria-label="Search games"/);
  assert.doesNotMatch(show(many.slice(1)), /type="search"/);
  // The page opens on a game: a field in focus would bring up the keyboard of a phone or TV.
  const page = readFileSync(new URL('./src/play/Play.svelte', import.meta.url), 'utf8');
  assert.match(page, /querySelector<HTMLElement>\('\[data-nav\]:not\(input\)'\)\?\.focus\(\);/);
});

test('the menu presses the keys a player’s own computer keeps, and full screen hands them over', async (t) => {
  assert.deepEqual(input.chordMessages(['ControlLeft', 'ShiftLeft', 'Escape']), [
    key('ControlLeft', true), key('ShiftLeft', true), key('Escape', true),
    key('Escape', false), key('ShiftLeft', false), key('ControlLeft', false),
  ]);
  // The host drops a code its table does not have.
  const rust = readFileSync(new URL('../core/session/src/webrtc/input.rs', import.meta.url), 'utf8');
  for (const code of input.CHORDS.flatMap((chord) => chord.codes)) assert.ok(rust.includes(`"${code}"`), code);

  const dock = { title: 'Portal 2', picture: '', muted: false, stats: false, fullscreen: false, canFullscreen: false, source: 'touch' };
  const body = render(Dock, { props: { ...dock, onchord() {} } }).body;
  for (const { name } of input.CHORDS) assert.ok(body.includes(`>${name}</button>`), name);
  assert.doesNotMatch(render(Dock, { props: dock }).body, />Alt\+Tab</, 'not before the stream runs');

  const real = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  t.after(() => Object.defineProperty(globalThis, 'navigator', real));
  const locked = [];
  const pretend = (value) => Object.defineProperty(globalThis, 'navigator', { configurable: true, value });
  pretend({ keyboard: { lock: async (...keys) => void locked.push(keys) } });
  await input.lockKeyboard(true);
  await input.lockKeyboard(false);
  assert.deepEqual(locked, [[], [['Escape']]]);
  pretend({ keyboard: { lock: () => Promise.reject(new Error('no')) } });
  await input.lockKeyboard(true);
  pretend({});
  assert.equal(input.lockKeyboard(true), undefined, 'Firefox and Safari');
  // A guest who may not type keeps the keys on their own computer.
  assert.match(readFileSync(new URL('./src/guest/Guest.svelte', import.meta.url), 'utf8'), /lockKeyboard\(typing\)/);
});

test('fingers on the on-screen controls make one standard pad', () => {
  const pad = new screen.ScreenPad();
  const box = { left: 100, top: 100, width: 100, height: 100 };
  const pressed = () => pad.snapshot().buttons.flatMap((button, index) => (button.pressed ? [index] : []));
  assert.deepEqual([pad.snapshot().buttons.length, pad.snapshot().axes.length, pad.snapshot().mapping], [17, 4, 'standard']);

  // Thumbs on both sides at once, each finger its own.
  pad.down(1, { stick: 'left' }, box, 150, 150, 0);
  pad.down(2, { button: 0 }, box, 150, 150, 10);
  pad.down(3, { button: 7 }, box, 150, 150, 20);
  assert.equal(pad.move(1, 200, 150), true);
  assert.deepEqual([pad.snapshot().axes, pressed()], [[1, 0, 0, 0], [0, 7]]);
  // Past the rim it stays on the circle, whichever way.
  pad.move(1, 450, 450);
  const [x, y] = pad.snapshot().axes;
  assert.ok(Math.abs(Math.hypot(x, y) - 1) < 1e-9 && Math.abs(x - y) < 1e-9);
  pad.up(2);
  assert.deepEqual(pressed(), [7]);
  pad.up(1);
  assert.deepEqual(pad.snapshot().axes, [0, 0, 0, 0]);
  assert.equal(pad.move(1, 0, 0), false, 'a lifted finger holds nothing');
  pad.reset();
  assert.deepEqual(pressed(), []);

  // The D-pad has a dead middle, four ways and four diagonals, and follows a sliding thumb.
  pad.down(4, { dpad: true }, box, 152, 150, 1000);
  assert.deepEqual(pressed(), []);
  for (const [px, py, ways] of [[150, 110, [12]], [185, 115, [12, 15]], [190, 150, [15]], [150, 190, [13]], [115, 185, [13, 14]]]) {
    pad.move(4, px, py);
    assert.deepEqual(pressed(), ways, `${px},${py}`);
  }
  pad.up(4);

  // A second touch at once clicks the stick for as long as the finger stays.
  for (const [at, clicked] of [[2000, []], [2200, [11]], [2300, []], [3000, []]]) {
    pad.down(5, { stick: 'right' }, box, 150, 150, at);
    assert.deepEqual(pressed(), clicked, `${at}`);
    pad.up(5);
  }
});

test('the on-screen controls are one more pad on the PC, whatever the real ones do', () => {
  const stream = Object.create(play.PlayStream.prototype);
  Object.assign(stream, { control: channel(), pad: channel(), pads: new gamepad.Pads(), screenPad: new gamepad.Pads() });
  const fingers = new screen.ScreenPad();
  const real = { index: 0, id: 'Xbox', mapping: 'standard', buttons: [], axes: [] };
  stream.pollPads([real], 0);
  stream.sendScreenPad(fingers.snapshot(), 0);
  // The browser's own pads never unplug it, nor it them.
  stream.pollPads([real], 10);
  stream.sendScreenPad(fingers.snapshot(), 200);
  assert.deepEqual(stream.control.sent.map((message) => [message.type, message.controllerId]), [['gamepad-connected', 0], ['gamepad-connected', screen.SCREEN_PAD_ID]]);
  // A touch is a new state at once, and a still finger is told again before the host lets go.
  const before = stream.pad.sent.length;
  fingers.down(1, { button: 0 }, { left: 0, top: 0, width: 1, height: 1 }, 0, 0, 0);
  stream.sendScreenPad(fingers.snapshot(), 210);
  assert.equal(stream.pad.sent.at(-1).buttons, 1);
  stream.sendScreenPad(fingers.snapshot(), 210 + 2 * screen.SCREEN_PAD_ALIVE_MS);
  assert.equal(stream.pad.sent.length, before + 2);
  stream.sendScreenPad(null, 1000);
  assert.deepEqual([stream.control.sent.at(-1).type, stream.control.sent.at(-1).controllerId], ['gamepad-disconnected', screen.SCREEN_PAD_ID]);

  // The guest page sends it only with an invite for a controller.
  const visitor = Object.create(guest.GuestStream.prototype);
  Object.assign(visitor, { control: channel(), pad: channel(), pads: new gamepad.Pads(), screenPad: new gamepad.Pads(), joined: { permission: 'view' } });
  visitor.sendScreenPad(fingers.snapshot(), 0);
  assert.equal(visitor.control.sent.length, 0);
  visitor.joined = { permission: 'controller' };
  visitor.sendScreenPad(fingers.snapshot(), 0);
  assert.equal(visitor.control.sent[0].type, 'gamepad-connected');

  const body = render(ScreenPadView, { props: { send() {} } }).body;
  for (const name of ['LT', 'LB', 'RB', 'RT', 'A', 'B', 'X', 'Y', 'View', 'Menu']) assert.ok(body.includes(`>${name}<`), name);
  assert.match(render(ScreenPadView, { props: { send() {}, paused: true } }).body, /class="pad[^"]*"[^>]*hidden/);
  const dock = { title: 'Portal 2', picture: '', muted: false, stats: false, fullscreen: false, canFullscreen: false, source: 'touch', onscreenpad() {} };
  assert.match(render(Dock, { props: dock }).body, />On-screen controls</);
});

test('the play page keeps the volume, but never comes back silent', () => {
  const items = new Map();
  const store = { getItem: (k) => items.get(k) ?? null, setItem: (k, v) => items.set(k, v) };
  assert.equal(picture.loadSavedVolume(store), 1);
  picture.saveVolume(0.35, store);
  assert.equal(picture.loadSavedVolume(store), 0.35);
  picture.saveVolume(0, store);
  assert.equal(picture.loadSavedVolume(store), 0.35, 'zero is a mute');
  for (const broken of ['0', '-1', 'loud', '']) {
    items.set(picture.VOLUME_KEY, broken);
    assert.equal(picture.loadSavedVolume(store), 1, broken);
  }
  items.set(picture.VOLUME_KEY, '7');
  assert.equal(picture.loadSavedVolume(store), 1);
  assert.equal(picture.loadSavedVolume({ getItem() { throw new Error('blocked'); } }), 1);
  assert.match(readFileSync(new URL('./src/play/Play.svelte', import.meta.url), 'utf8'), /function setVolume[\s\S]*?saveVolume\(volume\);\s*syncAudio\(\);/);
});

test('a Nintendo pad presses the letters on its buttons once the player asks for it', () => {
  const pads = [
    { index: 0, id: 'Pro Controller (Vendor: 057e Product: 2009)', mapping: 'standard', axes: [] },
    { index: 1, id: 'Xbox Wireless Controller', mapping: 'standard', axes: [] },
  ];
  const holding = (...held) => pads.map((pad) => ({ ...pad, buttons: Array.from({ length: 17 }, (_, i) => ({ pressed: held.includes(i), value: held.includes(i) ? 1 : 0 })) }));
  let on = false;
  const known = new gamepad.Pads((id) => on && /057e/.test(id));
  let at = 0;
  const sent = (...held) => known.poll(holding(...held), (at += 1000)).gamepad.map((message) => message.buttons);
  assert.deepEqual(sent(0), [1, 1]);
  on = true;
  // A and B, X and Y change places, each alone and together; every other button stays.
  for (const [held, bits] of [[[0], 2], [[1], 1], [[2], 8], [[3], 4], [[0, 3], 6], [[0, 1, 2, 3], 15], [[4, 9, 12], 16 | 128 | 1024], [[], 0]]) {
    const plain = held.reduce((mask, index) => mask | [1, 2, 4, 8, 16, 32, 0, 0, 64, 128, 256, 512, 1024][index], 0);
    assert.deepEqual(sent(...held), [bits, plain], `${held}`);
  }
  const dock = { title: 'Portal 2', picture: '', muted: false, stats: false, fullscreen: false, canFullscreen: false, onnintendo() {} };
  assert.match(render(Dock, { props: { ...dock, source: 'nintendo', nintendoLayout: true } }).body, /aria-pressed="true"[^>]*>(?:(?!<\/button>)[\s\S])*>Nintendo button layout</);
  assert.doesNotMatch(render(Dock, { props: { ...dock, source: 'xbox' } }).body, /Nintendo/);
});

test('cover requests follow search and focus while one old cover is in flight', async () => {
  const games = Array.from({ length: 500 }, (_, id) => ({ id: String(id), artworkAvailable: true }));
  const requests = [];
  let release;
  const queue = library.coverQueue(async app => {
    requests.push(app.id);
    if (app.id === '0') await new Promise(resolve => { release = resolve; });
  });
  queue(games.slice(0, 24));
  queue([games[499], games[498], games[499]]);
  assert.deepEqual(requests, ['0']);
  release();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(requests, ['0', '499', '498']);
});

test('Pause and play is an explicit single launch with no switch-session fallback', ANSWERED, async t => {
  const { begin, stream, sent, refuse } = await switching(t);
  const previous = 'cf6d44cf-b68c-441d-8a3c-00de4cc3b218';
  await assert.rejects(begin(undefined, previous), /keep both games/);
  stream.capabilities = { ...stream.capabilities, extensions: { ...stream.capabilities.extensions, pauseAndPlay: true } };
  await assert.rejects(begin('1', previous), /keep both games/);
  const started = begin(undefined, previous);
  assert.equal(sent.at(-1).type, 'start-session');
  assert.equal(sent.at(-1).appId, '2');
  assert.equal(sent.at(-1).pauseAndPlay, previous);
  refuse('start-session', 'The PC can no longer keep both games open.');
  await assert.rejects(started, /keep both games/);
  assert.equal(sent.filter(r => ['start-session', 'switch-session', 'stop-host-session'].includes(r.type)).length, 1);
  const props = { next: 'Horizon', running: 'Circuit', onkeep() {}, onreplace() {} };
  assert.doesNotMatch(render(ReplaceCard, { props }).body, /Pause and play/);
  const card = render(ReplaceCard, { props: { ...props, onpause() {} } }).body;
  assert.match(card, /Back to games[\s\S]*Pause and play[\s\S]*Quit game/);
});

test('an old replacement question cannot quit a new visit to the same game', ANSWERED, async t => {
  const { begin, stream, sent, refuse, list, game } = await switching(t);
  const target = '1.cf6d44cf-b68c-441d-8a3c-00de4cc3b218.1';
  const original = { ...game('1', 'Horizon', true), quitTarget: target };
  stream.capabilities = { ...stream.capabilities, extensions: { ...stream.capabilities.extensions, targetedQuit: true } };
  for (const [confirmed, current] of [
    [original, { ...original, quitTarget: target.slice(0, -1) + '2' }],
    [original, game('1', 'Horizon', true)],
    [game('1', 'Horizon', true), original],
  ]) {
    const stale = assert.rejects(begin(confirmed), /game changed/);
    await list(current);
    await stale;
  }
  assert.ok(sent.every(m => !['start-session', 'switch-session', 'stop-host-session'].includes(m.type)));
  const replace = begin(original);
  const request = await list(original);
  assert.equal(request.type, 'switch-session');
  assert.equal(request.quitTarget, target);
  refuse(request.type, 'The game changed before it could be closed.');
  await assert.rejects(replace, /game changed/);
});
