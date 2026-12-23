/** What lives in the paper house: cats that look after the pointer, heads that lean into the bends, hands that steer and
 *  type. All of it moves as in a film shot sheet by sheet: twelve times a second, and in between it stands still. */

import type { Drive } from './drive.ts'
import { type Lens, ray } from './lens.ts'
import { type Vec3, add, clamp, dice, follow, scale, sub } from './math.ts'
import type { PartName } from './stage.ts'
import { type Turn, about, times, turned } from './turn.ts'

/** A point about which something can turn. */
export interface Joint {
  name: string
  at: Vec3
  /** The way it looks at rest: 0 is away from the viewer, more is further to the left. In radians. */
  faces: number
}

/** So many turns has a part of the world at most. The first belongs to everything that stands still. */
export const turns = 8

/** From the lower left of the window, from 0 to 1. */
export type Pointer = readonly [number, number]

/** A turn, and where it moves the world's origin to. */
type Move = readonly [Turn, Vec3]
const still: Move = [[0, 0, 0, 1], [0, 0, 0]]
const round = (at: Vec3, turn: Turn): Move => [turn, sub(at, turned(turn, at))]
const both = ([a, s]: Move, [b, t]: Move): Move => [times(a, b), add(s, turned(a, t))]

const beat = 1 / 12
const degrees = 180 / Math.PI

/** What a head does: `side` turns it to its left, `up` lifts the chin, `tilt` leans it to its right. In degrees. */
function nod({ at, faces }: Joint, side: number, up: number, tilt = 0): Move {
  const [s, c] = [Math.sin(faces), Math.cos(faces)]
  return round(at, times(times(about(0, 0, 1, side), about(c, s, 0, up)), about(-s, c, 0, tilt)))
}

/** Where a cat has its eyes, and for how long. */
interface Gaze {
  side: number
  up: number
  /** What it looks at while nothing moves in the window: a direction, or null for the game. */
  goal: readonly [number, number] | null
  until: number
  /** Beats until an ear flicks, and which one. */
  ear: number
  left: boolean
}

export class Life {
  /** The turns of every part that has any, as matrices in a row. */
  readonly poses: Partial<Record<PartName, Float32Array>> = {}
  private readonly parts: { name: PartName; joints: Joint[]; gaze: Gaze; typing: number }[]
  private readonly chance = dice(8)
  private wait = 0
  private beats = 0

  constructor(parts: { name: PartName; joints: Joint[] }[]) {
    this.parts = parts
      .filter(({ joints }) => joints.length)
      .map(({ name, joints }, i) => ({ name, joints, typing: 20, gaze: { side: 0, up: 0, goal: null, until: 30 + i * 9, ear: 25 + i * 13, left: i % 2 > 0 } }))
    for (const { name } of this.parts) this.poses[name] = new Float32Array(turns * 16)
    this.pose(null)
  }

  /** `pointer`: what the cats look after; null while nothing moves in the window. */
  step(dt: number, lens: Lens, aspect: number, pointer: Pointer | null, drive: Drive) {
    this.wait += dt
    if (this.wait < beat) return
    this.wait %= beat
    this.beats++
    this.pose({ lens, aspect, pointer, drive })
  }

  private pose(now: { lens: Lens; aspect: number; pointer: Pointer | null; drive: Drive } | null) {
    for (const part of this.parts) {
      const out = this.poses[part.name] as Float32Array
      const head = part.joints.find((joint) => joint.name === 'cat head')
      const cat = now && head ? this.watch(part.gaze, head, now) : still
      write(out, 0, still)
      part.joints.forEach((joint, i) => write(out, i + 1, now ? this.turn(part, joint, cat, now.drive) : still))
      if (part.typing-- < -12) part.typing = 18 + Math.floor(this.chance() * 30)
    }
  }

