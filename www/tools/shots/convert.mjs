/** Turns the drawn screens into the site's pictures: src/assets/shots/*.webp and the sheet of idle screens, src/assets/idle.webp. */

// node tools/shots/convert.mjs <folder with PNGs> [more folders ...]
import fs from 'node:fs'
import path from 'node:path'
import sharp from 'sharp'

const folders = process.argv.slice(2)
if (!folders.length) throw new Error('node tools/shots/convert.mjs <folder with PNGs> [more folders ...]')
const assets = new URL('../../src/assets/', import.meta.url).pathname
const drawn = new Map(folders.flatMap((folder) => fs.readdirSync(folder)
  .filter((file) => file.endsWith('.png')).map((file) => [file.slice(0, -4), path.join(folder, file)])))

/** The pictures that have words in src/data/shots.ts. Everything else is for the screens in the paper house: scene/apps.mjs takes it. */
const known = [...fs.readFileSync(new URL('../../src/data/shots.ts', import.meta.url), 'utf8').matchAll(/^  '([a-z-]+)': \{$/gm)].map(([, id]) => id)
const ours = new RegExp(`^(${known.join('|')})-(en|de)-(night|day)$`)
/** An upright phone is shown narrow, everything else can be as wide as the page. */
const widthOf = (name, { width, height }) => Math.min(width, height > width ? 900 : 1600)

fs.mkdirSync(path.join(assets, 'shots'), { recursive: true })
let sum = 0
for (const [name, file] of [...drawn].sort()) {
  if (!ours.test(name)) continue
  const picture = sharp(file).removeAlpha().resize({ width: widthOf(name, await sharp(file).metadata()) })
  // Flat pages with much text stay exact for a few kilobytes more, art would become five times as large.
  const [exact, close] = await Promise.all([
    picture.clone().webp({ nearLossless: true, quality: 60, effort: 6 }).toBuffer(),
    picture.clone().webp({ quality: 90, effort: 6, smartSubsample: true }).toBuffer(),
  ])
  const best = exact.length < close.length * 1.8 ? exact : close
  fs.writeFileSync(path.join(assets, 'shots', `${name}.webp`), best)
  sum += best.length
  console.log(`${name}  ${(best.length / 1024).toFixed(0)} kB${best === exact ? ', exact' : ''}`)
}
console.log(`${(sum / 1024 / 1024).toFixed(2)} MB`)

/** Two columns, three rows. Every picture fills its cell, whatever its shape; src/data/idle.ts has the same order. */
const idle = ['idle-tv', 'idle-monitor', 'idle-laptop', 'idle-handheld', 'idle-phone', 'idle-work']
drawn.set('idle-work', new URL('./work.svg', import.meta.url).pathname)
if (idle.every((name) => drawn.has(name))) {
  const cells = await Promise.all(idle.map((name) => sharp(drawn.get(name)).removeAlpha().resize(512, 256, { fit: 'fill' }).toBuffer()))
  await sharp({ create: { width: 1024, height: 768, channels: 3, background: '#000' } })
    .composite(cells.map((input, at) => ({ input, left: (at % 2) * 512, top: Math.floor(at / 2) * 256 })))
    .webp({ quality: 88, effort: 6, smartSubsample: true })
    .toFile(path.join(assets, 'idle.webp'))
  console.log('idle.webp')
}
