/** Takes the stills of the racing game: the first picture of /play/, wide and tall, and the game that glows on the screens
 *  of the folded devices and boxes.
 *
 *    SITE=http://127.0.0.1:4321 node scene/game.mjs
 *
 *  What it needs is in camera.mjs. Run it again when the game has changed: /play/ begins with exactly this picture. */

import sharp from 'sharp'
import { at, close, report } from './camera.mjs'
import { race } from './race.mjs'

const pictures = {
  // the same moment as in scripts/play/table.ts; the wide one has the road at 68 % of its width
  '../src/assets/play-wide.webp': { width: 2700, height: 1080, shift: 0.36 },
  '../src/assets/play-tall.webp': { width: 1440, height: 900 },
  'game.webp': { width: 1280, height: 720, s: 2200, seconds: 6, seed: 5 },
}

try {
  const take = await race()
  for (const [path, view] of Object.entries(pictures)) {
    const { width, height } = view
    await sharp(await take(view), { limitInputPixels: false }).resize(width, height, { kernel: 'lanczos3' }).webp({ quality: path.includes('play') ? 92 : 86, effort: 6 }).toFile(at(path))
    report(at(path))
  }
} finally {
  await close()
}
