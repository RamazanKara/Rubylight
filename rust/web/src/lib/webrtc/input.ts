// Keyboard and mouse for the Stream page, on the client-opened `input` DataChannel
// (docs/webrtc.md, "The input channel"). Ported from rust/tests/webrtc_client/input/input.js.
// The mapping is pure, so it is tested in Node (WebrtcStream.test.mjs).

import { linuxHost } from '../platform';

export type InputMessage =
  | { v: 1; type: 'key'; code: string; down: boolean }
  | { v: 1; type: 'text'; text: string }
  | { v: 1; type: 'mouse-move'; dx: number; dy: number }
  | { v: 1; type: 'mouse-position'; x: number; y: number }
  | { v: 1; type: 'mouse-button'; button: number; down: boolean }
  | { v: 1; type: 'wheel'; dx: number; dy: number };

// Svelte 5.39's SvelteDocumentAttributes exposes `bind:pointerLockElement` but omits the
// standard Document pointer-lock events, which the compiler still wires onto `document`.
declare module 'svelte/elements' {
  interface SvelteDocumentAttributes {
    onpointerlockchange?: EventHandler<Event, Document> | undefined | null;
    onpointerlockerror?: EventHandler<Event, Document> | undefined | null;
  }
  // The mouse between frames, where the browser reports it.
  interface DOMAttributes<T extends EventTarget> {
    onpointerrawupdate?: PointerEventHandler<T> | undefined | null;
  }
}

/** The label and options the host accepts for keyboard and mouse: ordered and reliable. */
export const INPUT_LABEL = 'input';
export const INPUT_OPTIONS: RTCDataChannelInit = { ordered: true };

/** A key by its DOM `code`, so the layout is the host's. Events without a code are dropped. */
export function keyMessage(code: string, down: boolean): InputMessage | null {
  return code ? { v: 1, type: 'key', code, down } : null;
}

/** Keys pressed together: down in order, up in reverse. */
export function chordMessages(codes: readonly string[]): InputMessage[] {
  const message = (down: boolean) => (code: string): InputMessage => ({ v: 1, type: 'key', code, down });
  return [...codes.map(message(true)), ...[...codes].reverse().map(message(false))];
}

/**
 * Key combinations for a player without the keys, or whose computer keeps them for itself. Windows
 * takes Ctrl+Alt+Del only from the driver's virtual keyboard, not from injected input.
 */
export const CHORDS: readonly { name: string; codes: readonly string[] }[] = [
  { name: 'Esc', codes: ['Escape'] },
  { name: 'Windows', codes: ['MetaLeft'] },
  { name: 'Alt+Tab', codes: ['AltLeft', 'Tab'] },
  { name: 'Alt+Enter', codes: ['AltLeft', 'Enter'] },
  { name: 'Alt+F4', codes: ['AltLeft', 'F4'] },
  { name: 'Ctrl+Shift+Esc', codes: ['ControlLeft', 'ShiftLeft', 'Escape'] },
  // A Linux desktop logs out with it.
  ...(linuxHost ? [] : [{ name: 'Ctrl+Alt+Del', codes: ['ControlLeft', 'AltLeft', 'Delete'] }]),
];

/**
 * In full screen, hands the page the keys that the browser and the system otherwise act on: Alt+Tab,
 * the Windows key, Ctrl+W, a short press of Escape. Chromium only, over https; holding Escape still
 * leaves full screen. Without `all` it takes Escape alone, for a page that sends no keys.
 */
export function lockKeyboard(all: boolean): Promise<void> | undefined {
  const keyboard = (navigator as Navigator & { keyboard?: { lock?: (keys?: string[]) => Promise<void> } }).keyboard;
  return (all ? keyboard?.lock?.() : keyboard?.lock?.(['Escape']))?.catch(() => {});
}

/** DOM buttons 0 to 4: left, middle, right, back, forward. */
export function buttonMessage(button: number, down: boolean): InputMessage | null {
  return Number.isInteger(button) && button >= 0 && button <= 4 ? { v: 1, type: 'mouse-button', button, down } : null;
}

/**
 * Buffered `input` bytes past which motion waits for the channel to drain. The host's input
 * channel is ordered and reliable, so every pointermove used to queue behind every earlier
 * one: under load the pointer fell seconds behind the hand. Motion is now coalesced to the
 * latest sample per frame and held while more than this much is buffered; keys and buttons
 * always go at once (and flush the pending motion first, preserving their order).
 */
export const MAX_BUFFERED_AMOUNT = 128 * 1024;

