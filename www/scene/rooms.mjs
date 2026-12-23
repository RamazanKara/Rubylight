/** Takes the pictures of single rooms for /works/, /pc/ and /nightjar/ from the paper house: by night and by day, and those
 *  for /nightjar/ with the screen off as well.
 *
 *    SITE=http://127.0.0.1:4321 node scene/rooms.mjs             all of them, about a minute
 *    SITE=… node scene/rooms.mjs tv desk                         only some
 *
 *  What it needs is in camera.mjs. Run it again when the scene or its light has changed. */

import { mkdirSync } from 'node:fs'
import { at, close, empty, save } from './camera.mjs'

/** place: a view of the stage; area: where that view's box lies in the picture (left, right, bottom, top); screens: which
 *  ones play; there: who is in the room; moon: where it hangs, from the lower left, 0 to 1, and how large it is; glow: how
 *  much more light a screen gives; always: there is no picture with the screen off */
const four = [1280, 960]
/** From outside one doesn't see the small screens, so what they light is brighter than it would be. */
const glow = { handheld: 3.2, laptop: 9 }
const rooms = {
  tv: { place: 'living', screens: ['tv'], there: ['in living'], area: [0.2, 0.9, 0.1, 0.86], size: four },
  // the Nightjar page shows this one without its left quarter, so the hands stay on the right of that
  handheld: { place: 'bed', screens: ['handheld'], there: ['in bed'], area: [0.3, 0.98, 0.06, 0.8], size: four },
  phone: { place: 'train', screens: ['train'], there: [], area: [0.26, 0.64, 0.1, 0.68], always: true, moon: [0.2, 0.7], size: four },
  laptop: { place: 'cabin', screens: ['cabin'], there: [], area: [0.3, 0.88, 0.08, 0.94], always: true, moon: [0.2, 0.86], size: four },
  desk: { place: 'study', screens: ['monitor'], there: ['in study'], area: [0.14, 0.94, 0.08, 0.92], always: true, size: four },
  // the top of /pc/: the PC in the attic, and the same game in every room; beside its words, and above them on a phone
  pc: { place: 'house', screens: ['monitor', 'tv', 'handheld', 'laptop'], there: ['in study', 'in living', 'in bed', 'in kitchen'], area: [0.585, 0.905, 0.05, 0.93], always: true, moon: [0.938, 0.77], glow, size: [2400, 1350] },
  // for a very wide window: the house stands beside the words in its middle, and the valley goes on to both sides
  'pc-wide': { place: 'house', screens: ['monitor', 'tv', 'handheld', 'laptop'], there: ['in study', 'in living', 'in bed', 'in kitchen'], area: [0.51, 0.636, 0.05, 0.93], always: true, moon: [0.656, 0.77, 0.0071], glow, size: [5400, 1200] },
  'pc-tall': { place: 'house', screens: ['monitor', 'tv', 'handheld', 'laptop'], there: ['in study', 'in living', 'in bed', 'in kitchen'], area: [0.14, 0.86, 0.06, 0.9], always: true, moon: [0.88, 0.8], glow, size: [1080, 1200] },
}
const only = process.argv.slice(2)
const folder = at('../src/components/works/rooms/')
mkdirSync(folder, { recursive: true })

try {
  const page = await empty({ width: 1280, height: 960 })
  await page.evaluate(async () => {
    const [{ fetchStage }, { World }, { fit, hung }, { power }, { Game }, { Drive }] = await Promise.all(['stage', 'world', 'lens', 'mood', 'game', 'drive'].map((name) => import(/* @vite-ignore */ `/src/engine/${name}.ts`)))
    const canvas = document.querySelector('canvas')
    const gl = canvas.getContext('webgl2', { antialias: true, alpha: false, preserveDrawingBuffer: true, powerPreference: 'high-performance' })
    const world = new World(gl, await fetchStage('/world/'))
    const game = new Game(gl, await (await fetch('/world/car.bin')).arrayBuffer(), 1920, 1080, 4)
    const drive = new Drive(11)
    for (let i = 0; i < 60 * 9; i++) drive.step(1 / 60, null)
    const { file } = world.stage
    const names = Object.keys(file.screens)
    for (let i = 0; i < 400 && !(world.ready() && game.ready()); i++) await new Promise((done) => setTimeout(done, 16))
    window.take = ({ place, screens, there, area, size, moon: [x, y, large = 0.018] = [0.3, 0.84], glow = {} }, day, on) => {
      // drawn at twice the size: smoother edges
      ;[canvas.width, canvas.height] = size.map((n) => n * 2)
      const aspect = canvas.height / canvas.width
      const lit = on ? screens : []
      const lens = fit(file.views[place], area, aspect)
      const light = Object.fromEntries(lit.map((name) => [file.rooms[file.screens[name].room], { game: power[name] * (glow[name] ?? 1) }]))
      if (lit.includes('tv')) light.outside = { game: 5 }
      const now = {
        lens, day, ride: 0, sheets: [], time: 3, turn: 0.3, ruby: 1, veil: [0.3, 0.6, 0],
        shows: Object.fromEntries(names.map((name) => [name, { play: lit.includes(name) ? 1 : 0, idle: 0 }])),
        there: Object.fromEntries(there.map((guest) => [guest, 1])),
        screens: light,
        moon: hung(lens, aspect, [x, y, large]),
      }
      const pictures = { game: game.texture, wide: game.width, home: game.texture, parts: {}, sheen: [0.02, 0.012, 0.01] }
      for (let i = 0; i < 3; i++) {
        game.draw(drive, 1 / 60, 0)
        world.draw(now, pictures, 1)
      }
      return canvas.toDataURL('image/png')
    }
  })
  for (const [name, room] of Object.entries(rooms)) {
    if (only.length && !only.includes(name)) continue
    for (const [light, day] of [['night', 0], ['day', 1]]) {
      for (const on of room.always ? [true] : [true, false]) {
        await save(await page.evaluate(([room, day, on]) => window.take(room, day, on), [room, day, on]), `${folder}${name}-${light}${on ? '' : '-off'}.avif`, room.size[0])
      }
    }
  }
} finally {
  await close()
}
