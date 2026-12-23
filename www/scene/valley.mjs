/** Takes the picture at the end of every page: a friend's cabin, and the paper house with the game across the valley.
 *
 *    SITE=http://127.0.0.1:4321 node scene/valley.mjs             both lights, about half a minute
 *    SITE=… node scene/valley.mjs <folder>                        somewhere else, to compare
 *
 *  What it needs is in camera.mjs. Run it again when the scene or its light has changed. */

import { mkdirSync } from 'node:fs'
import sharp from 'sharp'
import { at, close, empty, save, toBuffer } from './camera.mjs'

/** Where one stands: behind the cabin, a little to the right. The lens is given as in src/engine/lens.ts. */
const lens = { eye: [4, -112, 7], pitch: -2, span: 0.936, x: -0.112, y: 0.0136 }
const size = [3600, 800]
/** Part of the picture that a phone shows, and the size it gets. */
const small = { left: 960, top: 0, width: 1680, height: 800, to: 1512 }
/** The cabin before the game has arrived, in pixels of the large picture. */
const cabin = { left: 1200, top: 376, width: 560, height: 372 }
const home = { screens: ['monitor', 'tv', 'handheld', 'laptop'], there: ['in study', 'in living', 'in bed', 'in kitchen'] }
/** From outside one doesn't see the small screens, so what they light is brighter than it would be. */
const glow = { handheld: 3.2, laptop: 9, cabin: 3 }

/** Seen from this far up, two spots show that no other view does: a gap between two hills, and the shadow of the house's
 *  terrace, which the land repeats without the house. They are filled from above and below. left, right, top, bottom. */
const spots = [
  [416, 512, 400, 426],
  [190, 330, 568, 594],
  [0, 134, 594, 612],
]

async function mended(picture) {
  const { data, info } = await sharp(picture, { limitInputPixels: false })
    .resize({ width: size[0], kernel: 'lanczos3' })
    .removeAlpha()
    .raw()
    .toBuffer({ resolveWithObject: true })
  const { width, height, channels } = info
  const tone = (x, y, c) => (data[(y * width + x) * channels + c] + data[((y + 1) * width + x) * channels + c]) / 2
  for (const [left, right, top, bottom] of spots) {
    for (let x = left; x < right; x++) {
      const soft = Math.min(1, (x - left + 1) / 14, (right - x) / 14)
      for (let c = 0; c < channels; c++) {
        const [above, below] = [tone(x, top - 3, c), tone(x, bottom + 2, c)]
        for (let y = top; y < bottom; y++) {
          const i = (y * width + x) * channels + c
          const k = (y - top + 1) / (bottom - top + 1)
          data[i] = Math.round(data[i] + (above + (below - above) * k - data[i]) * soft)
        }
      }
    }
  }
  return sharp(data, { raw: { width, height, channels } })
}

const only = process.argv[2]
const folder = only ? `${only.replace(/\/$/, '')}/` : at('../src/components/foot/')
mkdirSync(folder, { recursive: true })

try {
  const page = await empty({ width: 1280, height: 720 })
  // from here one looks over a hundred metres, and the page's lens is made for ten centimetres as well: screens would flicker
  await page.route('**/engine/lens.ts*', async (route) => {
    const answer = await route.fetch()
    await route.fulfill({ response: answer, body: (await answer.text()).replace(/(const near =) ?0?\.05/, '$1 12') })
  })
  await page.evaluate(async () => {
    const [{ fetchStage }, { World }, { power }, { Game }, { Drive }] = await Promise.all(
      ['stage', 'world', 'mood', 'game', 'drive'].map((name) => import(/* @vite-ignore */ `/src/engine/${name}.ts`)),
    )
    const canvas = document.querySelector('canvas')
    const gl = canvas.getContext('webgl2', { antialias: true, alpha: false, preserveDrawingBuffer: true, powerPreference: 'high-performance' })
    const world = new World(gl, await fetchStage('/world/'))
    const game = new Game(gl, await (await fetch('/world/car.bin')).arrayBuffer(), 1920, 1080, 4)
    const drive = new Drive(11)
    for (let i = 0; i < 60 * 9; i++) drive.step(1 / 60, null)
    const { file } = world.stage
    const names = Object.keys(file.screens)
    for (let i = 0; i < 600 && !(world.ready() && game.ready()); i++) await new Promise((done) => setTimeout(done, 16))
    window.take = ({ lens, size, screens, there, glow }, day) => {
      // drawn at twice the size: smoother edges
      ;[canvas.width, canvas.height] = size.map((n) => n * 2)
      const light = Object.fromEntries(screens.map((name) => [file.rooms[file.screens[name].room], { game: power[name] * (glow[name] ?? 1) }]))
      const now = {
        lens,
        day,
        ride: 0,
        sheets: [],
        time: 3,
        turn: 0.3,
        ruby: 1,
        veil: [0, 1, 0],
        moon: [0, 0, 0],
        shows: Object.fromEntries(names.map((name) => [name, { play: screens.includes(name) ? 1 : 0, idle: 0 }])),
        there: Object.fromEntries(there.map((guest) => [guest, 1])),
        screens: { ...light, outside: { game: 5 } },
      }
      const pictures = { game: game.texture, wide: game.width, home: game.texture, parts: {}, sheen: [0.02, 0.012, 0.01] }
      for (let i = 0; i < 3; i++) {
        game.draw(drive, 1 / 60, 0)
        world.draw(now, pictures, 1)
      }
      return canvas.toDataURL('image/png')
    }
  })
  const take = async (screens, day) =>
    mended(toBuffer(await page.evaluate(([what, day]) => window.take(what, day), [{ lens, size, there: home.there, glow, screens }, day])))
  for (const [light, day] of [
    ['night', 0],
    ['day', 1],
  ]) {
    const picture = await (await take([...home.screens, 'cabin'], day)).png({ compressionLevel: 1 }).toBuffer()
    await save(picture, `${folder}valley-${light}.avif`, size[0])
    const { to, ...part } = small
    await save(await sharp(picture).extract(part).png({ compressionLevel: 1 }).toBuffer(), `${folder}valley-${light}-less.avif`, to)
  }
  const dark = await (await take(home.screens, 0)).extract(cabin).png({ compressionLevel: 1 }).toBuffer()
  await save(dark, `${folder}cabin-night.avif`, cabin.width)
} finally {
  await close()
}
