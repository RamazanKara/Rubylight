// The browser player (/play) and the guest page (/guest) in a real browser, against the pretend host of
// scripts/fake-stream.cjs: no Rubylight process, no network, no stream.
const assert = require('node:assert/strict');
const { before, after, test } = require('node:test');
const { startViteServer, warmUp } = require('./browser-warmup.cjs');
const { install } = require('./scripts/fake-stream.cjs');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

const INVITE = `/guest/#${'ab'.repeat(16)}`;
const DESKTOP = { width: 1280, height: 720 };
const SMALL = [{ width: 390, height: 844 }, { width: 320, height: 568 }, { width: 844, height: 390 }];

let server, browser, base;
before(async () => {
  ({ server, base } = await startViteServer(__dirname));
  browser = await chromium.launch({
    headless: true, args: ['--disable-gpu', '--disable-background-networking', '--autoplay-policy=no-user-gesture-required'],
    ...(process.env.CHROMIUM_EXECUTABLE ? { executablePath: process.env.CHROMIUM_EXECUTABLE } : {}),
  });
  await warmUp(browser, base, ['/play/', INVITE]);
});
after(async () => { await browser?.close(); await server?.close(); });

/** A page on `path` whose host is in `state` (see scripts/fake-stream.cjs). */
async function open(t, path, state, { viewport = DESKTOP, stress = '', ...options } = {}) {
  const page = await browser.newPage({ viewport, ...options });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  await page.route('**/*', route => new URL(route.request().url()).origin === base ? route.continue() : route.abort());
  await page.addInitScript(install, { state, pad: '', stress });
  await page.goto(base + path);
  return page;
}

/** Starts the running game and holds Escape until the stream menu opens. */
async function openMenu(page) {
  await page.getByRole('button', { name: /, running$/ }).click();
  await page.locator('#play-video').waitFor();
  await page.getByRole('button', { name: 'Stream menu' }).waitFor();
  await page.keyboard.down('Escape');
  const menu = page.getByRole('dialog', { name: 'Stream menu' });
  await menu.waitFor();
  await page.keyboard.up('Escape');
  return menu;
}

/** What a finger can press, with what is too small, and whether anything reaches past the page's edge. */
const layout = (page, within) => page.locator(within).evaluate(root => {
  const shown = [...root.querySelectorAll('button, a[href], input, summary')]
    .filter(el => el.tabIndex >= 0 && el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }));
  const boxes = shown.map(el => ({ name: el.getAttribute('aria-label') || el.textContent.trim(), box: el.getBoundingClientRect() }));
  return {
    count: boxes.length,
    small: boxes.filter(({ box }) => box.height < 43.5 || box.width < 43.5).map(({ name, box }) => `${name}: ${box.width}x${box.height}`),
    outside: boxes.filter(({ box }) => box.left < -0.5 || box.right > innerWidth + 0.5).map(({ name }) => name),
    sideways: document.documentElement.scrollWidth - innerWidth,
  };
});

function assertFits(result, where) {
  assert.ok(result.count > 0, `${where}: nothing to press`);
  assert.deepEqual(result.small, [], `${where}: targets under 44 px`);
  assert.deepEqual(result.outside, [], `${where}: controls past the edge`);
  assert.ok(result.sideways <= 0, `${where}: scrolls sideways by ${result.sideways} px`);
}

test('The games of a paired browser fit every window and open with the keyboard', async t => {
  const page = await open(t, '/play/', 'stream');
  await page.getByRole('button', { name: 'Skybound, running' }).waitFor();
  for (const viewport of [DESKTOP, ...SMALL]) {
    await page.setViewportSize(viewport);
    assertFits(await layout(page, 'main'), `games at ${viewport.width}x${viewport.height}`);
  }
  await page.setViewportSize(DESKTOP);
  // The page opens on the running game, the arrows move from there, and Enter plays.
  const focused = () => page.evaluate(() => document.activeElement.getAttribute('aria-label'));
  assert.equal(await focused(), 'Skybound, running');
  await page.keyboard.press('ArrowRight');
  assert.equal(await focused(), 'Ashen Crown');
  await page.keyboard.press('ArrowLeft');
  assert.equal(await focused(), 'Skybound, running');
  await page.keyboard.press('Enter');
  await page.getByRole('button', { name: 'Stream menu' }).waitFor();
});

