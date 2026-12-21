/**
 * Draws the stream's video track onto a canvas laid over the `<video>`, for browsers that keep
 * decoding but stop showing video elements. A Tesla's browser does this while the car is in
 * gear: the video keeps playing (frames decoded, not paused) yet the screen holds the first
 * frame or goes black, while a canvas still updates. Moonlight Web plays in gear the same way,
 * through its canvas renderer.
 *
 * The mirror reads frames from the track with `MediaStreamTrackProcessor` (Chromium), so it
 * does not depend on the hidden video element being painted; elsewhere it copies the video
 * element on each animation frame. It is off unless the page asks for it: `?canvas=on` or
 * `?canvas=off` on the page's address (remembered on the device; `?canvas=auto` forgets it), and
 * `auto` turns it on only in a car browser ({@link carBrowser}). The video element stays in
 * place underneath, so sound, input mapping and the cursor overlay keep working unchanged.
 */

export type CanvasMode = 'auto' | 'on' | 'off';

/** localStorage key for the remembered `?canvas=` choice. */
export const CANVAS_KEY = 'rubylight.canvas';

const MODES: readonly CanvasMode[] = ['auto', 'on', 'off'];

/**
 * Whether this looks like a car's browser. A Tesla sends a desktop Linux Chrome agent without
 * "Tesla" in it, so desktop X11 Linux (not Android or ChromeOS) whose only pointer is a touch
 * screen counts. `mouse` says the browser reports a mouse or trackpad as well ({@link hasMouse}):
 * that is a laptop or desktop with a touch screen, which shows its video as usual.
 */
export function carBrowser(ua: string, maxTouchPoints: number, mouse: boolean): boolean {
  if (/Tesla|QtCarBrowser/i.test(ua)) return true;
  return /X11; Linux/.test(ua) && !/Android|CrOS/.test(ua) && maxTouchPoints > 0 && !mouse;
}

/** Whether the browser reports a mouse or trackpad: a pointer that is precise or can hover. */
export function hasMouse(): boolean {
  try {
    return window.matchMedia('(any-pointer: fine), (any-hover: hover)').matches;
  } catch {
    return false;
  }
}