const nextFrame = (callback: () => void): unknown =>
  typeof requestAnimationFrame === 'function' ? requestAnimationFrame(() => callback()) : setTimeout(callback, 16);

/** How often motion goes out in a browser that reports the mouse between frames. */
export const RAW_MOTION_MS = 4;

/**
 * When a {@link MoveQueue} sends. A browser with `pointerrawupdate` reports the mouse between
 * frames: the first motion goes at once and the next ones, summed, every [`RAW_MOTION_MS`], so
 * a fast mouse does not send a message for each of its reports. Elsewhere motion comes once per
 * frame and goes with it.
 */
export function motionClock(raw = 'onpointerrawupdate' in globalThis): (callback: () => void) => unknown {
  if (!raw) return nextFrame;
  let last = -Infinity;
  return (callback) => {
    const send = () => {
      last = performance.now();
      callback();
    };
    const wait = last + RAW_MOTION_MS - performance.now();
    return wait > 0 ? setTimeout(send, wait) : send();
  };
}

type MotionMessage = Extract<InputMessage, { type: 'mouse-move' | 'mouse-position' }>;

/**
 * Motion sender: one coalesced motion message per animation frame, or per {@link motionClock}
 * (summing relative `mouse-move` deltas and keeping only the latest absolute `mouse-position`),
 * and none while the channel's buffered amount is past [`MAX_BUFFERED_AMOUNT`]. Non-motion
 * messages flush pending motion first—even under backpressure—so a button press or key event
 * never precedes a move sampled before it.
 */
export class MoveQueue {
  private pending: MotionMessage[] = [];
  private scheduled = false;

  constructor(
    private emit: (message: InputMessage) => void,
    private buffered: () => number,
    private frame: (callback: () => void) => unknown = nextFrame,
  ) {}

  push(message: InputMessage) {
    if (message.type === 'mouse-move') {
      if (!Number.isFinite(message.dx) || !Number.isFinite(message.dy)) return;
      const dx = message.dx || 0;
      const dy = message.dy || 0;
      const len = this.pending.length;
      const last = len > 0 ? this.pending[len - 1] : undefined;
      if (last && last.type === 'mouse-move') {
        const sumX = last.dx + dx;
        const sumY = last.dy + dy;
        if (sumX === 0 && sumY === 0) {
          this.pending.pop();
        } else {
          last.dx = sumX || 0;
          last.dy = sumY || 0;
        }
      } else if (dx !== 0 || dy !== 0) {
        this.pending.push({ v: 1, type: 'mouse-move', dx, dy });
      }
      if (this.pending.length > 0) this.schedule();
      return;
    }
    if (message.type === 'mouse-position') {
      const len = this.pending.length;
      const last = len > 0 ? this.pending[len - 1] : undefined;
      if (last && last.type === 'mouse-position') {
        this.pending[len - 1] = message;
      } else {
        this.pending.push(message);
      }
      this.schedule();
      return;
    }
    this.flushNow();
    this.emit(message);
  }

  flush() {
    if (this.pending.length === 0) return;
    if (this.buffered() > MAX_BUFFERED_AMOUNT) {
      this.schedule();
      return;
    }
    this.flushNow();
  }

  /** Forgets the pending motion (the channel is closing or was replaced). */
  clear() {
    this.pending.length = 0;
    this.scheduled = false;
  }

  private flushNow() {
    const len = this.pending.length;
    if (len === 0) return;
    if (len === 1) {
      const msg = this.pending[0]!;
      this.pending.length = 0;
      this.emit(msg);
      return;
    }
    const batch = this.pending;
    this.pending = [];
    for (let i = 0; i < batch.length; i++) this.emit(batch[i]!);
  }

  private schedule() {
    if (this.scheduled) return;
    this.scheduled = true;
    this.frame(this.flushScheduled);
  }

  private readonly flushScheduled = () => {
    this.scheduled = false;
    this.flush();
  };
}

/** Relative mouse delta while pointer-locked; drops zero and non-finite values. */
export function moveMessage(dx: number, dy: number): InputMessage | null {
  if (!Number.isFinite(dx) || !Number.isFinite(dy) || (dx === 0 && dy === 0)) return null;
  return { v: 1, type: 'mouse-move', dx: dx || 0, dy: dy || 0 };
}

type PointerLockOptions = { unadjustedMovement?: boolean };
type PointerLockFn = (options?: PointerLockOptions) => Promise<void> | void;

/**
 * Locks the pointer to `el`, preferring raw `unadjustedMovement` and falling back to a plain
 * `requestPointerLock()` when the browser or OS rejects that option (Safari, older Firefox, Linux).
 * Handles both sync throws and async rejections, and both void and Promise returns.
 */
