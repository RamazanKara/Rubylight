/** The machine room: one canvas for the whole page, its loop, its size and its end. */

import { type Last, morning } from './dawn.ts'
import { Drive, type Controls } from './drive.ts'
import { Game } from './game.ts'
import { type GL, load, picture } from './gl.ts'
import { Journey, type Stop } from './journey.ts'
import { clamp, follow } from './math.ts'
import { spot } from './lens.ts'
import { Life, type Pointer } from './life.ts'
import { inside } from './mood.ts'
import type { Pictures } from './screens.ts'
import { Share, onDensity } from './share.ts'
import { type StageFile, fetchStage } from './stage.ts'
import { type Layout, Trip, before } from './trip.ts'
import { type Moment, World } from './world.ts'

interface Options {
  canvas: HTMLCanvasElement
  /** Folder with the stage's files. */
  folder: string
  /** What screens show that don't play. */
  home: { url: string; parts: Pictures['parts'] }
  stops: (file: StageFile, aspect: number) => Stop[]
  /** Where things are in the part that follows one picture. */
  trip: () => Layout
  /** Where the house stands at the end of the page. */
  last: () => Last
  /** Called before the first picture is drawn: the page says where on the way it is. */
  before: (show: Show) => void
  /** Called once the first picture is there. */
  ready: () => void
  /** The picture is gone for good: the page goes on with stills. */
  lost: (why: string) => void
}

/** Pixels the game is drawn with: enough for a television that fills the window, less on a phone. */
const sizes = { large: { wide: 960, high: 540, samples: 4 }, small: { wide: 640, high: 360, samples: 2 } }

export class Show {
  readonly journey: Journey
  readonly trip: Trip
  readonly drive = new Drive()
  private readonly life: Life
  /** Where in the window something moves, for as long as the cats care. */
  private pointer: Pointer | null = null
  private seenAt = 0
  /** Called with every picture drawn. */
  after: (() => void) | null = null
  /** What the visitor does while they have the wheel. */
  hands: Controls | null = null
  /** 0 night, 1 morning. */
  day = 0
  veil: Moment['veil'] = [0, 1, 0]
  /** How far the train is in the tunnel. */
  tunnel = 0
  /** On the train the land goes past. */
  riding = false
  private wished = 0
  /** At the end of the page the morning comes: how light it should be there, and how light it is. Null on the journey. */
  private light: number | null = null
  private sun = 0
  private readonly world: World
  private readonly game: Game
  private readonly pictures: Pictures
  private readonly options: Options
  private readonly file: StageFile
  /** The journey's last picture. */
  private now: Moment | null = null
  /** When somebody last pulled the moon. */
  private pulled = -9
  private frame = 0
  private last = 0
  private time = 0
  private stopped = true
  private paused = false
  private seen = true
  /** Pixels for each of the page's, at most and at least. */
  private readonly most: number
  private readonly share: Share
  private size: [number, number] = [0, 0]
  private readonly ears = new AbortController()
  private readonly ruler: ResizeObserver

  private constructor(gl: GL, options: Options, files: Awaited<ReturnType<typeof fetchStage>>, car: ArrayBuffer, home: ImageBitmap) {
    this.options = options
    this.file = files.stage
    this.world = new World(gl, files)
    const small = Math.min(screen.width, screen.height) < 700
    const { wide, high, samples } = sizes[small ? 'small' : 'large']
    this.game = new Game(gl, car, wide, high, samples)
    this.most = small ? 2 : 1.75
    this.share = new Share(0.75 / Math.min(devicePixelRatio, this.most))
    this.pictures = { game: this.game.texture, wide: this.game.width, home: picture(gl, home, { mips: true, most: 3 }), parts: options.home.parts, sheen: [0.02, 0.013, 0.012] }
    home.close()
    this.journey = new Journey(files.stage, this.world.screens.panels, options.stops(files.stage, 0.6))
    this.trip = new Trip(options.trip())
    this.life = new Life(files.stage.parts)
    this.ruler = new ResizeObserver(() => this.measure())
    this.ruler.observe(options.canvas)
    const signal = this.ears.signal
    options.canvas.addEventListener('webglcontextlost', () => this.end('lost'), { signal })
    document.addEventListener('visibilitychange', () => this.wake(), { signal })
    onDensity(() => this.measure(), signal)
    this.measure()
  }

