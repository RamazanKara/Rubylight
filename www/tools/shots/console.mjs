/** Pictures of the PC's settings page: the real page from rust/web, with every answer made up here. No PC is asked. */

// node tools/shots/console.mjs <out folder> [scene ...]
// PLAYWRIGHT=<folder of playwright-core> CHROME=<Chrome or Chromium> [REPO=<Rubylight checkout to picture>]
import fs from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const [out, ...only] = process.argv.slice(2)
if (!out) throw new Error('node tools/shots/console.mjs <out folder> [scene ...]')
const repo = path.resolve(process.env.REPO ?? fileURLToPath(new URL('../../..', import.meta.url)))
const web = path.join(repo, 'rust/web')
const demo = path.join(repo, 'client/app/src/debug')
const playwright = process.env.PLAYWRIGHT ?? 'playwright-core'
process.env.PLAYWRIGHT_MODULE ??= playwright
const { chromium } = await import(path.isAbsolute(playwright) ? pathToFileURL(path.join(playwright, 'index.mjs')).href : playwright)
// The made-up PC of the project's own film: its answers fill in what a scene here does not say.
const film = createRequire(import.meta.url)(path.join(repo, 'docs/media/capture_console.cjs'))
const fromWeb = createRequire(path.join(web, 'package.json'))

const now = Math.floor(Date.now() / 1000)
const DAY = 86_400

/** Nightjar's sample library, so that the PC lists the games its apps show: title, store, installed. */
const titles = fs.readFileSync(path.join(demo, 'java/com/limelight/demo/DemoConsole.java'), 'utf8')
  .split('LIBRARY = {')[1].split('};')[0]
  .split('\n').map((line) => line.trim()).filter((line) => line.startsWith('{"'))
  .map((line) => line.replace(/^\{|\},?.*$/g, '').split(', ').map((field) => (field === 'null' ? null : field.replaceAll('"', ''))))
const playedDaysAgo = { 'Racing Game': 0, 'Open World': 1, 'Ocean Explorer': 3, 'Space Sim': 9, Brightwater: 12, Tidebreaker: 20, 'Wild Meridian': 45 }
const apps = titles.map(([name, store, installed], at) => ({
  uuid: `game-${at + 1}`,
  name,
  cmd: '',
  'working-dir': '',
  'prep-cmd': [],
  'image-path': `covers/${at + 1}.jpg`,
  ...(store ? { 'launcher-source': store, 'launcher-id': `${at + 1}`, 'synced-by': 'launcher' } : {}),
  ...(installed === '1' ? {} : { 'not-installed': true }),
  ...(name in playedDaysAgo ? { 'last-played': now - 600 - playedDaysAgo[name] * DAY } : {}),
}))
const racing = apps.find((app) => app.name === 'Racing Game')

/** What people name themselves, in each language. */
const names = {
  en: { locale: 'en-US', pc: 'Gaming PC', tv: 'Living room TV', phone: 'Phone', handheld: 'Handheld', laptop: 'Laptop', speakers: 'Speakers' },
  de: { locale: 'de-DE', pc: 'Gaming-PC', tv: 'Wohnzimmer-TV', phone: 'Handy', handheld: 'Handheld', laptop: 'Laptop', speakers: 'Lautsprecher' },
}

const perm = film.clients[0].perm
const stream = (name) => ({
  ...film.streamOf('tv', name, { width: 3840, height: 2160, fps: 60, video_format: 1, hdr: true, encoder_bitrate_kbps: 60_000, uptime_seconds: 2_537 }),
  capture_backend: 'idd-push',
  chroma: '420',
  bit_depth: 10,
  rtt_ms: 2.5,
  jitter_ms: 0.4,
})

/** The answers of a PC that runs Racing Game, or of one that was set up a minute ago and knows no device yet. */
function answer(url, say, scene) {
  const sessions = scene.fresh ? [] : [stream(say.tv)]
  switch (url.pathname) {
    case '/api/auth/status':
      return { status: true, credentials_configured: !scene.account, authenticated: !scene.account }
    case '/api/metadata':
      return {
        ...film.metadata,
        host_name: say.pc,
        ...(scene.fresh ? {} : { pc_address: '', pc_addresses: [] }),
        paired_devices: scene.fresh ? 0 : 4,
        audio_sinks: [{ id: 'speakers', name: say.speakers, description: '', adapter: '', default: true, virtual_sink: false }],
      }
    case '/api/config':
      return { enable_pairing: true }
    case '/api/clients/list':
      return {
        status: true,
        clients: (scene.fresh ? [] : ['tv', 'handheld', 'phone', 'laptop']).map((uuid) => ({ uuid, name: say[uuid], enabled: true, connected: uuid === 'tv', perm })),
      }
    case '/api/clients/pending':
      return { status: true, requests: scene.asks ? [{ uniqueid: 'tv', request_id: '1', name: say.tv, age_seconds: 6 }] : [] }
    case '/api/rtsp/sessions':
      return { status: true, sessions }
    case '/api/session/status':
      if (scene.fresh) return { status: true, activeSessions: 0, appRunning: false, appName: '', paused: false, running: false, app: null }
      return { status: true, activeSessions: 1, appRunning: true, appName: racing.name, paused: false, running: true, app: { name: racing.name, uuid: racing.uuid } }
    case '/api/apps':
      return { status: true, apps }
    case '/api/privacy-curtain':
      return { status: true, mode: 'off', active: false, emergency_dismissed: false, can_toggle: true, monitors_covered: 0 }
    case '/api/session/suspend':
      return { status: true, state: 'ready', reason: 'none', message: null, app_title: racing.name, suspended_count: 0 }
    case '/api/display/golden_status':
      return { status: true, exists: true, comparison_available: true, current_mismatch_reason: '' }
    default: {
      const reply = film.answer({ apps, streams: sessions, app: scene.fresh ? '' : racing.name })(url)
      if (process.env.ROUTES && reply.available === false && Object.keys(reply).length === 3) console.log(`  no answer of its own: ${url.pathname}`)
      return reply
    }
  }
}