  private turn(part: (typeof this.parts)[0], joint: Joint, cat: Move, drive: Drive): Move {
    const { gaze, name } = part
    const plays = name !== 'in kitchen'
    switch (joint.name) {
      case 'head':
        // whoever plays leans into the bend, and whoever works looks down at the keys now and then
        return plays ? nod(joint, clamp(-drive.slide * 0.8, -8, 8), -3 * drive.shake, drive.roll * degrees * 1.1) : nod(joint, 2 * Math.sin(this.beats * 0.05), part.typing > 30 ? -5 : 0)
      case 'left thumb':
        return round(joint.at, about(0, 0, 1, clamp(-drive.yaw * degrees * 1.1, -14, 14)))
      case 'right thumb':
        return round(joint.at, about(1, 0, 0, this.chance() < 0.15 ? -5 : 0))
      case 'left fingers':
      case 'right fingers':
        // lifted from the keys, and down on one again
        return round(joint.at, about(1, 0, 0, part.typing > 0 && this.chance() < 0.5 ? 5 + 5 * this.chance() : 0))
      case 'cat head':
        return cat
      case "cat's left ear":
      case "cat's right ear": {
        const side = joint.name === "cat's left ear" ? 1 : -1
        const flick = gaze.left === side > 0 ? ([0, 12, 34, 20, 30, 8][gaze.ear] ?? 0) : 0
        return both(cat, round(joint.at, times(about(0, 0, 1, side * flick), about(-Math.sin(joint.faces), Math.cos(joint.faces), 0, -side * flick * 0.5))))
      }
      case 'cat tail': {
        const lazy = Math.sin(this.beats * 0.062 + joint.at[0]) * Math.sin(this.beats * 0.019)
        return round(joint.at, about(0, 0, 1, -7 + 13 * lazy))
      }
    }
    return still
  }

  /** The cat follows the pointer with its head. While nothing moves it watches the game, and looks around from time to time. */
  private watch(gaze: Gaze, joint: Joint, { lens, aspect, pointer, drive }: { lens: Lens; aspect: number; pointer: Pointer | null; drive: Drive }): Move {
    if (gaze.ear-- <= 0) {
      gaze.ear = 40 + Math.floor(this.chance() * 50)
      gaze.left = this.chance() < 0.5
    }
    if (this.beats >= gaze.until) {
      const looks = gaze.goal === null && this.chance() < 0.7
      gaze.goal = looks ? [this.chance() * 80 - 40, this.chance() * 26 - 8] : null
      gaze.until = this.beats + (looks ? 14 : 30) + Math.floor(this.chance() * 30)
    }
    let [side, up] = gaze.goal ?? [clamp(-drive.x * 1.6 - drive.slide * 0.8, -13, 13), 0]
    if (pointer) {
      // a place on the way the pointer shows, a little further than the cat looks from here
      const way = ray(lens, aspect, pointer[0] * 2 - 1, pointer[1] * 2 - 1)
      const ahead = joint.at[1] + (Math.cos(joint.faces) > 0 ? 1 : -1) * 0.9
      const [x, y, z] = sub(add(lens.eye, scale(way, (ahead - lens.eye[1]) / way[1])), joint.at)
      const turn = Math.atan2(-x, y) - joint.faces
      side = clamp(Math.atan2(Math.sin(turn), Math.cos(turn)) * degrees, -62, 62)
      up = clamp(Math.atan2(z, Math.hypot(x, y)) * degrees, -24, 30)
      gaze.goal = null
      gaze.until = this.beats + 24
    }
    gaze.side = follow(gaze.side, side, 8, beat)
    gaze.up = follow(gaze.up, up, 8, beat)
    return nod(joint, gaze.side, gaze.up)
  }
}

function write(out: Float32Array, i: number, [turn, at]: Move) {
  out.set([...turned(turn, [1, 0, 0]), 0, ...turned(turn, [0, 1, 0]), 0, ...turned(turn, [0, 0, 1]), 0, ...at, 1], i * 16)
}
