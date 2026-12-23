/** Draws one picture of the paper world. What happens in it is decided elsewhere (show.ts and journey.ts). */

import { Black } from './black.ts'
import { Dark } from './dark.ts'
import { Far, type Hills } from './far.ts'
import { Gem } from './gem.ts'
import type { GL } from './gl.ts'
import { Glow } from './glow.ts'
import { type Lens, matrix } from './lens.ts'
import type { Life } from './life.ts'
import { clamp } from './math.ts'
import { type Scene, heaven, light } from './mood.ts'
import { type Pictures, Screens, type Show } from './screens.ts'
import { type Pose, Sheet } from './sheet.ts'
import { Sky } from './sky.ts'
import { type Files, type Guest, type Screen, Stage } from './stage.ts'
import type { Dark as Darkness } from './trip.ts'

export interface Moment extends Scene {
  lens: Lens
  shows: Record<Screen, Show>
  /** Who is in, from 0 to 1. */
  there: Partial<Record<Guest, number>>
  /** How heads, ears, tails and hands are turned; without it, they rest. */
  poses?: Life['poses']
  /** Sheets in the air. */
  sheets: Pose[]
  /** How far the land has gone past the train, in metres. */
  ride: number
  /** Where the page's text darkens the picture: from and to, as shares of the width, and how much; below zero it gets lighter. */
  veil: readonly [number, number, number]
  /** How far the ruby has turned. */
  turn: number
  /** How far the train has gone into the tunnel, from 0 to 1. */
  tunnel?: number
  /** What stands on the hills around a lit window far away. */
  hills?: Hills
  /** The dark in which one picture is followed; it covers the rest. */
  dark?: Darkness
  time: number
}

export class World {
  readonly stage: Stage
  readonly screens: Screens
  private readonly sky: Sky
  private readonly gem: Gem
  private readonly sheet: Sheet
  private readonly glow: Glow
  private readonly dark: Dark
  private readonly far: Far
  private readonly black: Black
  private readonly gl: GL

  constructor(gl: GL, files: Files) {
    this.gl = gl
    this.stage = new Stage(gl, files)
    this.sky = new Sky(gl, this.stage.fibre)
    this.screens = new Screens(gl, files.stage)
    this.gem = new Gem(gl, files.stage.ruby)
    this.sheet = new Sheet(gl)
    this.glow = new Glow(gl)
    this.dark = new Dark(gl)
    this.far = new Far(gl)
    this.black = new Black(gl)
  }

  ready(): boolean {
    return [this.stage, this.sky, this.screens, this.gem, this.sheet, this.glow, this.dark, this.far, this.black].every((part) => part.ready())
  }

  /** `dt`: how long ago the last picture was, in seconds. */
  draw(now: Moment, pictures: Pictures, dt: number) {
    const { gl } = this
    this.glow.take(pictures.game, pictures.wide, dt)
    const { drawingBufferWidth: w, drawingBufferHeight: h } = gl
    gl.viewport(0, 0, w, h)
    gl.enable(gl.DEPTH_TEST)
    gl.enable(gl.CULL_FACE)
    gl.disable(gl.BLEND)
    gl.depthFunc(gl.LEQUAL)
    gl.clear(gl.DEPTH_BUFFER_BIT | gl.COLOR_BUFFER_BIT)
    if (!now.dark || now.dark.cover < 1) this.house(now, pictures, h / w)
    if (!now.dark) return
    const { cover, frames, sheets, lens } = now.dark
    this.black.draw(cover, frames, this.glow.texture, h / w)
    gl.clear(gl.DEPTH_BUFFER_BIT)
    for (const pose of sheets) this.sheet.draw(matrix(lens, h / w), lens.eye, pose, pictures.game, [0, 1, 0, 0])
  }

  private house(now: Moment, pictures: Pictures, aspect: number) {
    const { gl, stage } = this
    const { lens } = now
    const view = matrix(lens, aspect)
    const veil = [...now.veil, 1 / gl.drawingBufferWidth]
    const past = stage.past(now.ride)
    for (const pose of now.sheets) this.sheet.draw(view, lens.eye, pose, pictures.game, veil)
    this.screens.draw(view, lens.eye, pictures, now.shows, past, veil)
    this.gem.draw(view, lens.eye, { glow: now.ruby, day: now.day, turn: now.turn, veil }, past)
    stage.draw(view, lens, light(stage.file.rooms, now), this.glow.texture, now.ride, now.there, now.poses ?? {}, veil)
    if (now.tunnel) this.dark.draw(view, lens, now.tunnel, stage.file.views.train.depth + 0.7)
    gl.disable(gl.CULL_FACE)
    this.sky.draw(lens, aspect, heaven(now), veil, now.time)
    if (now.hills) this.far.draw(view, now.hills, clamp(now.day), veil)
  }
}
