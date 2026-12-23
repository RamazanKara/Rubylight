/** /play/: the delay, the blind test and what it says, Frame Warp's turned picture, the view that keeps the car in a narrow
 *  picture, and the autopilot that drives until somebody takes over. */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { end, panel } from '../src/components/play/text.ts'
import { ready, said } from '../src/data/one.ts'
import { devices } from '../src/data/works.ts'
import { Delay } from '../src/engine/delay.ts'
import { Drive, edge } from '../src/engine/drive.ts'
import type { Camera } from '../src/engine/game.ts'
import { type Vec3, dice, dot } from '../src/engine/math.ts'
import { turn, within } from '../src/engine/warp.ts'
import { aim, place as car, room } from '../src/scripts/play/aim.ts'
import { Blind, type Side, levels, told } from '../src/scripts/play/blind.ts'

const other = (side: Side): Side => (side === 'a' ? 'b' : 'a')

test('the car gets what the hands did a moment ago', () => {
  const line = new Delay(500)
  assert.deepEqual(line.read(0), [])
  for (let at = 0; at <= 2000; at += 10) line.add(at, [at, -at])
  assert.deepEqual(line.read(2000), [2000, -2000])
  assert.deepEqual(line.read(1840), [1840, -1840])
  // between two pictures it is a mix of both
  assert.deepEqual(line.read(1845), [1845, -1845])
  // in the future nothing has happened yet, and what is long gone is the oldest it still knows
  assert.deepEqual(line.read(9000), [2000, -2000])
  assert.ok((line.read(0)[0] ?? 0) <= 1500)
})

test('whoever always finds the late one gets to the smallest delay', () => {
  const blind = new Blind(dice(3))
  let asked = 0
  while (!blind.done) {
    assert.ok(blind.level > 0)
    assert.equal(blind.answer(blind.late), true)
    asked++
  }
  assert.equal(asked, 2 + 4 * 2)
  assert.deepEqual(blind.result, { felt: levels.at(-1), missed: null })
})

test('one mistake is forgiven, the second one ends the test', () => {
  const none = new Blind(dice(5))
  assert.equal(none.answer(other(none.late)), false)
  assert.equal(none.done, false)
  assert.equal(none.level, levels[0])
  none.answer(other(none.late))
  assert.equal(none.done, true)
  assert.deepEqual(none.result, { felt: null, missed: levels[0] })

  const some = new Blind(dice(7))
  some.answer(some.late)
  some.answer(some.late)
  some.answer(some.late)
  assert.equal(some.half, true)
  // the mistake takes away the first half, so 75 ms has to be found twice again
  some.answer(other(some.late))
  assert.equal(some.half, false)
  some.answer(some.late)
  assert.equal(some.level, 75)
  some.answer(some.late)
  assert.equal(some.level, 50)
  some.answer(other(some.late))
  assert.deepEqual([some.done, some.result], [true, { felt: 75, missed: 50 }])
})

test('guessing rarely gets anybody to 50 ms', () => {
  const chance = dice(11)
  let lucky = 0
  for (let i = 0; i < 4000; i++) {
    const blind = new Blind(chance)
    while (!blind.done) blind.answer(chance() < 0.5 ? 'a' : 'b')
    if ((blind.result.felt ?? 999) <= 50) lucky++
  }
  assert.ok(lucky / 4000 < 0.1, `${lucky} of 4000`)
})

/** Every way the test can end: so many delays found, and then not the next one. */
function endings(): Blind[] {
  return Array.from({ length: levels.length + 1 }, (_, found) => {
    const blind = new Blind(dice(found + 1))
    while (!blind.done) blind.answer(blind.level && levels.indexOf(blind.level as (typeof levels)[number]) < found ? blind.late : other(blind.late))
    return blind
  })
}

test('the page has the right words for every result, in both languages', () => {
  const results = endings().map(({ result }) => result)
  assert.deepEqual(results.map(({ felt }) => felt), [null, ...levels])
  for (const lang of ['en', 'de'] as const) {
    const { result, none, limit, all, message, messageNone } = panel.blind
    const words = Object.fromEntries(Object.entries({ result, none, limit, all, message, messageNone }).map(([key, text]) => [key, text[lang]]))
    const said = results.map((result) => ({ result, words: told(result, words) }))
    for (const { result: { felt, missed }, words: { found, limit, message } } of said) {
      for (const text of [found, limit, message]) assert.doesNotMatch(text, /[{}]|null|undefined/, `${lang} ${felt}: ${text}`)
      // what one noticed stands in the first line and in the invitation, and the line between names the delay that was too small
      const number = (ms: number | null) => new RegExp(`(^|\\D)${ms}\u00a0ms`)
      assert.match(found, number(felt ?? missed))
      assert.match(message, number(felt ?? missed))
      if (felt !== null && missed !== null) assert.match(limit, number(missed))
      assert.equal(limit === '', felt === null)
    }
    assert.equal(new Set(said.map(({ words }) => words.found)).size, results.length)
  }
})

