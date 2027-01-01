/** Puts the apps' real screens into the paper house and takes pictures and short films of it: src/assets/scenes and src/assets/films.
 *
 *    npm run dev                                                         in another window
 *    node scene/apps.mjs <folder with PNGs> [more folders ...]           all of them
 *    ONLY=start-scan,picture node scene/apps.mjs <folder> ...            only some
 *
 *  The folders hold the screens as tools/shots makes them, before convert.mjs: they are larger there. Nightjar's looks come
 *  from client/plugins. What is shown where stands in app-scenes.mjs. The engine draws the house itself, so a room is as bright as the picture on its screen.
 *  What else it needs is in camera.mjs, and for the films ffmpeg. */

import { spawn } from 'node:child_process'
import { mkdirSync, readdirSync, readFileSync } from 'node:fs'
import { extname, join } from 'node:path'
import sharp from 'sharp'
import { films, hands, scenes } from './app-scenes.mjs'
import { at, close, empty, report, save, toBuffer } from './camera.mjs'
import { race } from './race.mjs'

const folders = process.argv.slice(2)
if (!folders.length) throw new Error('node scene/apps.mjs <folder with PNGs> [more folders ...]')
const only = process.env.ONLY?.split(',')
const wanted = (name) => !only || only.includes(name)
const drawn = new Map(folders.flatMap((folder) => readdirSync(folder).filter((file) => file.endsWith('.png')).map((file) => [file.slice(0, -4), join(folder, file)])))

for (const look of readdirSync(at('../../client/plugins'), { withFileTypes: true }).filter((entry) => entry.isDirectory())) {
  drawn.set(`look-${look.name}`, at(`../../client/plugins/${look.name}/shots/phone-night-home.webp`))
}

/** A screen's file: {lang} and {time} stand for the language and for night or day. */
function screen(pattern, lang, time) {
  const name = pattern.replaceAll('{lang}', lang).replaceAll('{time}', time)
  const file = drawn.get(name)
  if (!file) throw new Error(`${name}.png is in none of the folders`)
  return file
}
const url = (file) => `data:image/${extname(file).slice(1)};base64,${readFileSync(file).toString('base64')}`