export async function requestPointerLock(el: HTMLElement): Promise<boolean> {
  const lock = (el as { requestPointerLock?: PointerLockFn } | null | undefined)?.requestPointerLock;
  if (typeof lock !== 'function') return false;
  try {
    const result = lock.call(el, { unadjustedMovement: true });
    if (result && typeof (result as PromiseLike<void>).then === 'function') await result;
    return true;
  } catch (error) {
    const name = (error as { name?: string } | null)?.name;
    if (name === 'SecurityError' || name === 'NotAllowedError' || name === 'AbortError') return false;
    try {
      const fallback = lock.call(el);
      if (fallback && typeof (fallback as PromiseLike<void>).then === 'function') await fallback;
      return true;
    } catch {
      return false;
    }
  }
}

/** Releases pointer lock when active; safe to call when unlocked or without DOM support. */
export function exitPointerLock(doc: Document | undefined = typeof document === 'undefined' ? undefined : document): void {
  if (!doc || doc.pointerLockElement == null || typeof doc.exitPointerLock !== 'function') return;
  try {
    doc.exitPointerLock();
  } catch {
    // Already unlocked or detached.
  }
}

const clamp = (value: number) => Math.min(1, Math.max(0, value));

type Size = { width: number; height: number };
export type RectBox = { left: number; top: number; width: number; height: number };

/**
 * Caches an element's `getBoundingClientRect()` across high-frequency `pointermove` and
 * cursor-position updates, invalidating on resize, scroll, fullscreen, or style changes.
 */
export class CachedRect {
  private el: Element | null = null;
  private cached: RectBox | null = null;
  private stopObs: (() => void) | null = null;

  setElement(el: Element | undefined | null) {
    if (el === this.el) return;
    this.disconnect();
    this.el = el ?? null;
    this.cached = null;
    if (!el || typeof window === 'undefined') return;
    const invalidate = () => {
      this.cached = null;
    };
    window.addEventListener('resize', invalidate, { passive: true });
    window.addEventListener('scroll', invalidate, { passive: true, capture: true });
    const doc = typeof document === 'undefined' ? null : document;
    doc?.addEventListener('fullscreenchange', invalidate);
    const ro = typeof ResizeObserver === 'function' ? new ResizeObserver(invalidate) : null;
    ro?.observe(el);
    // A cursor-only style change cannot move the video. Keep invalidating
    // both when another inline property appears and when the last one goes.
    const cursorOnly = () => {
      const style = (el as HTMLElement).style;
      return !!style && (style.length === 0 || (style.length === 1 && style[0] === 'cursor'));
    };
    let wasCursorOnly = cursorOnly();
    const mo = typeof MutationObserver === 'function' ? new MutationObserver((changes) => {
      const onlyCursor = cursorOnly();
      if (!onlyCursor || !wasCursorOnly || changes.some((change) => change.attributeName !== 'style')) invalidate();
      wasCursorOnly = onlyCursor;
    }) : null;
    mo?.observe(el, { attributes: true, attributeFilter: ['style', 'class'] });
    this.stopObs = () => {
      window.removeEventListener('resize', invalidate);
      window.removeEventListener('scroll', invalidate, { capture: true });
      doc?.removeEventListener('fullscreenchange', invalidate);
      ro?.disconnect();
      mo?.disconnect();
    };
  }

  invalidate() {
    this.cached = null;
  }

  read(): RectBox | null {
    if (!this.el) return null;
    if (this.cached) return this.cached;
    const rect = this.el.getBoundingClientRect();
    const box = { left: rect.left, top: rect.top, width: rect.width, height: rect.height };
    if (box.width > 0 && box.height > 0) this.cached = box;
    return box;
  }

  destroy() {
    this.disconnect();
    this.el = null;
    this.cached = null;
  }

  private disconnect() {
    this.stopObs?.();
    this.stopObs = null;
  }
}

/**
 * The part of the video that is the picture. AMD encodes AV1 at sizes like 1920×1080 padded (as
 * 1920×1082, AMF issue 423) and browsers don't crop it, so what lies past the stream's own size
 * by no more than that padding is left out. Any other difference is a real size and stays.
 */
export function shownSize(video: Size, wanted: Size): Size {
  const crop = (size: number, want: number, padding: number) => (want > 0 && size > want && size - want < padding ? want : size);
  return { width: crop(video.width, wanted.width, 64), height: crop(video.height, wanted.height, 16) };
}