  /** Loads everything and draws the first picture. Answers null where a still picture is the better choice. */
  static async open(options: Options): Promise<Show | null> {
    const gl = options.canvas.getContext('webgl2', { alpha: false, antialias: true, depth: true, stencil: false, powerPreference: 'default', failIfMajorPerformanceCaveat: true })
    if (!gl) return null
    const { folder, home } = options
    const [files, car, idle] = await Promise.all([fetchStage(folder), fetch(`${folder}car.bin`).then((r) => (r.ok ? r.arrayBuffer() : Promise.reject(new Error(`car: ${r.status}`)))), load(home.url)])
    if (gl.isContextLost()) return null
    const show = new Show(gl, options, files, car, idle)
    // drivers compile in the background if one lets them
    for (let i = 0; i < 400 && !(show.world.ready() && show.game.ready()); i++) await new Promise((done) => setTimeout(done, 16))
    if (gl.isContextLost()) {
      show.close()
      return null
    }
    try {
      for (let i = 0; i < 150; i++) show.drive.step(1 / 60, null)
      options.before(show)
      show.journey.cut()
      show.trip.cut()
      show.stopped = false
      show.draw(1 / 60)
    } catch (error) {
      // a driver that fails at the first picture must not go on behind the stills
      show.close()
      throw error
    }
    options.ready()
    show.wake()
    return show
  }

  private measure() {
    const { canvas } = this.options
    const fine = Math.min(devicePixelRatio, this.most) * this.share.now
    const [w, h] = [Math.max(1, Math.round(canvas.clientWidth * fine)), Math.max(1, Math.round(canvas.clientHeight * fine))]
    if (w === this.size[0] && h === this.size[1]) return
    this.size = [w, h]
    canvas.width = w
    canvas.height = h
    this.arrange(h / w)
    // a new size empties the canvas: fill it before anybody sees that
    if (!this.stopped) this.draw(0)
  }

  private arrange(aspect: number) {
    this.journey.layout(this.options.stops(this.file, aspect), aspect)
    this.trip.layout = this.options.trip()
  }

  /** The page's layout has changed. */
  layout() {
    this.arrange(this.size[1] / this.size[0])
    this.wake()
  }

  /** Whether the canvas is in the window at all. */
  set visible(on: boolean) {
    this.seen = on
    this.wake()
  }

  /** Nothing moves by itself any more; scrolling cuts from place to place. */
  set pause(on: boolean) {
    this.paused = on
    this.wake()
  }
  get pause(): boolean {
    return this.paused
  }

  /** Whether the game is seen at this place of the canvas: x and y from 0 to 1, from the lower left. */
  plays(x: number, y: number): boolean {
    const { now } = this
    if (!now || now.dark || this.light !== null) return false
    return Object.values(this.world.screens.panels).some(({ name, corners }) => {
      if (now.shows[name].play < 0.5) return false
      const all = corners.map((corner) => spot(now.lens, this.size[1] / this.size[0], corner))
      // inside, if it lies on the same side of all four edges
      const sides = all.map(([ax, ay], i) => {
        const [bx, by] = all[(i + 1) % all.length] as (typeof all)[0]
        return Math.sign((bx - ax) * (y - ay) - (by - ay) * (x - ax))
      })
      return all.every(([, , away]) => away > 0) && Math.abs(sides.reduce((sum, side) => sum + side, 0)) === sides.length
    })
  }

  /** Whether the moon hangs at this place of the canvas, or close enough for a finger. */
  hangs(x: number, y: number): boolean {
    if (!this.now || this.now.dark || this.light !== null) return false
    const { clientWidth, clientHeight } = this.options.canvas
    const [mx, my, radius] = this.journey.moon
    return Math.hypot((x - mx) * clientWidth, (y - my) * clientHeight) < Math.max(radius * 1.3 * clientWidth, 22)
  }

  /** Somebody pulls the moon down: it springs back on its thread. */
  pull() {
    this.pulled = this.time
    this.wake()
  }

