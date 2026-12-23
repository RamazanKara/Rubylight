/** Takes the still pictures of the home page from the paper house itself, and the two pictures that links to the site show.
 *
 *    npm run dev                                             in another window
 *    SITE=http://127.0.0.1:4321 node scene/stills.mjs        all of them, about two minutes
 *    SITE=… node scene/stills.mjs hero-wide og wall          only some
 *
 *  What it needs is in camera.mjs. Run it again when the scene, its light or a view has changed. */

import { mkdirSync, writeFileSync } from 'node:fs'
import sharp from 'sharp'
import { at, browser, close, empty, report, save, site, toBuffer } from './camera.mjs'
import { frames, stylesheet } from './frames.mjs'

/** One picture on its way: what is shown of it, and at which millisecond (src/components/home/pictures.ts says when). */
const flying = [{ name: 'one-monitor', ms: 0 }, { name: 'one-pieces', ms: 4.3 }, { name: 'one-opening', ms: 6 }, { name: 'one-handheld', ms: 8 }]

const only = process.argv.slice(2)
const wanted = (name) => !only.length || only.includes(name)
const folder = at('../src/assets/stills/')
mkdirSync(folder, { recursive: true })
writeFileSync(at('../src/components/home/stills.css'), stylesheet())

async function stills() {
  const page = await empty({ width: 800, height: 600 })
  await page.evaluate(async () => {
    const [{ Show }, { Drive }, { plans, trips, last }, { idle, work }] = await Promise.all(['engine/show', 'engine/drive', 'engine/places', 'data/idle'].map((name) => import(/* @vite-ignore */ `/src/${name}.ts`)))
    const canvas = document.querySelector('canvas')
    canvas.style.cssText = 'display:block;width:800px;height:600px'
    const show = await Show.open({
      canvas, folder: '/world/', home: { url: '/src/assets/idle.webp', parts: { ...idle, laptop: work } },
      stops: (file) => plans.map(({ place, on, work, pass, wide }) => ({ view: file.views[place], on, area: wide, outside: place === 'house', ...(work && { work }), ...(pass && { pass }) })).concat({ view: file.views.living, on: ['tv'], area: [0, 1, 0, 1] }),
      trip: () => trips.wide, last: () => last.wide, before: () => undefined, ready: () => undefined, lost: (why) => console.log(why),
    })
    // it draws when it is told to, and otherwise not
    show.stopped = true
    cancelAnimationFrame(show.frame)
    window.take = ({ stop, view: { eye, pitch }, region: [left, right, bottom, top], moon, shade, veil }, day, width) => {
      const aspect = (top - bottom) / (right - left)
      canvas.style.width = `${width}px`
      canvas.style.height = `${Math.round(width * aspect)}px`
      show.measure()
      const lens = { eye, pitch, span: right - left, x: (left + right) / 2, y: (bottom + top) / 2 }
      const dressed = (now) => ({ ...now, lens: { ...now.lens, ...lens }, moon, veil: veil ? [...shade, day ? -0.7 : 0.46] : [0, 1, 0] })
      // the live picture's first moment (Show.open)
      Object.assign(show, { drive: new Drive(), time: 0, day, light: null, sun: day })
      Object.assign(show.game, { clock: 0, cameraX: null })
      for (let i = 0; i < 150; i++) show.drive.step(1 / 60, null)
      if (stop === undefined) {
        const { draw } = show.world
        show.light = day
        show.world.draw = function (now, ...rest) { return draw.call(this, dressed(now), ...rest) }
        show.draw(1 / 60)
        delete show.world.draw
      } else {
        const { journey } = show
        Object.assign(journey, { at: stop, goal: stop, leap: null, pace: 0 })
        const own = Object.getPrototypeOf(journey).moment
        journey.moment = function (...given) { return dressed(own.apply(this, given)) }
        show.draw(1 / 60)
        delete journey.moment
      }
      return canvas.toDataURL('image/png')
    }
    /** The one picture at this millisecond, in the middle of nothing (engine/trip.ts). */
    window.fly = (ms, width, height) => {
      canvas.style.width = `${width}px`
      canvas.style.height = `${height}px`
      show.measure()
      Object.assign(show, { light: null })
      // the screens' sizes in a wide window, and both in the middle
      const { monitor: [, , wide], handheld: [, , small] } = trips.wide
      Object.assign(show.trip, { now: ms, layout: { ...show.trip.layout, monitor: [0.5, 0.5, 0.66], handheld: [0.5, 0.5, (0.66 * small) / wide], ring: [0.34, 0.25] } })
      show.draw(1 / 60)
      show.trip.now = -1
      return canvas.toDataURL('image/png')
    }
  })

  for (const frame of frames.filter(({ name }) => wanted(name))) {
    for (const light of frame.lights) {
      // drawn at twice the size: smoother edges
      const picture = toBuffer(await page.evaluate(([frame, day, width]) => window.take(frame, day, width), [frame, light === 'day' ? 1 : 0, frame.width * 2]))
      await save(picture, `${folder}${frame.name}-${light}.avif`, frame.width)
      if (frame.less) await save(picture, `${folder}${frame.name}-${light}-less.avif`, frame.less)
      if (frame.name === 'hero-wide' && light === 'night') await sharp(picture, { limitInputPixels: false }).resize({ width: 1440 }).webp({ quality: 78, effort: 6 }).toFile(`${folder}hero-plain.webp`)
    }
  }
  if (wanted('one')) for (const { name, ms } of flying) await save(await page.evaluate((ms) => window.fly(ms, 3200, 2880), ms), `${folder}${name}.avif`, 1600)
  await page.close()
}

