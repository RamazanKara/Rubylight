/**
 * Shared keyboard, pointer, wheel, and Pointer Lock input controller for all three WebRTC stream
 * surfaces (`pages/Stream.svelte`, `guest/Guest.svelte`, `play/Play.svelte`).
 */
import {
  buttonChanges,
  buttonMessage,
  exitPointerLock,
  keyMessage,
  moveMessage,
  positionMessage,
  requestPointerLock,
  shownSize,
  Wheel,
  type CachedRect,
  type InputMessage,
} from './input';
import { Trackpad } from './trackpad';

export interface TargetSize {
  width: number;
  height: number;
}

export interface SurfaceInputStream {
  send(message: InputMessage | null): void;
  releaseAll(): void;
}

export interface SurfaceInputOptions {
  /** Whether keyboard, pointer, and wheel input should currently be forwarded to the host. */
  isActive: () => boolean;
  getSurface: () => HTMLElement | undefined;
  getVideo: () => HTMLVideoElement | undefined;
  getStream: () => SurfaceInputStream | null;
  getVideoRect: () => CachedRect;
  /** Target aspect size (e.g. negotiated choice/joined dimensions) when cropping encoder padding. */
  getTargetSize: () => TargetSize | null;
  getPointerLockPref: () => boolean;
  setPointerLockPref: (value: boolean) => void;
  getPointerLocked: () => boolean;
  setPointerLocked: (value: boolean) => void;
  /** Whether fingers on the picture work as on a touchpad instead of each being the mouse where it is. */
  getTrackpad?: () => boolean;
  /** Optional gate on enabling pointer lock (e.g. guest typing permission). */
  canLock?: () => boolean;
  /** Called right after pointer lock is acquired on `surface`. */
  onLocked?: () => void;
  /** Called right after pointer lock transitions from locked to unlocked. */
  onUnlocked?: () => void;
  /** Called before requesting pointer lock from `togglePointerLock`. */
  onBeforeRequestLock?: () => void;
  /** Called on `Ctrl+Alt+Shift+Z` after exiting pointer lock and blurring `surface`. */
  onEscape?: () => void;
  /** Called before forwarding a non-escape key event. */
  onKey?: (event: KeyboardEvent, down: boolean) => void;
  /** Called on `pointerdown` before focusing `surface` and routing the pointer event. */
  onPointerDown?: (event: PointerEvent) => void;
  /** The keyboard is a Mac's or an iPad's; the browser says so when this is left out. */
  appleKeyboard?: boolean;
}

export interface SurfaceInputController {
  syncPointerLock(): void;
  togglePointerLock(event?: MouseEvent): void;
  key(event: KeyboardEvent, down: boolean): void;
  pointer(event: PointerEvent): void;
  pressed(mask: number): void;
  /** The browser took a finger, pen or mouse away (`pointercancel`). */
  cancelled(event: PointerEvent): void;
  wheel(event: WheelEvent): void;
  resetButtons(): void;
  reset(): void;
}

/** iPads say `MacIntel` as well. */
const onApple = () => typeof navigator !== 'undefined' && /^(Mac|iPhone|iPad)/.test(navigator.platform ?? '');
const MODIFIER = /^(Shift|Control|Alt|Meta|OS)/;
const COMMAND = /^(Meta|OS)/;