/**
 * Where the element goes in its parent so that the picture, not the picture and its padding, is
 * what fits: centred and as large as it goes, with the padding clipped by `right` and `bottom`.
 * Null when there is no padding: the page's own CSS stays in charge.
 */
export function pictureFit(box: Size, video: Size, shown: Size) {
  if (!video.width || !video.height || !box.width || !box.height) return null;
  if (shown.width === video.width && shown.height === video.height) return null;
  const scale = Math.min(box.width / shown.width, box.height / shown.height);
  return {
    left: (box.width - shown.width * scale) / 2,
    top: (box.height - shown.height * scale) / 2,
    width: video.width * scale,
    height: video.height * scale,
    right: (video.width - shown.width) * scale,
    bottom: (video.height - shown.height) * scale,
  };
}

/** Keeps the element placed as the picture and its parent change size; returns the stop. */
export function cropPadding(video: HTMLVideoElement, wanted: Size): () => void {
  const parent = video.parentElement;
  const place = (fit: ReturnType<typeof pictureFit>) => {
    video.style.position = fit ? 'absolute' : '';
    video.style.left = fit ? `${fit.left}px` : '';
    video.style.top = fit ? `${fit.top}px` : '';
    video.style.width = fit ? `${fit.width}px` : '';
    video.style.height = fit ? `${fit.height}px` : '';
    video.style.maxWidth = fit ? 'none' : '';
    video.style.objectFit = fit ? 'fill' : '';
    video.style.clipPath = fit ? `inset(0 ${fit.right}px ${fit.bottom}px 0)` : '';
  };
  const apply = () => {
    const size = { width: video.videoWidth, height: video.videoHeight };
    // Not clientWidth: it rounds, and the picture would sit a fraction of a pixel off.
    place(pictureFit(parent?.getBoundingClientRect() ?? { width: 0, height: 0 }, size, shownSize(size, wanted)));
  };
  apply();
  video.addEventListener('resize', apply);
  const observer = parent && typeof ResizeObserver !== 'undefined' ? new ResizeObserver(apply) : null;
  if (parent) observer?.observe(parent);
  return () => {
    video.removeEventListener('resize', apply);
    observer?.disconnect();
    place(null);
  };
}

/**
 * Where a pointer at (clientX, clientY) is on the picture, as a fraction of it: the element
 * letterboxes the video (object-fit: contain), so the bars are left out, and `shown` leaves out
 * the padding below and to the right. Null before the first frame, when the size is unknown.
 */
export function positionMessage(
  clientX: number,
  clientY: number,
  box: { left: number; top: number; width: number; height: number },
  video: Size,
  shown: Size = video,
): InputMessage | null {
  if (!video.width || !video.height || !box.width || !box.height) return null;
  const scale = Math.min(box.width / video.width, box.height / video.height);
  const left = box.left + (box.width - video.width * scale) / 2;
  const top = box.top + (box.height - video.height * scale) / 2;
  return { v: 1, type: 'mouse-position', x: clamp((clientX - left) / (shown.width * scale)), y: clamp((clientY - top) / (shown.height * scale)) };
}

/** The bit of each DOM button (0 to 4) in `MouseEvent.buttons`: middle and right swap places. */
const BUTTON_BITS = [1, 4, 2, 8, 16];

/**
 * The presses and releases between two `MouseEvent.buttons` masks. A browser reports a second
 * button pressed or released while another is held as a `pointermove` only, so the page follows
 * the mask on every pointer event instead of `pointerdown` and `pointerup`.
 */
export function buttonChanges(previous: number, current: number): InputMessage[] {
  const diff = previous ^ current;
  if (diff === 0) return [];
  const out: InputMessage[] = [];
  for (let button = 0; button < BUTTON_BITS.length; button++) {
    const bit = BUTTON_BITS[button]!;
    if (diff & bit) out.push({ v: 1, type: 'mouse-button', button, down: (current & bit) !== 0 });
  }
  return out;
}

export interface PointerState {
  pointerLockPref: boolean;
  pointerLocked: boolean;
}

export type PointerRoute =
  | { kind: 'request-lock' }
  | { kind: 'relative'; move: InputMessage | null; buttons: InputMessage[]; mask: number }
  | { kind: 'absolute'; capture: boolean };

/**
 * Routes a pointer event for a stream surface:
 * - Mouse `pointerdown` when pointer lock is preferred but unlocked requests lock (skipping
 *   `setPointerCapture` to avoid browser engine conflicts).
 * - Mouse events while pointer-locked emit relative `mouse-move` deltas on `pointermove` (even
 *   without buttons held) plus button changes, never `mouse-position`.
 * - Unlocked mouse events and all touch/pen events preserve the absolute coordinate path.
 */
