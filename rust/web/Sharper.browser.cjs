// The sharper picture (src/lib/webrtc/sharper.ts) drawn by a real browser on a real graphics card: its pixels,
// and that the plain video is back whenever the canvas has to go. It needs the full Chromium (`playwright install
// chromium`). Skipped without a card: Chromium's software one loses the device with the first frame.
const assert = require('node:assert/strict');
const { before, after, test } = require('node:test');
const { startViteServer } = require('./browser-warmup.cjs');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

let server, browser, base, gpu;
before(async () => {
  ({ server, base } = await startViteServer(__dirname));
  browser = await chromium.launch({
    headless: true, args: [
      '--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--autoplay-policy=no-user-gesture-required',
      ...(process.platform === 'linux' ? ['--enable-features=Vulkan', '--use-angle=vulkan'] : []),
    ],
    ...(process.env.CHROMIUM_EXECUTABLE ? { executablePath: process.env.CHROMIUM_EXECUTABLE } : { channel: 'chromium' }),
  });
  const page = await blank();
  gpu = await page.evaluate(async () => (await import('/src/lib/webrtc/sharper.ts')).canSharpen());
  await page.close();
});
after(async () => { await browser?.close(); await server?.close(); });

/** An empty page of the server, where WebGPU works and the modules load. */
async function blank(options) {
  const page = await browser.newPage(options);
  await page.route('**/blank', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html><body>' }));
  await page.goto(`${base}/blank`);
  return page;
}

/** A page with a video of `size` whose stream is `wanted`, in a window of `box`; what lies past `wanted` is red. */
async function open(t, { size = [320, 180], wanted = [320, 180], box = [640, 360] } = {}) {
  if (!gpu) return t.skip('no graphics card for WebGPU');
  const page = await blank({ viewport: { width: box[0], height: box[1] } });
  page.setDefaultTimeout(8000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => message.type() === 'error' && t.diagnostic(message.text()));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  await page.evaluate(async ({ size, wanted }) => {
    const { sharpen } = await import('/src/lib/webrtc/sharper.ts');
    const ask = GPUAdapter.prototype.requestDevice;
    window.devices = [];
    GPUAdapter.prototype.requestDevice = async function (...args) {
      const device = await ask.apply(this, args);
      window.devices.push(device);
      return device;
    };
    document.body.innerHTML = '<div style="position:fixed;inset:0;background:#000;z-index:99"><video autoplay muted style="width:100%;height:100%;object-fit:contain"></video><canvas style="position:absolute;visibility:hidden"></canvas></div>';
    const source = Object.assign(document.createElement('canvas'), { width: size[0], height: size[1] });
    const c = source.getContext('2d');
    // Grey on the left, white on the right, with a hard edge between them.
    window.paint = () => {
      c.fillStyle = '#f00';
      c.fillRect(0, 0, ...size);
      c.fillStyle = '#404040';
      c.fillRect(0, 0, wanted[0] / 2, wanted[1]);
      c.fillStyle = '#ffffff';
      c.fillRect(wanted[0] / 2, 0, wanted[0] / 2, wanted[1]);
    };
    window.paint();
    setInterval(window.paint, 33);
    window.video = document.querySelector('video');
    window.canvas = document.querySelector('canvas');
    window.stops = [];
    const { Load } = await import('/src/lib/webrtc/sharper.ts');
    window.pretend = cost => {
      const frame = Load.prototype.frame;
      Load.prototype.frame = function (...args) {
        this.cost = cost;
        Load.prototype.frame = frame;
        return frame.apply(this, args);
      };
    };
    window.start = () => sharpen(window.video, window.canvas, { width: wanted[0], height: wanted[1] }, why => window.stops.push(why));
    window.video.srcObject = source.captureStream(30);
    await window.video.play();
  }, { size, wanted });
  return page;
}
const shown = page => page.waitForFunction(() => window.canvas.style.visibility === 'visible');
const gone = page => page.waitForFunction(() => window.canvas.style.visibility === 'hidden');

/** The colours the page shows at the given points. */
async function colours(page, points) {
  const shot = (await page.screenshot()).toString('base64');
  return page.evaluate(async ({ shot, points }) => {
    const image = new Image();
    image.src = `data:image/png;base64,${shot}`;
    await image.decode();
    const c = Object.assign(document.createElement('canvas'), { width: image.width, height: image.height }).getContext('2d');
    c.drawImage(image, 0, 0);
    return points.map(([x, y]) => [...c.getImageData(x, y, 1, 1).data.slice(0, 3)]);
  }, { shot, points });
}
const near = (got, want, where) => got.forEach((value, i) => assert.ok(Math.abs(value - want[i]) <= 6, `${where}: ${got} is not ${want}`));

test('An enlarged picture keeps its colours up to every edge and has a sharp one inside', async t => {
  const page = await open(t);
  if (!page) return;
  await page.evaluate(() => void window.start());
  await shown(page);
  assert.deepEqual(await page.evaluate(() => [window.canvas.width, window.canvas.height]), [640, 360]);
  const at = [[2, 2], [2, 357], [300, 180], [340, 180], [637, 2], [637, 357]];
  const got = await colours(page, at);
  got.forEach((colour, i) => near(colour, at[i][0] < 320 ? [64, 64, 64] : [255, 255, 255], at[i]));
  // The browser's own stretching smears the edge over four pixels or so.
  const [left, right] = await colours(page, [[317, 180], [322, 180]]);
  assert.ok(left[0] < 90 && right[0] > 235, `the edge is soft: ${left} to ${right}`);
});

test('A picture at its own size and one with an encoder’s padding show nothing past their edge', async t => {
  for (const box of [[320, 180], [640, 360]]) {
    const page = await open(t, { size: [320, 192], wanted: [320, 180], box });
    if (!page) return;
    await page.evaluate(() => void window.start());
    await shown(page);
    near((await colours(page, [[4, box[1] - 1]]))[0], [64, 64, 64], `the last row of ${box}`);
  }
});

test('The video itself shows in a small window, between two streams and after a stop', async t => {
  const page = await open(t);
  if (!page) return;
  await page.evaluate(() => void (window.stop = window.start()));
  await shown(page);
  await page.evaluate(() => window.pretend(30));
  await page.waitForTimeout(100);
  await page.setViewportSize({ width: 200, height: 120 });
  await gone(page);
  // The card has nothing to do now, so what a frame cost before says nothing about it.
  await page.waitForTimeout(3500);
  assert.deepEqual(await page.evaluate(() => window.stops), []);
  await page.setViewportSize({ width: 800, height: 450 });
  await shown(page);
  assert.equal(await page.evaluate(() => window.canvas.width), 800);
  await page.evaluate(() => { window.media = window.video.srcObject; window.video.srcObject = null; });
  await gone(page);
  await page.evaluate(async () => { window.video.srcObject = window.media; await window.video.play(); });
  await shown(page);
  await page.evaluate(() => window.stop());
  assert.equal(await page.evaluate(() => window.canvas.style.visibility), 'hidden');
  assert.deepEqual(await page.evaluate(() => window.stops), [], 'a stop from the page is no failure');
});

test('Switching on and off quickly leaves one picture at work, and a lost card leaves the video', async t => {
  const page = await open(t);
  if (!page) return;
  await page.evaluate(async () => {
    for (let i = 0; i < 4; i++) {
      const stop = window.start();
      await new Promise(done => setTimeout(done, i * 15));
      stop();
    }
    window.start();
  });
  await shown(page);
  assert.deepEqual(await page.evaluate(() => window.stops), []);
  await page.evaluate(() => window.devices.at(-1).destroy());
  await page.waitForFunction(() => window.stops.length > 0);
  assert.deepEqual(await page.evaluate(() => [window.stops, window.canvas.style.visibility]), [['failed'], 'hidden']);
});