export function createSurfaceInput(opts: SurfaceInputOptions): SurfaceInputController {
  const apple = opts.appleKeyboard ?? onApple();
  /** On an Apple keyboard, the keys that went down and were not seen to go up (see `key`). */
  const appleKeys = new Set<string>();
  /** The Shift keys that are down. */
  const shifts = new Set<string>();
  /** Mouse buttons currently held on the host, as a `MouseEvent.buttons` mask. */
  let buttons = 0;
  let wheelInput = new Wheel();
  /** The browser tells how far the mouse went between frames; its `pointermove` tells it again. */
  let rawMoves = false;
  const size = { width: 0, height: 0 };
  let lastVideoW = -1;
  let lastVideoH = -1;
  let lastTargetW = -1;
  let lastTargetH = -1;
  let cachedShown: TargetSize = size;

  const trackpad = new Trackpad({
    move: (dx, dy) => opts.getStream()?.send(moveMessage(dx, dy)),
    scroll: (dx, dy) => opts.getStream()?.send(wheelInput.message(dx, dy, 0)),
    button: (button, down) => opts.getStream()?.send(buttonMessage(button, down)),
  });

  function pressed(mask: number) {
    if (mask === 0) trackpad.cancel();
    if (buttons === mask) return;
    const stream = opts.getStream();
    for (const change of buttonChanges(buttons, mask)) stream?.send(change);
    buttons = mask;
  }

  function syncPointerLock() {
    const surface = opts.getSurface();
    const wasLocked = opts.getPointerLocked();
    const locked = surface != null && document.pointerLockElement === surface;
    opts.setPointerLocked(locked);
    if (locked) {
      if (document.activeElement !== surface) surface?.focus();
      opts.onLocked?.();
    } else if (wasLocked) {
      opts.getStream()?.releaseAll();
      resetButtons();
      opts.onUnlocked?.();
    }
  }

  function togglePointerLock(event?: MouseEvent) {
    if (opts.canLock && !opts.canLock()) return;
    if (opts.getPointerLockPref()) {
      opts.setPointerLockPref(false);
      exitPointerLock();
      return;
    }
    const pointerType = (event as PointerEvent | undefined)?.pointerType;
    if (pointerType === 'touch' || pointerType === 'pen') return;
    opts.setPointerLockPref(true);
    opts.onBeforeRequestLock?.();
    const surface = opts.getSurface();
    surface?.focus();
    if (surface) void requestPointerLock(surface);
  }

  // Input goes to the host only while the stream surface is active and focused.
  function key(event: KeyboardEvent, down: boolean) {
    if (!opts.isActive()) return;
    // Ctrl+Alt+Shift+Z gives the keyboard and mouse back to the page, as in Moonlight.
    if (down && event.ctrlKey && event.altKey && event.shiftKey && event.code === 'KeyZ') {
      event.preventDefault();
      exitPointerLock();
      opts.getSurface()?.blur();
      opts.onEscape?.();
      return;
    }
    opts.onKey?.(event, down);
    event.preventDefault();
    const stream = opts.getStream();
    if (apple && event.code === 'CapsLock') {
      // Down when Caps Lock turns on and up when it turns off: each is one press of the key.
      stream?.send(keyMessage(event.code, true));
      stream?.send(keyMessage(event.code, false));
      return;
    }
    stream?.send(keyMessage(event.code, down));
    if (event.code.startsWith('Shift')) {
      if (down) shifts.add(event.code);
      else shifts.delete(event.code);
      // Of two Shift keys held together Windows reports only the last one let go.
      if (!down && !event.shiftKey) {
        for (const code of shifts) stream?.send(keyMessage(code, false));
        shifts.clear();
      }
    }
    if (!apple) return;
    // macOS says nothing of a key let go while Command is down, so it goes up with Command.
    if (!down && COMMAND.test(event.code)) {
      for (const code of appleKeys) stream?.send(keyMessage(code, false));
      appleKeys.clear();
    } else if (!down) appleKeys.delete(event.code);
    else if (!MODIFIER.test(event.code)) appleKeys.add(event.code);
  }

  /**
   * Follows the buttons mask on every pointer event: a second button arrives as a move. The
   * mouse is also heard between frames (`pointerrawupdate`), which only moves it; a finger or pen
   * is heard per frame.
   */
  function pointer(event: PointerEvent) {
    const raw = event.type === 'pointerrawupdate';
    if (raw && event.pointerType !== 'mouse') return;
    const video = opts.getVideo();
    if (!opts.isActive() || !video) return;
    if (event.pointerType === 'touch' && opts.getTrackpad?.()) return touchpad(event);
    // The first finger is the mouse. Each finger reports its own place and press, so a second one
    // would pull the pointer away from a drag and, lifted, let go of it.
    if (event.pointerType === 'touch' && !event.isPrimary) return;
    const surface = opts.getSurface();
    const isDown = event.type === 'pointerdown';
    if (isDown) {
      event.preventDefault();
      opts.onPointerDown?.(event);
      surface?.focus();
    } else if (document.activeElement !== surface) {
      return;
    }
    const isMouse = event.pointerType === 'mouse';
    const pointerLocked = opts.getPointerLocked();
    if (isDown && isMouse && !pointerLocked && opts.getPointerLockPref()) {
      if (surface) void requestPointerLock(surface);
      return;
    }
    const stream = opts.getStream();
    if (pointerLocked && isMouse) {
      if (raw || event.type === 'pointermove') {
        const move = moveMessage(event.movementX, event.movementY);
        // Firefox before 148 reports the raw event without its movement: `pointermove` stays the source there.
        if (raw && move) rawMoves = true;
        if (move && (raw || !rawMoves)) stream?.send(move);
      }
      if (!raw && buttons !== event.buttons) pressed(event.buttons);
      return;
    }
    if (isDown && !pointerLocked) surface?.setPointerCapture(event.pointerId);
    const box = opts.getVideoRect().read();
    if (box) {
      const vw = video.videoWidth;
      const vh = video.videoHeight;
      size.width = vw;
      size.height = vh;
      const target = opts.getTargetSize();
      const tw = target ? target.width : 0;
      const th = target ? target.height : 0;
      if (vw !== lastVideoW || vh !== lastVideoH || tw !== lastTargetW || th !== lastTargetH) {
        lastVideoW = vw;
        lastVideoH = vh;
        lastTargetW = tw;
        lastTargetH = th;
        cachedShown = target ? shownSize(size, target) : size;
      }
      const shown = cachedShown;
      stream?.send(positionMessage(event.clientX, event.clientY, box, size, shown));
    }
    if (!raw && buttons !== event.buttons) pressed(event.buttons);
  }

  /** A finger while the picture is a touchpad. */
  function touchpad(event: PointerEvent) {
    const surface = opts.getSurface();
    if (event.type === 'pointerdown') {
      event.preventDefault();
      opts.onPointerDown?.(event);
      surface?.focus();
      surface?.setPointerCapture(event.pointerId);
      trackpad.down(event.pointerId, event.clientX, event.clientY, event.timeStamp, event.isPrimary);
    } else if (document.activeElement !== surface) return;
    else if (event.type === 'pointermove') trackpad.move(event.pointerId, event.clientX, event.clientY, event.timeStamp);
    else if (event.type === 'pointerup') trackpad.up(event.pointerId, event.timeStamp);
  }

  /**
   * On a touchpad all fingers are one gesture, so losing any of them ends it: the ones left would
   * never finish it. Otherwise only the first finger is the mouse, see `pointer`.
   */
  function cancelled(event: PointerEvent) {
    if (event.pointerType !== 'touch' || event.isPrimary || opts.getTrackpad?.()) pressed(0);
  }

  function wheel(event: WheelEvent) {
    const surface = opts.getSurface();
    if (!opts.isActive() || document.activeElement !== surface) return;
    event.preventDefault();
    opts.getStream()?.send(wheelInput.message(event.deltaX, event.deltaY, event.deltaMode));
  }

  /** The host has let go of everything: nothing is held any more. */
  function resetButtons() {
    trackpad.cancel();
    buttons = 0;
    appleKeys.clear();
    shifts.clear();
  }

  function reset() {
    resetButtons();
    wheelInput = new Wheel();
  }

  return {
    syncPointerLock,
    togglePointerLock,
    key,
    pointer,
    pressed,
    cancelled,
    wheel,
    resetButtons,
    reset,
  };
}
