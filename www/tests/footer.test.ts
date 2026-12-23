/** The foot of every page: it thanks everybody, and its three pictures of one valley lie on top of each other. */

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import sharp, { type Sharp } from 'sharp'

const at = (file: string) => fileURLToPath(new URL(`../src/${file}`, import.meta.url))
const read = (file: string) => readFileSync(at(file), 'utf8')

test('“Everyone who helped” leads to the credits, and those lead on to GitHub’s own list', () => {
  const footer = read('components/Footer.astro')
  assert.match(footer, /\[l\.contributors, to\('credits', lang\)\]/)
  assert.doesNotMatch(footer, /links\.contributors/)
  for (const page of ['pages/credits.astro', 'pages/de/credits.astro']) assert.match(read(page), /href=\{links\.contributors\}/, page)
  // where this comes from, who makes it and under which licence stands on every page
  for (const words of ['{t.history}', '{t.independent}', '{t.licence}', 'links.licence']) assert.ok(footer.includes(words), words)
})

test('a phone’s picture and the dark cabin lie exactly on the large picture', async () => {
  const valley = read('components/foot/Valley.astro')
  const share = (rule: RegExp) =>
    valley
      .match(rule)
      ?.slice(1)
      .map((n) => Number(n) / 100) ?? []
  const [left = 0, wide = 0] = share(/inset-inline-start: ([\d.]+)%;\s+inline-size: ([\d.]+)%/)
  const [top = 0, start = 0, across = 0, high = 0] = share(
    /inset: ([\d.]+)% auto auto ([\d.]+)%;\s+inline-size: ([\d.]+)%;\s+max-inline-size: none;\s+block-size: ([\d.]+)%/,
  )
  assert.ok(left && wide && top && start && across && high, 'where they lie stands in Valley.astro')

  /** How far apart two pictures are, 0 to 255: `part` is what the first one shows of the second. */
  const apart = async (file: string, whole: string, part: { left: number; top: number; width: number; height: number }, rim = Infinity) => {
    const [width, height] = [Math.round(part.width / 2), Math.round(part.height / 2)]
    const raw = async (picture: Sharp) => picture.resize(width, height, { fit: 'fill' }).removeAlpha().raw().toBuffer()
    const [a, b] = await Promise.all([
      raw(sharp(at(`components/foot/${file}.avif`))),
      raw(
        sharp(
          await sharp(at(`components/foot/${whole}.avif`))
            .extract(part)
            .png({ compressionLevel: 1 })
            .toBuffer(),
        ),
      ),
    ])
    let [sum, count] = [0, 0]
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        if (Math.min(x, y, width - 1 - x, height - 1 - y) >= rim) continue
        for (let c = 0; c < 3; c++) sum += Math.abs((a[(y * width + x) * 3 + c] ?? 0) - (b[(y * width + x) * 3 + c] ?? 0))
        count += 3
      }
    }
    return sum / count
  }

  for (const light of ['night', 'day']) {
    const { width, height } = await sharp(at(`components/foot/valley-${light}.avif`)).metadata()
    assert.equal(width / height, 4.5, 'the shape Valley.astro gives it')
    const part = { left: Math.round(left * width), top: 0, width: Math.round(wide * width), height }
    const less = await sharp(at(`components/foot/valley-${light}-less.avif`)).metadata()
    assert.ok(Math.abs(less.width / less.height - part.width / part.height) < 0.01)
    assert.ok((await apart(`valley-${light}-less`, `valley-${light}`, part)) < 2, `${light}: a phone shows the same picture`)
    if (light === 'day') continue
    const cabin = { left: Math.round(start * width), top: Math.round(top * height), width: Math.round(across * width), height: Math.round(high * height) }
    assert.ok((await apart('cabin-night', 'valley-night', cabin, 4)) < 2, 'nobody sees where the dark cabin begins')
    assert.ok((await apart('cabin-night', 'valley-night', cabin)) > 5, 'and in it the light is off')
  }
})
