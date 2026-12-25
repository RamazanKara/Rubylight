/// <reference types="@webgpu/types" />
// The sharper picture of the play and guest pages (docs/webrtc.md, "Sharper picture"): WebGPU draws
// each video frame onto a canvas over the <video>, enlarged with AMD FSR 1 and sharpened. The video
// plays on underneath with its sound, its size and the pointer's mapping, so whenever the canvas
// has nothing to add or stops, hiding it is all it takes to go back.
import { shownSize } from './input';
import { COPY_SHADER, ENLARGE_SHADER, SHARPEN_SHADER } from './sharper.wgsl';

type Size = { width: number; height: number };

const SHARPER_KEY = 'rubylight.picture.sharper';
const SHARPNESS = 0.8;
/**
 * A frame the card has not finished after so long is stuck behind others, and the next one waits.
 * Browsers report a finished frame one to three frames late, so counting unfinished ones would
 * blame a fast card, at 120 fps most of all.
 */
const STUCK_MS = 80;
/** So many frames are looked at together, and so many of them may have waited. */
const LOAD_FRAMES = 120;
const LOAD_LATE = 24;
/** Failed frames in a row before the plain video takes over. */
const MAX_FAILURES = 10;

export function savedSharper(storage?: Pick<Storage, 'getItem'>): boolean {
  try {
    return (storage ?? localStorage).getItem(SHARPER_KEY) === '1';
  } catch {
    return false;
  }
}

export function saveSharper(on: boolean, storage?: Pick<Storage, 'setItem'>) {
  try {
    (storage ?? localStorage).setItem(SHARPER_KEY, on ? '1' : '0');
  } catch {
    // Not remembered; the picture is the browser's own again next time.
  }
}

/** Whether this browser can draw video with WebGPU on a real graphics card. */
export async function canSharpen(): Promise<boolean> {
  try {
    if (typeof GPUDevice === 'undefined' || !('importExternalTexture' in GPUDevice.prototype)) return false;
    if (!('requestVideoFrameCallback' in HTMLVideoElement.prototype)) return false;
    const adapter = await navigator.gpu?.requestAdapter();
    return Boolean(adapter && !adapter.info?.isFallbackAdapter);
  } catch {
    return false;
  }
}

/**
 * Where the canvas goes in its parent, in CSS pixels on whole pixels of the screen, and how many of
 * those it has. Null when the screen shows the picture smaller than it is, which the browser does
 * well by itself, or when it is larger than the card can draw.
 */
export function placement(box: Size, shown: Size, ratio: number, limit: number) {
  if (!(shown.width > 0 && shown.height > 0 && box.width > 0 && box.height > 0 && ratio > 0)) return null;
  const scale = Math.min((box.width * ratio) / shown.width, (box.height * ratio) / shown.height);
  let width = Math.round(shown.width * scale);
  let height = Math.round(shown.height * scale);
  // A window a fraction of a pixel off the picture's own size shows it as it is.
  if (Math.abs(width - shown.width) <= 1 && Math.abs(height - shown.height) <= 1) ({ width, height } = shown);
  if (width < shown.width || height < shown.height || Math.max(width, height) > limit) return null;
  return {
    width,
    height,
    left: Math.round((box.width * ratio - width) / 2) / ratio,
    top: Math.round((box.height * ratio - height) / 2) / ratio,
    same: width === shown.width && height === shown.height,
  };
}

/** Tells when a card cannot keep up: too many of the last frames had to wait for the ones before. */
export class Load {
  private frames = 0;
  private late = 0;

  /** Counts a frame; true once the card is too slow for the stream. */
  frame(late: boolean): boolean {
    this.frames++;
    if (late) this.late++;
    if (this.late > LOAD_LATE) return true;
    if (this.frames >= LOAD_FRAMES) this.frames = this.late = 0;
    return false;
  }
}

/**
 * Draws `video` sharper onto `canvas`, which lies over it in the same parent, until the returned
 * function is called. `wanted` is the stream's own size, without an encoder's padding. `onstop`
 * says that the plain video took over for good: the card was too slow, or WebGPU failed.
 */
