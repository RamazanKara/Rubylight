/** The monitor of a PC on which Rubylight is being installed: setup's real window (rust/setup draws it on Windows) on an empty desktop.
 *
 *    node scene/setup.mjs <folder with setup-*.png, English> <the same, German> <out folder> */

import { mkdirSync } from 'node:fs'
import { join } from 'node:path'
import sharp from 'sharp'

const [en, de, out] = process.argv.slice(2)
if (!out) throw new Error('node scene/setup.mjs <folder with setup-*.png, English> <the same, German> <out folder>')
mkdirSync(out, { recursive: true })

const [width, height] = [1920, 1080]
/** An empty desktop: folded paper in the colours of the house. */
const fold = { night: ['#2b2148', '#3b2557', '#552a5e', '#241b3d', '#7a2c57'], day: ['#c9c4ea', '#dcd3ef', '#efd3de', '#bdb9e6', '#f3c3cb'] }
const desktop = ([a, b, c, d, e]) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1920 1080" width="1920" height="1080"><rect width="1920" height="1080" fill="${a}"/>
  <path fill="${b}" d="M0 0h760l-300 620L0 420z"/><path fill="${d}" d="M760 0h620L460 620z"/><path fill="${c}" d="M1380 0h540v520L980 760 460 620z"/>
  <path fill="${e}" d="M1920 520v560H1180L980 760z"/><path fill="${b}" d="M460 620l520 140 200 320H300z"/><path fill="${d}" d="M0 420l460 200-160 460H0z"/></svg>`

for (const [lang, folder] of Object.entries({ en, de })) {
  for (const time of ['night', 'day']) {
    // Windows draws it at 100 %. On this monitor everything is larger, as on a desk one sits far from.
    const scale = 2.6
    const window = sharp(join(folder, `setup-first-${time === 'night' ? 'dark' : 'light'}.png`))
    const size = await window.metadata()
    const [w, h] = [size.width, size.height].map((n) => Math.round(n * scale))
    const [x, y, r] = [Math.round((width - w) / 2), Math.round((height - h) / 2), 8 * scale]
    const round = Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><rect width="${w}" height="${h}" rx="${r}"/></svg>`)
    const face = await window.resize(w, h, { kernel: 'lanczos3' }).composite([{ input: round, blend: 'dest-in' }]).png().toBuffer()
    const shade = await sharp(Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><rect x="${x}" y="${y + 22}" width="${w}" height="${h}" rx="${r}" fill="#0b0618" fill-opacity="0.5"/></svg>`)).blur(28).png().toBuffer()
    await sharp(Buffer.from(desktop(fold[time]))).composite([{ input: shade }, { input: face, left: x, top: y }]).png().toFile(join(out, `setup-${lang}-${time}.png`))
  }
}