/** The engine in an empty page. `window.take` draws one moment, `window.film` the moments of a film one by one. */
async function house() {
  const page = await empty({ width: 1280, height: 960 })
  await page.evaluate(async () => {
    const [{ fetchStage }, { World }, { fit, hung }, { power }, { Game }, { Drive }] = await Promise.all(['stage', 'world', 'lens', 'mood', 'game', 'drive'].map((name) => import(/* @vite-ignore */ `/src/engine/${name}.ts`)))
    const canvas = document.querySelector('canvas')
    const gl = canvas.getContext('webgl2', { antialias: true, alpha: false, preserveDrawingBuffer: true })
    const world = new World(gl, await fetchStage('/world/'))
    const game = new Game(gl, await (await fetch('/world/car.bin')).arrayBuffer(), 1920, 1080, 4)
    const { file } = world.stage
    const sheet = document.createElement('canvas')
    const sheen = [0.02, 0.012, 0.01]
    let drive
    for (let i = 0; i < 600 && !(world.ready() && game.ready()); i++) await new Promise((done) => setTimeout(done, 16))

    /** The racing game from its start. */
    window.start = (seconds = 9, seed = 11) => {
      drive = new Drive(seed)
      Object.assign(game, { cameraX: null, clock: 0 })
      for (let i = 0; i < 60 * seconds; i++) drive.step(1 / 60, null)
    }

    /** Real screens, one below the other on a sheet, and the light each of them sends into its room. */
    async function load(shows) {
      const images = await Promise.all(Object.entries(shows).map(async ([name, src]) => {
        const image = new Image()
        image.src = src
        await image.decode()
        return [name, image]
      }))
      ;[sheet.width, sheet.height] = [Math.max(64, ...images.map(([, { width }]) => width)), Math.max(64, images.reduce((sum, [, { height }]) => sum + height + 8, 0))]
      const pen = sheet.getContext('2d', { willReadFrequently: true })
      const [parts, own] = [{}, {}]
      let y = 0
      for (const [name, image] of images) {
        pen.drawImage(image, 0, y)
        parts[name] = [0.5 / sheet.width, (y + 0.5) / sheet.height, (image.width - 0.5) / sheet.width, (y + image.height - 0.5) / sheet.height]
        const small = new OffscreenCanvas(16, 9).getContext('2d')
        small.imageSmoothingQuality = 'high'
        small.drawImage(image, 0, 0, 16, 9)
        const { data } = small.getImageData(0, 0, 16, 9)
        own[name] = [0, 1, 2].map((c) => data.reduce((sum, v, i) => (i % 4 === c ? sum + (v / 255) ** 2.2 : sum), 0) / (data.length / 4))
        y += image.height + 8
      }
      const home = gl.createTexture()
      gl.activeTexture(gl.TEXTURE0)
      gl.bindTexture(gl.TEXTURE_2D, home)
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false)
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, sheet)
      gl.generateMipmap(gl.TEXTURE_2D)
      const sharper = gl.getExtension('EXT_texture_filter_anisotropic')
      if (sharper) gl.texParameterf(gl.TEXTURE_2D, sharper.TEXTURE_MAX_ANISOTROPY_EXT, 16)
      for (const [what, value] of [['MIN_FILTER', 'LINEAR_MIPMAP_LINEAR'], ['WRAP_S', 'CLAMP_TO_EDGE'], ['WRAP_T', 'CLAMP_TO_EDGE']]) gl.texParameteri(gl.TEXTURE_2D, gl[`TEXTURE_${what}`], gl[value])
      return { home, parts, own }
    }

    /** One moment. `playing` is how much of the running game its screens show, 1 is all of it. */
    function draw({ place, view, area, size, there = [], plays = [], day, moon: [mx, my, large = 0.018] = [0.3, 0.84], glow = 1, veil = [0.3, 0.6, 0], ruby = 1 }, { home, parts, own }, playing, seconds, k) {
      const [width, height] = size.map((n) => Math.round(n * k))
      if (canvas.width !== width || canvas.height !== height) [canvas.width, canvas.height] = [width, height]
      const aspect = height / width
      const lens = fit({ ...file.views[place], ...view }, area, aspect)
      const shows = {}
      const screens = {}
      for (const name of Object.keys(file.screens)) {
        const [play, idle] = [plays.includes(name) ? playing : 0, name in parts ? 1 - (plays.includes(name) ? playing : 0) : 0]
        shows[name] = { play, idle }
        if (!play && !idle) continue
        const light = power[name] * glow
        screens[file.rooms[file.screens[name].room]] = { game: play * light, own: own[name] ? own[name].map((v) => v * light * idle) : [0, 0, 0] }
      }
      const now = { lens, day, ride: 0, sheets: [], time: 3, turn: 0.3, ruby, veil, shows, there: Object.fromEntries(there.map((group) => [group, 1])), screens, moon: hung(lens, aspect, [mx, my, large]) }
      game.draw(drive, seconds, 0)
      world.draw(now, { game: game.texture, wide: game.width, home, parts, sheen }, 1)
    }

    window.take = async (scene, shows) => {
      window.start(scene.seconds)
      const pictures = await load(shows)
      // twice: some parts settle while they are drawn
      for (let i = 0; i < 3; i++) draw(scene, pictures, 1, 1 / 60, 2)
      gl.deleteTexture(pictures.home)
      return canvas.toDataURL('image/png')
    }

    /** One moment of a film as a JPEG without visible loss. `next` is the app's screen from now on, if it is another one. */
    let reel
    window.frame = async (scene, next, playing, seconds) => {
      if (next) {
        if (reel) gl.deleteTexture(reel.home)
        reel = await load(next)
      }
      for (let left = playing > 0 ? seconds : 0; left > 1e-6; left -= 1 / 60) drive.step(1 / 60, null)
      draw(scene, reel, playing, playing > 0 ? seconds : 0, scene.k ?? 1.5)
      return canvas.toDataURL('image/jpeg', 0.97)
    }
  })
  return page
}