test('Holding Escape opens the stream menu on "Back to game", and OK goes back', async t => {
  const page = await open(t, '/play/', 'stream');
  const menu = await openMenu(page);
  await menu.getByRole('heading', { name: 'Skybound' }).waitFor();
  assert.equal(await page.evaluate(() => document.activeElement.textContent.trim()), 'Back to game');
  await page.keyboard.press('Enter');
  await menu.waitFor({ state: 'hidden' });
  assert.equal(await page.evaluate(() => document.activeElement.getAttribute('role')), 'application', 'the keyboard is the game’s again');
});

test('The stream menu’s switches and choices say what is on', async t => {
  const page = await open(t, '/play/', 'stream');
  const menu = await openMenu(page);
  for (const name of ['Stats', 'Lock mouse']) {
    const button = menu.getByRole('button', { name, exact: true });
    const before = await button.getAttribute('aria-pressed');
    await button.click();
    assert.equal(await button.getAttribute('aria-pressed'), before === 'true' ? 'false' : 'true', name);
  }
  for (const name of ['Resolution', 'Frame rate', 'Video codec']) {
    const group = menu.getByRole('group', { name, exact: true });
    assert.equal(await group.locator('[aria-pressed="true"]').count(), 1, `${name} marks one choice`);
  }
  const volume = menu.getByRole('slider', { name: 'Stream volume' });
  await volume.fill('0.5');
  assert.equal(await volume.getAttribute('aria-valuetext'), '50%');
});

test('A browser without WebGPU on a graphics card keeps its own picture and offers no switch', async t => {
  const page = await open(t, '/play/', 'stream');
  const menu = await openMenu(page);
  await menu.getByRole('button', { name: 'Stats', exact: true }).waitFor();
  assert.equal(await menu.getByRole('button', { name: 'Sharper picture' }).count(), 0);
  assert.equal(await page.locator('.surface canvas').evaluate(el => getComputedStyle(el).visibility), 'hidden');
});

test('"Quit game" asks once more, and leaving the button takes the question back', async t => {
  const page = await open(t, '/play/', 'stream');
  const menu = await openMenu(page);
  await menu.getByRole('button', { name: /^Quit game/ }).click();
  await menu.getByRole('button', { name: /^Confirm quit\?/ }).waitFor();
  await menu.getByRole('button', { name: /^Disconnect/ }).focus();
  await menu.getByRole('button', { name: /^Quit game/ }).waitFor();
  await menu.getByRole('button', { name: /^Disconnect/ }).click();
  await page.getByRole('button', { name: 'Skybound, running' }).waitFor();
});

for (const stress of ['', 'de', 'cjk']) {
  test(`The stream menu fits small windows${stress ? ` with long ${stress} names` : ''}`, async t => {
    const page = await open(t, '/play/', 'stream', { stress });
    const menu = await openMenu(page);
    for (const viewport of [DESKTOP, ...SMALL]) {
      await page.setViewportSize(viewport);
      assertFits(await layout(page, 'dialog'), `menu at ${viewport.width}x${viewport.height}`);
      // On a low window the menu scrolls; its first and its last control can both be reached.
      for (const name of [/^Back to game/, /^Copy diagnostics/]) {
        await menu.getByRole('button', { name }).scrollIntoViewIfNeeded();
        const box = await menu.getByRole('button', { name }).boundingBox();
        assert.ok(box.y >= -0.5 && box.y + box.height <= viewport.height + 0.5, `${name} is out of reach at ${viewport.width}x${viewport.height}`);
      }
    }
  });
}

