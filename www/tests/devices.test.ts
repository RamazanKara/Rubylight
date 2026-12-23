/** The paper devices: their pictures are there by night and by day, and the stylesheet knows how wide each one is. */
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import sharp from 'sharp'

const at = (path: string) => fileURLToPath(new URL(path, import.meta.url))
const source = readFileSync(at('../src/components/Device.astro'), 'utf8')
const script = readFileSync(at('../scene/devices.py'), 'utf8')
/** Pixels for each unit of the drawing, and the room on the left and right of a thing. */
const fine = Number(script.match(/^FINE, FAR = (\d+)/m)?.[1])
const room = script.match(/^ROOM = \(([\d.]+), ([\d.]+)/m)?.slice(1).map(Number) as [number, number]

test('every device has its pictures, as wide as the stylesheet says', async () => {
  const wide = Object.fromEntries([...source.matchAll(/\.([a-z]+) \{\s+--wide: ([\d.]+);/g)].map(([, name, value]) => [name, Number(value)])) as Record<string, number>
  const files = readdirSync(at('../src/assets/devices/')).sort()
  assert.deepEqual(files, Object.keys(wide).flatMap((name) => [`${name}-day.avif`, `${name}-night.avif`]).sort())
  for (const file of files) {
    const { width = 0, hasAlpha } = await sharp(at(`../src/assets/devices/${file}`)).metadata()
    assert.ok(hasAlpha, `${file} has a ground`)
    assert.ok(Math.abs(width / fine - room[0] - room[1] - (wide[file.split('-')[0] as string] as number)) < 0.004, `${file}: ${width / fine - room[0] - room[1]}`)
  }
})