/** What a chat or a social network shows for a link: the top of the page, without its bar and buttons. */
async function og() {
  mkdirSync(at('../public/og/'), { recursive: true })
  for (const [lang, path] of [['en', '/'], ['de', '/de/']]) {
    // a German browser is sent from / to /de/
    const page = await browser.newPage({ viewport: { width: 1200, height: 630 }, deviceScaleFactor: 1, locale: lang === 'en' ? 'en-US' : 'de-DE' })
    await page.goto(site + path)
    await page.waitForSelector('.playing', { timeout: 60_000 })
    await page.addStyleTag({ content: `
      .site-head .links, .site-head .tools, .desk, .small, .actions, astro-dev-toolbar { display: none !important }
      .site-head .brand { font-size: 34px !important; gap: 14px !important }
      .site-head .brand svg { inline-size: 46px !important; block-size: 46px !important }
      .site-head .bar { block-size: 132px !important }
      .hero { padding-block: 96px 0 !important }
      .hero .words { inline-size: 54% !important }
      .hero .display { font-size: 64px !important }
      .hero .lead { font-size: 27px !important; line-height: 1.45 !important; margin-block-start: 26px !important; max-inline-size: 30ch !important }` })
    await page.waitForTimeout(2500)
    const file = at(`../public/og/${lang}.jpg`)
    await sharp(await page.screenshot()).jpeg({ quality: 88, chromaSubsampling: '4:4:4', mozjpeg: true }).toFile(file)
    report(file)
    await page.close()
  }
}

/** What a link to the list of features shows: its headline, and some of the little rooms with the light on. */
async function wall() {
  const rooms = ['library', 'dualsense', 'internet', 'power', 'split-screen', 'files', 'frame-warp', 'invite', 'clips']
  for (const [lang, path] of [['en', '/features/'], ['de', '/de/features/']]) {
    const page = await browser.newPage({ viewport: { width: 1200, height: 630 }, deviceScaleFactor: 1 })
    await page.goto(site + path)
    await page.evaluate(async (rooms) => {
      const [brand, title] = ['.site-head .brand', 'h1'].map((name) => document.querySelector(name).cloneNode(true))
      const words = Object.assign(document.createElement('div'), { className: 'card-words' })
      const wall = Object.assign(document.createElement('div'), { className: 'card-wall' })
      words.append(brand, title)
      for (const name of rooms) {
        const room = wall.appendChild(document.createElement('div'))
        const sheet = room.appendChild(new Image())
        sheet.src = `/src/assets/boxes/${name}-night.avif`
        await sheet.decode()
      }
      document.documentElement.dataset.theme = 'dark'
      document.body.replaceChildren(words, wall)
    }, rooms)
    await page.addStyleTag({ content: `
      astro-dev-toolbar { display: none !important }
      body { position: relative; block-size: 630px; overflow: hidden; background: #0b0a12 !important }
      .card-words { position: absolute; inset: 0 auto 0 64px; inline-size: 400px; display: flex; flex-direction: column; justify-content: center; gap: 40px }
      .card-words .brand { font-size: 34px !important; gap: 14px !important }
      .card-words .brand svg { inline-size: 46px !important; block-size: 46px !important }
      .card-words h1 { font-size: 68px !important; line-height: 1.04 !important; margin: 0 !important }
      .card-wall { position: absolute; inset: -11px auto auto 482px; display: grid; grid-template-columns: repeat(3, 250px); gap: 14px }
      .card-wall div { block-size: 208px; overflow: hidden }
      .card-wall img { block-size: 100%; inline-size: 1200%; max-inline-size: none; translate: -91.6667% }` })
    await page.waitForTimeout(500)
    const file = at(`../public/og/features-${lang}.jpg`)
    await sharp(await page.screenshot()).jpeg({ quality: 88, chromaSubsampling: '4:4:4', mozjpeg: true }).toFile(file)
    report(file)
    await page.close()
  }
}

try {
  if ([...frames.map(({ name }) => name), 'one'].some(wanted)) await stills()
  if (wanted('og')) await og()
  if (wanted('wall')) await wall()
} finally {
  await close()
}