/** What the monitor in the paper house shows: 16:9, and large enough to read from there. */
const monitor = { width: 1120, height: 630 }

/** The start page while a game runs, and the steps that lead there. */
const scenes = {
  home: {},
  // For the monitor in the paper house: without its words.
  idle: { wordless: true, langs: ['en'], times: ['night'] },
  account: { path: '/setup', account: true, fresh: true, window: monitor },
  pair: { path: '/devices?pair=qr', fresh: true, window: monitor },
  request: { path: '/devices', fresh: true, asks: true, pin: '5082', window: monitor },
}

const { createServer } = await import(pathToFileURL(fromWeb.resolve('vite')).href)
const { svelte } = await import(pathToFileURL(fromWeb.resolve('@sveltejs/vite-plugin-svelte')).href)
const { texts } = await import(pathToFileURL(path.join(web, 'i18n/plugin.mjs')).href)
// No config file: that one has a proxy to a real PC.
const server = await createServer({ root: web, configFile: false, plugins: [texts(), svelte()], logLevel: 'error', server: { host: '127.0.0.1', port: 0, hmr: false } })
await server.listen()
const base = `http://127.0.0.1:${server.httpServer.address().port}`
const browser = await chromium.launch({ headless: true, ...(process.env.CHROME ? { executablePath: process.env.CHROME } : {}) })

async function shoot(id, lang, time) {
  const scene = scenes[id]
  const say = names[lang]
  const theme = time === 'night' ? 'dark' : 'light'
  const context = await browser.newContext({
    viewport: scene.window ?? { width: 1360, height: 850 },
    deviceScaleFactor: 2,
    colorScheme: theme,
    reducedMotion: 'reduce',
    locale: say.locale,
  })
  await context.addInitScript((theme) => localStorage.setItem('butterpollo.theme', theme), theme)
  const page = await context.newPage()
  page.setDefaultTimeout(60_000)
  page.on('pageerror', (error) => console.log(`${id} ${lang} ${time}: ${error.message}`))
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url())
    if (url.origin !== base) return route.abort()
    if (!url.pathname.startsWith('/api/')) return route.continue()
    // The code is a pattern that looks like one: it leads nowhere.
    if (url.pathname === '/api/pairing/qr') return route.fulfill({ json: { ...film.pairingCodes, name: say.pc } })
    if (route.request().method() !== 'GET') return route.fulfill({ json: { status: true } })
    const cover = /^\/api\/apps\/game-(\d+)\/cover$/.exec(url.pathname)
    if (cover) return route.fulfill({ contentType: 'image/jpeg', body: fs.readFileSync(path.join(demo, `assets/demo/art/${cover[1]}.jpg`)) })
    return route.fulfill({ json: answer(url, say, scene) })
  })
  await page.goto(base + (scene.path ?? ''))
  await page.waitForLoadState('networkidle')
  // The version and the PC's address stay out.
  await page.addStyleTag({ content: film.HIDE_VERSION })
  if (scene.wordless) await page.addStyleTag({ content: '* { -webkit-text-fill-color: transparent !important; }' })
  if (scene.pin) await page.getByPlaceholder('PIN').fill(scene.pin)
  await page.evaluate(() => document.activeElement?.blur())
  await page.mouse.move(2, 2)
  await page.waitForTimeout(900)
  await page.screenshot({ path: path.join(out, scene.wordless ? 'idle-monitor.png' : `console-${id}-${lang}-${time}.png`) })
  await context.close()
}

fs.mkdirSync(out, { recursive: true })
try {
  const jobs = Object.entries(scenes).filter(([id]) => !only.length || only.includes(id))
    .flatMap(([id, scene]) => (scene.langs ?? ['en', 'de']).flatMap((lang) => (scene.times ?? ['night', 'day']).map((time) => [id, lang, time])))
  // One first: it lets Vite compile the pages before several ask at once.
  await shoot(...jobs[0])
  const rest = jobs.slice(1)
  await Promise.all(Array.from({ length: 4 }, async () => {
    for (let job; (job = rest.shift());) await shoot(...job)
  }))
} finally {
  await browser.close()
  await server.close()
}