/** Reads `canvas=` from an address, tolerating `?a=1?canvas=on` as typed by hand on a car screen. */
export function modeFromUrl(href: string): CanvasMode | null {
  const match = /[?&#]canvas=([^?&#]*)/.exec(href);
  if (!match) return null;
  let value: string;
  try {
    value = decodeURIComponent(match[1] ?? '').toLowerCase();
  } catch {
    // A stray `%`: not a mode, and no reason to keep the page from mounting.
    return null;
  }
  if (value === '1' || value === 'true') return 'on';
  if (value === '0' || value === 'false') return 'off';
  return (MODES as readonly string[]).includes(value) ? (value as CanvasMode) : null;
}

/** The mode for this visit: the address wins and is remembered, else the remembered choice, else `auto`. */
export function canvasMode(href: string, storage: Pick<Storage, 'getItem' | 'setItem' | 'removeItem'> | null): CanvasMode {
  const asked = modeFromUrl(href);
  try {
    if (asked === 'auto') storage?.removeItem(CANVAS_KEY);
    else if (asked) storage?.setItem(CANVAS_KEY, asked);
    if (asked) return asked;
    const saved = storage?.getItem(CANVAS_KEY);
    return saved === 'on' || saved === 'off' ? saved : 'auto';
  } catch {
    // A browser that blocks site data: the address alone decides, for this visit.
    return asked ?? 'auto';
  }
}

/** Whether this page should mirror its video, from the address, the remembered choice and the browser. */
export function wantsCanvas(): boolean {
  if (typeof window === 'undefined') return false;
  let storage: Storage | null = null;
  try {
    storage = window.localStorage;
  } catch {
    storage = null;
  }
  const mode = canvasMode(location.href, storage);
  return mode === 'on' || (mode === 'auto' && carBrowser(navigator.userAgent, navigator.maxTouchPoints ?? 0, hasMouse()));
}

interface TrackFrame {
  displayWidth: number;
  displayHeight: number;
  close(): void;
}
type Processor = new (init: { track: MediaStreamTrack }) => { readable: ReadableStream<TrackFrame> };

/**
 * The video element's own events after which another track may be the one to draw. A stream's
 * tracks arrive after `srcObject` is set, and `timeupdate` keeps coming while the element plays,
 * so the mirror needs no timer of its own.
 */
const WATCH_EVENTS = ['loadedmetadata', 'emptied', 'resize', 'timeupdate', 'ended'] as const;

/**
 * Svelte action: `<video use:canvasMirror={enabled}>`. Adds a canvas after the video and keeps it
 * drawing the current video track while `enabled` is true. The canvas shows only once it has drawn
 * a frame and hides again when it can draw no more, so a failure leaves the video as it was.
 */
export function canvasMirror(video: HTMLVideoElement, enabled: boolean = wantsCanvas()) {
  let canvas: HTMLCanvasElement | null = null;
  let ctx: CanvasRenderingContext2D | null = null;
  let trackId = '';
  let stopPump: (() => void) | null = null;

  const currentTrack = (): MediaStreamTrack | null => {
    const media = video.srcObject;
    if (!(media instanceof MediaStream)) return null;
    return media.getVideoTracks().find((track) => track.readyState === 'live') ?? null;
  };

  const hide = () => {
    if (canvas) canvas.style.display = 'none';
  };

  const draw = (source: CanvasImageSource, width: number, height: number) => {
    if (!canvas || !ctx || !width || !height) return;
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    ctx.drawImage(source, 0, 0, width, height);
    canvas.style.display = '';
  };

  const failed = (error: unknown) => {
    hide();
    console.warn('Rubylight: the canvas picture stopped; showing the video instead.', error);
  };

  /** Draws the track's own frames, whether or not the video element is painted. */
  const pumpFrames = (MSTP: Processor, track: MediaStreamTrack): (() => void) => {
    let stopped = false;
    let copy: MediaStreamTrack | null = null;
    let reader: ReadableStreamDefaultReader<TrackFrame> | null = null;
    const release = () => {
      if (stopped) return;
      stopped = true;
      void reader?.cancel().catch(() => {});
      copy?.stop();
    };
    const pump = async (frames: ReadableStreamDefaultReader<TrackFrame>) => {
      try {
        for (;;) {
          const { done, value } = await frames.read();
          if (done) break;
          try {
            if (stopped) break;
            draw(value as unknown as CanvasImageSource, value.displayWidth, value.displayHeight);
          } finally {
            value.close();
          }
        }
      } catch (error) {
        if (stopped) return;
        release();
        failed(error);
        return;
      }
      if (stopped) return;
      // The frames ended by themselves (the connection closed): look for another track.
      release();
      hide();
      check();
    };
    try {
      // A clone, so the processor never holds back the video element's own track.
      copy = track.clone();
      reader = new MSTP({ track: copy }).readable.getReader();
      void pump(reader);
    } catch (error) {
      release();
      failed(error);
    }
    return release;
  };

  /** Copies the video element, for browsers without `MediaStreamTrackProcessor`. */
  const pumpElement = (): (() => void) => {
    let frame = 0;
    const step = () => {
      try {
        draw(video, video.videoWidth, video.videoHeight);
      } catch (error) {
        failed(error);
        return;
      }
      frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  };

  // A track that failed keeps its id here, so it is not tried again on every event; the next
  // track is.
  const check = () => {
    const track = currentTrack();
    const id = track?.id ?? '';
    if (id === trackId) return;
    stopPump?.();
    stopPump = null;
    trackId = id;
    hide();
    if (!track) return;
    const MSTP = (globalThis as unknown as { MediaStreamTrackProcessor?: Processor }).MediaStreamTrackProcessor;
    stopPump = MSTP ? pumpFrames(MSTP, track) : pumpElement();
  };

  const start = () => {
    if (canvas) return;
    const made = document.createElement('canvas');
    const context = made.getContext('2d', { alpha: false, desynchronized: true }) as CanvasRenderingContext2D | null;
    if (!context) {
      console.warn('Rubylight: this browser gave no 2D canvas; showing the video instead.');
      return;
    }
    canvas = made;
    ctx = context;
    canvas.className = 'canvas-mirror';
    canvas.setAttribute('aria-hidden', 'true');
    // Inline, so every page gets it without its own CSS: over the video, letterboxed the same way,
    // and transparent to input so the surface underneath still takes it.
    Object.assign(canvas.style, {
      display: 'none',
      position: 'absolute',
      inset: '0',
      width: '100%',
      height: '100%',
      objectFit: 'contain',
      pointerEvents: 'none',
    });
    video.after(canvas);
    check();
    for (const name of WATCH_EVENTS) video.addEventListener(name, check);
    console.info('Rubylight: drawing the stream on a canvas (?canvas=off turns it off on this device).');
  };

  const stop = () => {
    for (const name of WATCH_EVENTS) video.removeEventListener(name, check);
    stopPump?.();
    stopPump = null;
    trackId = '';
    canvas?.remove();
    canvas = null;
    ctx = null;
  };

  if (enabled) start();
  return {
    update(next: boolean) {
      if (next) start();
      else stop();
    },
    destroy: stop,
  };
}