/** Paper hands with one of the app's screens in them: how high the glass is and where its middle is, as parts of the picture. The
 *  paper has a hole where one sees the glass, so the screen lies behind it and the thumbs before it. */
async function hand({ of = 'held', shows, at: [x, y], high, night = [1, 1, 1] }, [width, height], lang, time) {
  const file = at(`${of}-${time}.avif`)
  const { glass, corner, crease } = hands[of]
  const whole = await sharp(file).metadata()
  const [left, top, right, bottom] = glass.map((v, i) => v * (i % 2 ? whole.height : whole.width))
  const k = (high * height) / (bottom - top)
  const more = 2 // under the frame, so that no light shows between them
  const [wide, tall] = [Math.round((right - left) * k) + 2 * more, Math.round((bottom - top) * k) + 2 * more]
  const svg = (inside) => Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="${wide}" height="${tall}">${inside}</svg>`)
  const round = { input: svg(`<rect width="${wide}" height="${tall}" rx="${wide * corner}"/>`), blend: 'dest-in' }
  // a screen that folds catches the light where it bends
  const bend = { input: svg(`<defs><linearGradient id="a"><stop offset=".4" stop-opacity="0"/><stop offset=".492" stop-opacity=".2"/><stop offset=".5" stop-color="#fff" stop-opacity=".17"/><stop offset=".512" stop-color="#fff" stop-opacity=".05"/><stop offset=".6" stop-color="#fff" stop-opacity="0"/></linearGradient></defs><rect width="${wide}" height="${tall}" fill="url(#a)"/>`) }
  const app = await sharp(screen(shows, lang, time)).resize(wide, tall, { fit: 'cover', position: 'top', kernel: 'lanczos3' }).composite([...(crease ? [bend] : []), round]).png().toBuffer()
  const paper = await sharp(file).resize(Math.round(whole.width * k), Math.round(whole.height * k), { kernel: 'lanczos3' }).linear([...(time === 'night' ? night : [1, 1, 1]), 1], [0, 0, 0, 0]).png().toBuffer()
  const [px, py] = [Math.round(x * width - ((left + right) / 2) * k), Math.round(y * height - ((top + bottom) / 2) * k)]
  // sharp refuses what hangs over an edge, so that is cut off first
  const inside = async (input, px, py) => {
    const size = await sharp(input).metadata()
    const [l, t, r, b] = [Math.max(0, -px), Math.max(0, -py), Math.min(size.width, width - px), Math.min(size.height, height - py)]
    return { input: await sharp(input).extract({ left: l, top: t, width: r - l, height: b - t }).png().toBuffer(), left: px + l, top: py + t }
  }
  return [await inside(app, px + Math.round(left * k) - more, py + Math.round(top * k) - more), await inside(paper, px, py)]
}

/** Two games side by side on one screen, as split screen shows them: each has exactly half, with a thin black line between. */
async function halves(take) {
  const line = 6
  const sides = await Promise.all([{ seed: 3, s: 400, seconds: 2 }, { seed: 7, s: 1500, seconds: 4 }].map(async (view) => sharp(await take({ width: 957, height: 1080, ...view }), { limitInputPixels: false }).resize(957, 1080, { kernel: 'lanczos3' }).png().toBuffer()))
  const file = join(folders[0], 'two-games.png')
  await sharp({ create: { width: 1920, height: 1080, channels: 3, background: '#000' } }).composite([{ input: sides[0], left: 0, top: 0 }, { input: sides[1], left: 957 + line, top: 0 }]).png().toFile(file)
  drawn.set('two-games', file)
}

/** A film in H.264, which every browser plays: made without the graphics card, 30 pictures a second. */
function reel(file, size, fps) {
  const maker = spawn('ffmpeg', ['-v', 'error', '-y', '-f', 'image2pipe', '-c:v', 'mjpeg', '-framerate', `${fps}`, '-i', '-', '-an',
    '-vf', `scale=${size[0]}:${size[1]}:flags=lanczos:out_range=tv:out_color_matrix=bt709,format=yuv420p`, '-c:v', 'libx264', '-preset', 'slower', '-crf', process.env.CRF ?? '28', '-tune', 'animation',
    '-profile:v', 'high', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-colorspace', 'bt709', '-g', `${fps * 2}`, '-movflags', '+faststart', '-threads', '4', file], { stdio: ['pipe', 'inherit', 'inherit'] })
  const done = new Promise((good, bad) => maker.on('close', (code) => (code ? bad(new Error(`ffmpeg ${code}`)) : good())))
  return {
    add: (jpeg) => new Promise((good) => (maker.stdin.write(toBuffer(jpeg)) ? good() : maker.stdin.once('drain', good))),
    end: () => (maker.stdin.end(), done),
  }
}

/** Every language by night and by day. What looks the same in all of them has none in its name. */
const both = ({ name, langs = ['en', 'de'] }) => langs.flatMap((lang) => ['night', 'day'].map((time) => ({ lang, time, name: [name, ...(langs.length > 1 ? [lang] : []), time].join('-') })))

try {
  for (const folder of ['scenes', 'films']) mkdirSync(at(`../src/assets/${folder}`), { recursive: true })
  const page = await house()
  const todo = Object.entries(scenes).filter(([name]) => wanted(name))
  if (todo.some(([, { shows = {} }]) => Object.values(shows).includes('two-games'))) await halves(await race())
  for (const [name, scene] of todo) {
    for (const { lang, time, name: id } of both({ name, ...scene })) {
      const shows = Object.fromEntries(Object.entries(scene.shows ?? {}).map(([place, pattern]) => [place, url(screen(pattern, lang, time))]))
      let picture = toBuffer(await page.evaluate(([scene, shows]) => window.take(scene, shows), [{ ...scene, day: time === 'day' ? 1 : 0 }, shows]))
      if (scene.hand) picture = await sharp(picture).composite(await hand(scene.hand, scene.size.map((n) => n * 2), lang, time)).png().toBuffer()
      if (scene.to) {
        // one of the pictures the app's own tests ask for: what the camera of the page that scans a code sees
        const file = join(folders[0], `${id}.png`)
        await sharp(picture).resize({ width: scene.size[0] }).png().toFile(file)
        console.log(file)
      } else await save(picture, at(`../src/assets/scenes/${id}.avif`), scene.size[0])
    }
  }

  for (const [name, film] of Object.entries(films).filter(([name]) => wanted(name))) {
    for (const { lang, time, name: id } of both({ name, ...film })) {
      const scene = { ...film, moments: undefined, day: time === 'day' ? 1 : 0 }
      const moments = film.moments((n) => screen(film.frames.replace('{n}', String(n).padStart(4, '0')), lang, time), (pattern) => drawn.has(pattern.replaceAll('{lang}', lang)))
      await page.evaluate((seed) => window.start(9, seed), film.seed ?? 11)
      const file = at(`../src/assets/films/${id}.mp4`)
      const out = reel(file, film.size, film.fps)
      let last
      let first
      for (const [at, { shows, playing }] of moments.entries()) {
        const next = shows !== last ? { [film.on]: url(shows) } : undefined
        last = shows
        const jpeg = await page.evaluate(([scene, next, playing, seconds]) => window.frame(scene, next, playing, seconds), [scene, next, playing, 1 / film.fps])
        first ??= at === (film.poster ?? 0) ? jpeg : undefined
        await out.add(jpeg)
      }
      await out.end()
      report(file)
      await save(first, at(`../src/assets/films/${id}.avif`), film.size[0])
    }
  }
} finally {
  await close()
}