export function routePointer(
  event: Pick<PointerEvent, 'type' | 'pointerType' | 'movementX' | 'movementY' | 'buttons'>,
  previousButtons: number,
  state: PointerState,
): PointerRoute {
  const isMouse = event.pointerType === 'mouse';
  if (event.type === 'pointerdown' && state.pointerLockPref && !state.pointerLocked && isMouse) {
    return { kind: 'request-lock' };
  }
  if (state.pointerLocked && isMouse) {
    return {
      kind: 'relative',
      move: event.type === 'pointermove' ? moveMessage(event.movementX, event.movementY) : null,
      buttons: buttonChanges(previousButtons, event.buttons),
      mask: event.buttons,
    };
  }
  return {
    kind: 'absolute',
    capture: event.type === 'pointerdown' && !state.pointerLocked,
  };
}

/** WheelEvent.deltaMode: pixels, lines, pages. */
const PIXEL = 0;
const LINE = 1;
/** One notch is 120 units; Chromium scrolls 100 pixels and Firefox 3 lines per notch. */
const UNITS_PER_PIXEL = 1.2;
const UNITS_PER_LINE = 40;
const UNITS_PER_PAGE = 360;

/**
 * Wheel events in 120 units per notch with DOM signs (positive `dy` scrolls down). What does not
 * make a whole unit is carried to the next event, so a touchpad's small deltas add up.
 */
export class Wheel {
  private x = 0;
  private y = 0;

  message(deltaX: number, deltaY: number, deltaMode: number): InputMessage | null {
    const unit = deltaMode === PIXEL ? UNITS_PER_PIXEL : deltaMode === LINE ? UNITS_PER_LINE : UNITS_PER_PAGE;
    this.x += deltaX * unit;
    this.y += deltaY * unit;
    // The epsilon keeps 119.99999 from rounding error a whole notch.
    const dx = Math.trunc(this.x + Math.sign(this.x) * 1e-9);
    const dy = Math.trunc(this.y + Math.sign(this.y) * 1e-9);
    this.x -= dx;
    this.y -= dy;
    return dx || dy ? { v: 1, type: 'wheel', dx, dy } : null;
  }
}

/**
 * How often a page that holds a key or button says it is still there. A hand that keeps still
 * sends nothing, and the host lets go of what a page holds once it has heard nothing from it for
 * two seconds (`OVERALL_STALE_AFTER` in rust/host/webrtc/src/input.rs), in case the page froze.
 */
export const HOLD_ALIVE_MS = 500;
/** Motion of nothing: a message like any other to the host, which moves nothing for it. */
const STILL_HERE: InputMessage = { v: 1, type: 'mouse-move', dx: 0, dy: 0 };

/**
 * The keys and buttons the host holds for this page. A browser that loses the focus never
 * sees their release, so `releaseAll` lets them go on the host.
 */
export class Held {
  private keys = new Set<string>();
  private buttons = new Set<number>();
  private alive: ReturnType<typeof setTimeout> | undefined;

  /** `send` takes the sign of life ([`HOLD_ALIVE_MS`]) while anything is held. */
  constructor(private send?: (message: InputMessage) => void) {}

  /** Records a message before it is sent. */
  track(message: InputMessage) {
    if (message.type === 'key') {
      if (message.down) this.keys.add(message.code);
      else this.keys.delete(message.code);
    } else if (message.type === 'mouse-button') {
      if (message.down) this.buttons.add(message.button);
      else this.buttons.delete(message.button);
    } else return;
    this.keepAlive();
  }

  /** The releases for everything still down; forgets it. */
  releaseAll(): InputMessage[] {
    const out: InputMessage[] = [
      ...[...this.keys].map((code) => ({ v: 1, type: 'key', code, down: false }) as const),
      ...[...this.buttons].map((button) => ({ v: 1, type: 'mouse-button', button, down: false }) as const),
    ];
    this.keys.clear();
    this.buttons.clear();
    this.keepAlive();
    return out;
  }

  private keepAlive() {
    if (!this.keys.size && !this.buttons.size) {
      clearTimeout(this.alive);
      this.alive = undefined;
    } else if (this.send) {
      this.alive ??= setTimeout(this.sayAlive, HOLD_ALIVE_MS);
    }
  }

  private readonly sayAlive = () => {
    this.alive = undefined;
    this.keepAlive();
    this.send?.(STILL_HERE);
  };
}