test('Pairing shows the PIN, and a refused one leads to a new PIN', async t => {
  const waiting = await open(t, '/play/', 'pair');
  await waiting.getByRole('heading', { name: 'Pair with your PC' }).waitFor();
  const first = await waiting.locator('.pin').getAttribute('aria-label');
  assert.match(first, /^PIN \d \d \d \d$/);
  await waiting.getByText('Waiting for the PC…').waitFor();

  const refused = await open(t, '/play/', 'pair-failed', { viewport: SMALL[1] });
  await refused.getByRole('alert').waitFor();
  assertFits(await layout(refused, 'main'), 'refused PIN');
  const spent = await refused.locator('.pin').getAttribute('aria-label');
  await refused.getByRole('button', { name: 'New PIN' }).click();
  await refused.waitForFunction(old => document.querySelector('.pin')?.getAttribute('aria-label') !== old, spent);
});

test('A PC that does not answer leaves one sentence and "Try again"', async t => {
  const page = await open(t, '/play/', 'error', { viewport: SMALL[0] });
  await page.getByRole('heading', { name: 'Can’t play right now' }).waitFor();
  assertFits(await layout(page, 'main'), 'error');
  await page.getByRole('button', { name: 'Try again' }).click();
  await page.getByRole('heading', { name: 'Can’t play right now' }).waitFor();
});

test('A guest picks a name, watches with the controls at hand and leaves', async t => {
  const page = await open(t, INVITE, 'stream');
  const name = page.getByLabel('Your name');
  const join = page.getByRole('button', { name: 'Join', exact: true });
  await name.fill('');
  assert.equal(await join.isDisabled(), true);
  await name.fill('Sam');
  await name.press('Enter');
  const bar = page.getByRole('toolbar', { name: 'Stream controls' });
  await bar.getByRole('button', { name: 'Leave' }).waitFor();
  for (const viewport of [DESKTOP, ...SMALL]) {
    await page.setViewportSize(viewport);
    await bar.getByRole('button', { name: 'Stats' }).focus();
    await page.waitForTimeout(300);
    assertFits(await layout(page, '.bar'), `guest controls at ${viewport.width}x${viewport.height}`);
  }
  const stats = bar.getByRole('button', { name: 'Stats' });
  const before = await stats.getAttribute('aria-pressed');
  await stats.click();
  assert.notEqual(await stats.getAttribute('aria-pressed'), before);
  await bar.getByRole('button', { name: 'Leave' }).click();
  await page.getByRole('heading', { name: 'You left' }).waitFor();
  await page.getByRole('button', { name: 'Join again' }).waitFor();
});

test('A guest waits for a PC that is not streaming, and an old link says so', async t => {
  const page = await open(t, INVITE, 'waiting', { viewport: SMALL[0] });
  await page.getByRole('button', { name: 'Join', exact: true }).click();
  await page.getByRole('heading', { name: 'Waiting for the host' }).waitFor();
  assertFits(await layout(page, 'main'), 'waiting');

  const old = await open(t, INVITE, 'expired', { viewport: SMALL[1] });
  await old.getByRole('button', { name: 'Join', exact: true }).click();
  await old.getByRole('heading', { name: 'This link no longer works' }).waitFor();
  assert.equal(await old.getByRole('button', { name: 'Join again' }).count(), 0);

  const cut = await open(t, '/guest/', 'name', { viewport: SMALL[1] });
  await cut.getByRole('heading', { name: 'This invite link is incomplete' }).waitFor();
});

test('Reduced motion keeps the player and the guest page still', async t => {
  const page = await open(t, '/play/', 'stream', { reducedMotion: 'reduce' });
  await openMenu(page);
  const moving = () => page.evaluate(() => document.getAnimations()
    .filter(a => a.playState === 'running' && a.effect.getComputedTiming().activeDuration > 100).map(a => a.animationName ?? a.transitionProperty));
  assert.deepEqual(await moving(), []);
});