export function sharpen(video: HTMLVideoElement, canvas: HTMLCanvasElement, wanted: Size, onstop: (why: 'slow' | 'failed') => void): () => void {
  let stopped = false;
  let release = () => {};
  const hide = () => (canvas.style.visibility = 'hidden');
  const stop = () => {
    if (stopped) return;
    stopped = true;
    hide();
    release();
  };
  const giveUp = (why: 'slow' | 'failed', error?: unknown) => {
    if (stopped) return;
    if (error) console.error('The sharper picture stopped:', error);
    stop();
    onstop(why);
  };
  hide();

  void (async () => {
    const adapter = await navigator.gpu?.requestAdapter();
    const device = await adapter?.requestDevice();
    if (!device) throw new Error('webgpu-no-adapter');
    release = () => device.destroy();
    if (stopped) return release();
    void device.lost.then((info) => giveUp('failed', info.message || info.reason));
    device.onuncapturederror = (event) => giveUp('failed', event.error.message);

    const context = canvas.getContext('webgpu');
    if (!context) throw new Error('webgpu-no-canvas');
    const format = navigator.gpu.getPreferredCanvasFormat();
    context.configure({ device, format, alphaMode: 'opaque' });
    const pipeline = (code: string, entryPoint: string, target: GPUTextureFormat, layout: GPUBindGroupLayout) => {
      const module = device.createShaderModule({ code });
      return device.createRenderPipelineAsync({
        layout: device.createPipelineLayout({ bindGroupLayouts: [layout] }),
        vertex: { module, entryPoint: 'corners' },
        fragment: { module, entryPoint, targets: [{ format: target }] },
      });
    };
    const uniform: GPUBindGroupLayoutEntry = { binding: 0, visibility: GPUShaderStage.FRAGMENT, buffer: {} };
    const videoLayout = device.createBindGroupLayout({ entries: [uniform, { binding: 1, visibility: GPUShaderStage.FRAGMENT, externalTexture: {} }] });
    const pictureLayout = device.createBindGroupLayout({ entries: [uniform, { binding: 1, visibility: GPUShaderStage.FRAGMENT, texture: {} }] });
    const [copy, enlarge, finish] = await Promise.all([
      pipeline(COPY_SHADER, 'copy', 'rgba8unorm', videoLayout),
      pipeline(ENLARGE_SHADER, 'enlarge', 'rgba8unorm', pictureLayout),
      pipeline(SHARPEN_SHADER, 'sharpen', format, pictureLayout),
    ]);
    if (stopped) return;

    const numbers = device.createBuffer({ size: 32, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    /** A picture on the card that one pass draws and the next one reads. */
    const step = ({ width, height }: Size) => {
      const texture = device.createTexture({
        size: [width, height],
        format: 'rgba8unorm',
        usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING,
      });
      const view = texture.createView();
      const entries = [{ binding: 0, resource: { buffer: numbers } }, { binding: 1, resource: view }];
      return { view, group: device.createBindGroup({ layout: pictureLayout, entries }), destroy: () => texture.destroy() };
    };
    /** What one size of the picture and the window needs, kept from frame to frame. */
    let setup: { copied: ReturnType<typeof step>; enlarged: ReturnType<typeof step> | null } | null = null;
    /** The window, the screen's scale or the video changed its size since the last frame. */
    let moved = true;
    const parent = canvas.parentElement!;
    const load = new Load();
    /** When each frame the card still works on was handed over, the oldest first. */
    const working: number[] = [];
    let missed = false;
    let failures = 0;
    let callback = 0;
    let ratio = 0;
    let seen: Size = { width: 0, height: 0 };

    const clear = () => {
      setup?.copied.destroy();
      setup?.enlarged?.destroy();
      setup = null;
    };

    /** Places the canvas and makes its textures; none where the picture is left to the browser. */
    const arrange = (video: Size) => {
      clear();
      const shown = shownSize(video, wanted);
      const place = placement(parent.getBoundingClientRect(), shown, ratio, device.limits.maxTextureDimension2D);
      if (!place) return;
      // Setting the size clears the canvas, so only when it changed; the frame drawn next fills it.
      if (canvas.width !== place.width || canvas.height !== place.height) {
        canvas.width = place.width;
        canvas.height = place.height;
      }
      canvas.style.left = `${place.left}px`;
      canvas.style.top = `${place.top}px`;
      canvas.style.width = `${place.width / ratio}px`;
      canvas.style.height = `${place.height / ratio}px`;
      device.queue.writeBuffer(numbers, 0, new Float32Array([shown.width, shown.height, place.width, place.height, SHARPNESS]));
      setup = { copied: step(shown), enlarged: place.same ? null : step(place) };
    };

    const draw = () => {
      if (stopped || video.readyState < HTMLMediaElement.HAVE_CURRENT_DATA) return;
      const size = { width: video.videoWidth, height: video.videoHeight };
      if (moved || ratio !== devicePixelRatio || size.width !== seen.width || size.height !== seen.height) {
        moved = false;
        ratio = devicePixelRatio;
        seen = size;
        arrange(size);
      }
      if (!setup) return hide();
      try {
        const encoder = device.createCommandEncoder();
        const run = (what: GPURenderPipeline, group: GPUBindGroup, view: GPUTextureView) => {
          const pass = encoder.beginRenderPass({ colorAttachments: [{ view, loadOp: 'clear', storeOp: 'store' }] });
          pass.setPipeline(what);
          pass.setBindGroup(0, group);
          pass.draw(3);
          pass.end();
        };
        // The browser's texture lasts for this frame only, and so does its group.
        const source = device.importExternalTexture({ source: video });
        const entries = [{ binding: 0, resource: { buffer: numbers } }, { binding: 1, resource: source }];
        run(copy, device.createBindGroup({ layout: videoLayout, entries }), setup.copied.view);
        if (setup.enlarged) run(enlarge, setup.copied.group, setup.enlarged.view);
        run(finish, (setup.enlarged ?? setup.copied).group, context.getCurrentTexture().createView());
        device.queue.submit([encoder.finish()]);
        failures = 0;
      } catch (error) {
        // The video may be between two frames or two sizes: it shows itself until the next one.
        hide();
        if (++failures >= MAX_FAILURES) giveUp('failed', error);
        return;
      }
      canvas.style.visibility = 'visible';
      working.push(performance.now());
      const done = () => {
        working.shift();
        // The newest frame had to wait, and on a still picture no other may follow it.
        if (!missed) return;
        missed = false;
        draw();
      };
      device.queue.onSubmittedWorkDone().then(done, () => {});
    };

    const next = () => {
      if (stopped) return;
      callback = video.requestVideoFrameCallback(next);
      const late = working.length > 0 && performance.now() - working[0]! > STUCK_MS;
      if (load.frame(late)) return giveUp('slow');
      if (late) missed = true;
      else draw();
    };
    const resized = () => {
      moved = true;
      draw();
    };
    const sizes = new ResizeObserver(resized);
    release = () => {
      video.cancelVideoFrameCallback(callback);
      video.removeEventListener('emptied', hide);
      sizes.disconnect();
      device.destroy();
    };
    // Another stream starts in the same element: the last picture of this one must not stay over it.
    video.addEventListener('emptied', hide);
    callback = video.requestVideoFrameCallback(next);
    sizes.observe(parent);
    draw();
  })().catch((error) => giveUp('failed', error));

  return stop;
}