  /** Something moves at this place of the canvas, x and y from 0 to 1, from the lower left. The cats look at it. */
  lure(x: number, y: number) {
    this.pointer = [x, y]
    this.seenAt = this.time
  }

  /** The morning comes, or the night: smoothly, or at once. */
  dawn(day: number, now = false) {
    this.wished = day
    if (now) this.day = day
    this.wake()
  }

  /** The canvas is at the end of the page now, and it should be this light there; null: it is back at the journey. */
  morning(light: number | null) {
    if (light === this.light) return
    if (this.light === null && light !== null) this.sun = light
    this.light = light
    this.wake()
  }

  /** Goes on drawing if there is a reason to. */
  wake() {
    if (this.stopped || this.frame || !this.seen || document.hidden) return
    this.last = 0
    this.frame = requestAnimationFrame((now) => this.tick(now))
  }

  private tick(now: number) {
    this.frame = 0
    if (this.stopped || !this.seen || document.hidden) return
    const real = this.last ? (now - this.last) / 1000 : 1 / 60
    this.last = now
    const dt = clamp(real, 0.001, 0.05)
    if (this.light !== null) {
      const goal = this.paused ? Math.round(this.light) : this.light
      this.sun = this.paused || Math.abs(goal - this.sun) < 0.002 ? goal : follow(this.sun, goal, 5, dt)
      this.draw(dt)
      if (this.sun !== goal) this.frame = requestAnimationFrame((next) => this.tick(next))
      return
    }
    if (this.paused && !this.trip.filming) {
      this.trip.cut()
      this.journey.cut()
      this.day = this.wished
      this.draw(0)
      return // one picture is enough; the page wakes us when something changes
    }
    if (this.share.took(real)) this.measure()
    this.day = Math.abs(this.wished - this.day) < 0.002 ? this.wished : follow(this.day, this.wished, 2.2, dt)
    const moves = this.trip.step(dt)
    // while one picture is followed, time stands still in the game, and the house can wait
    const flow = this.trip.flow
    if (this.trip.alone) this.journey.cut()
    else this.journey.step(dt, this.riding)
    if (flow > 0) this.drive.step(dt * flow, this.hands)
    this.draw(dt)
    if (!moves && flow === 0 && this.trip.alone) return
    this.frame = requestAnimationFrame((next) => this.tick(next))
  }

  private draw(dt: number) {
    this.time += dt
    if (this.light !== null) {
      this.world.draw(morning(this.file, this.options.last(), this.size[1] / this.size[0], this.sun, this.time), this.pictures, dt || 1)
      return
    }
    const since = this.time - this.pulled
    this.journey.tug = since < 2 ? 0.05 * Math.exp(-3.4 * since) * Math.sin(9.5 * since) : 0
    const flow = this.trip.flow
    if (flow > 0 || !dt) this.game.draw(this.drive, dt * flow, this.hands?.brake ?? 0)
    const [from, to, much] = this.veil
    // nothing gets lighter in the tunnel, not even behind the words
    const now = this.journey.moment(this.time, dt, this.day, [from, to, much < 0 ? much * (1 - inside(this.tunnel)) : much])
    now.tunnel = this.tunnel
    if (this.time - this.seenAt > 3) this.pointer = null
    if (flow > 0) this.life.step(dt * flow, now.lens, this.size[1] / this.size[0], this.pointer, this.drive)
    now.poses = this.life.poses
    if (this.trip.active) {
      const ridden = this.journey.riding
      now.dark = this.trip.scene(this.size[1] / this.size[0], ridden ? { panel: this.world.screens.panels.train, lens: now.lens } : null)
      if (ridden) {
        // the picture has left the phone, and its light with it
        const left = clamp(1 - (this.trip.now - before) / 0.3)
        now.shows.train.play = 0
        if (now.screens.train) now.screens.train = { game: (now.screens.train.game ?? 0) * left ** 1.5 }
      }
    }
    this.now = now
    this.world.draw(now, this.pictures, dt || 1)
    this.after?.()
  }

  end(why: string) {
    if (this.stopped) return
    this.close()
    this.options.lost(why)
  }

  private close() {
    this.stopped = true
    cancelAnimationFrame(this.frame)
    this.ears.abort()
    this.ruler.disconnect()
  }
}