test('the measured time in the game is the one the whole website has', () => {
  // it stays the smallest number in the test: the point of it would be gone otherwise
  assert.ok(ready < Math.min(...levels))
  for (const lang of ['en', 'de'] as const) for (const text of [panel.blind.point[lang], panel.delay.ours[lang]]) assert.ok(text.replaceAll('\u00a0', ' ').includes(said(ready)[lang]), text)
})

test('the places below the road have their steps on /works/', () => {
  for (const { asks, screen } of end.places) assert.equal(devices.find(({ id }) => id === asks)?.screen, screen, asks)
})

test('the picture keeps the car in it, however narrow it is and however fast one changes the lane', () => {
  for (const reach of [0.4, 0.55, 0.8, 1.2, 1.9]) {
    // half of the car's back, with the mirrors
    const half = 1.05 / 5.2 / reach
    for (let s = 0; s < 9000; s += 137) {
      for (let x = -4.95; x <= 4.95; x += 0.55) {
        for (const late of [-1, 0, 1]) {
          const camera = x * 0.86 + late * 2.2
          for (const shift of [-0.3, 0, 0.45]) {
            const at = car({ s, x }, camera, reach) + aim({ s, x }, camera, reach, shift)
            assert.ok(Math.abs(at) + half <= 0.95, `${at.toFixed(2)} at ${s} m, ${x.toFixed(2)} m aside, reach ${reach}`)
          }
        }
      }
    }
  }
})

test('where the car has room, the road stays where the page wants it', () => {
  for (const reach of [1.1, 1.5, 2]) {
    for (let x = -4.95; x <= 4.95; x += 0.55) {
      const at = car({ s: 400, x }, x * 0.86, reach)
      for (const shift of [0, 0.1]) if (Math.abs(at + shift) < room(reach) * 0.6) assert.equal(aim({ s: 400, x }, x * 0.86, reach, shift), shift)
    }
    assert.equal(aim({ s: 400, x: 0 }, 0, reach, 0.1), 0.1)
  }
})

test('the view never jumps, wherever the car goes', () => {
  for (const reach of [0.4, 0.6, 1.4]) {
    let before = aim({ s: 100, x: -4.95 }, -4.2, reach, 0)
    for (let x = -4.95; x <= 4.95; x += 0.01) {
      const now = aim({ s: 100, x }, x * 0.86, reach, 0)
      assert.ok(Math.abs(now - before) < 0.02, `${before} to ${now} at ${x.toFixed(2)}`)
      before = now
    }
  }
})

/** A camera that looks `yaw` to the right and a little down. */
function camera(yaw: number, shift: number): Camera {
  const [c, s, cp, sp] = [Math.cos(yaw), Math.sin(yaw), Math.cos(-0.1), Math.sin(-0.1)]
  return { right: [c, -s, 0], up: [-s * sp, -c * sp, cp], ahead: [s * cp, c * cp, sp], reach: [1.1, 0.62], shift }
}
/** Where a direction shows in its window, from -1 to 1. */
function place({ right, up, ahead, reach: [wide, high], shift }: Camera, way: Vec3): [number, number] {
  const deep = dot(way, ahead)
  return [dot(way, right) / deep / wide + shift, dot(way, up) / deep / high]
}

test('the turned picture shows everything where the turned camera would see it', () => {
  for (const shift of [0, 0.36]) {
    for (const angle of [0, 0.08, -0.21]) {
      const taken = camera(0.3, shift)
      const now = camera(0.3 + angle, shift)
      const m = turn(taken, angle)
      for (const way of [[0.3, 1, 0], [0.1, 1, 0.2], [0.7, 1, -0.3]] as Vec3[]) {
        const [x, y] = place(now, way)
        const [a, b, w] = [0, 1, 2].map((r) => (m[r] ?? 0) * x + (m[3 + r] ?? 0) * y + (m[6 + r] ?? 0)) as [number, number, number]
        const [px, py] = place(taken, way)
        assert.ok(Math.abs(a / w - px) < 1e-9 && Math.abs(b / w - py) < 1e-9, `shift ${shift}, angle ${angle}`)
      }
    }
  }
})

test('a picture never moves further than the app lets it', () => {
  const taken = camera(0, 0)
  assert.equal(within(taken, 0.05), 0.05)
  for (const wish of [2, -2]) {
    const m = turn({ ...taken, up: [0, 0, 1], ahead: [0, 1, 0] }, within(taken, wish))
    // the middle of the window, as a share of the picture's width
    assert.ok(Math.abs(Math.abs((m[6] ?? 0) / (m[8] ?? 1) / 2) - 0.15) < 1e-9)
  }
})

test('the autopilot drives for ten minutes without touching anybody', () => {
  const drive = new Drive()
  for (let i = 0; i < 60 * 600; i++) {
    drive.step(1 / 60, null)
    assert.ok(Math.abs(drive.x) < edge)
  }
  assert.equal(drive.hits, 0)
  assert.ok(drive.passed > 60, `${drive.passed} passed`)
})
