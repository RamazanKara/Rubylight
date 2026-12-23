/** The game on a canvas of its own: it draws as long as somebody can see it, takes what the hands did a moment ago, and
 *  turns the finished picture where Frame Warp is on. */

import { Delay } from '@/engine/delay.ts'
import { type Controls, Drive } from '@/engine/drive.ts'
import { Game } from '@/engine/game.ts'
import { clamp, follow } from '@/engine/math.ts'
import { Share, onDensity } from '@/engine/share.ts'
import { Pane, turn, within } from '@/engine/warp.ts'
import { aim } from './aim.ts'

/** The most pixels the picture has, for screens large and small. */
const most = { large: 1920 * 1080, small: 1100 * 900 }

interface Setting {
  /** Added to everything the hands do, in milliseconds. */
  delay: number
  /** Where the part begins that Frame Warp turns: 0 for all of it, 1 for none. */
  from: number
  /** Where straight ahead is, from -1 to 1. The view glides there. */
  shift: number
}

export class Table {
  readonly drive = new Drive()
  readonly line = new Delay(3200)
  readonly set: Setting = { delay: 0, from: 1, shift: 0 }
  /** What the hands do now; null while nobody has the wheel. */
  hands: (() => Controls) | null = null
  /** How far somebody looks aside, in radians. */
  look: ((dt: number) => number) | null = null
  /** Called with every picture. */
  after: ((now: number) => void) | null = null
  private readonly canvas: HTMLCanvasElement
  private readonly game: Game
  private readonly pane: Pane
  private readonly small = Math.min(screen.width, screen.height) < 700
  private readonly share = new Share(0.5)
  private readonly ears = new AbortController()
  private readonly ruler = new ResizeObserver(() => this.measure())
  private readonly eye = new IntersectionObserver(([entry]) => {
    this.seen = entry?.isIntersecting ?? true
    this.wake()
  })
  private readonly calm = matchMedia('(prefers-reduced-motion: reduce)')
  /** Where the page has straight ahead by now, and where it is in the picture, so that the car stays in it. */
  private shift: number | null = null
  private ahead = 0
  /** How far across the road the camera has followed the car. */
  private camera = 0
  private frame = 0
  private last = 0
  private seen = true
  private still = false
  private ended = false

  private constructor(canvas: HTMLCanvasElement, gl: WebGL2RenderingContext, car: ArrayBuffer) {
    this.canvas = canvas
    const [w, h] = this.wanted()
    this.game = new Game(gl, car, w, h, this.small ? 2 : 4)
    this.pane = new Pane(gl)
    canvas.addEventListener('webglcontextlost', () => this.end(), { signal: this.ears.signal })
  }

  /** Null where the browser can't draw it at all. It throws when it only didn't work out this time. */
  static async open(canvas: HTMLCanvasElement, url: string): Promise<Table | null> {
    const gl = canvas.getContext('webgl2', { alpha: false, antialias: false, depth: false, stencil: false })
    if (!gl) return null
    const answer = await fetch(url)
    if (!answer.ok) throw new Error(`${url}: ${answer.status}`)
    const car = await answer.arrayBuffer()
    const lost = 'the WebGL context was lost'
    if (gl.isContextLost()) throw new Error(lost)
    const table = new Table(canvas, gl, car)
    // drivers compile in the background as long as nobody asks for a picture
    for (let i = 0; i < 400 && !table.ended && !(table.game.ready() && table.pane.ready()); i++) await new Promise((done) => setTimeout(done, 16))
    if (table.ended) throw new Error(lost)
    // the same moment the page's still picture shows
    for (let i = 0; i < 60; i++) table.drive.step(1 / 60, null)
    table.camera = table.drive.x * 0.86
    table.listen()
    return table
  }

  private listen() {
    this.ruler.observe(this.canvas)
    this.eye.observe(this.canvas)
    const { signal } = this.ears
    document.addEventListener('visibilitychange', () => this.wake(), { signal })
    onDensity(() => this.measure(), signal)
  }

  /** The picture's size: as sharp as the window, within reason, less when the device can't keep up. */
  private wanted(): [number, number] {
    const [w, h] = [Math.max(16, this.canvas.clientWidth), Math.max(16, this.canvas.clientHeight)]
    const dense = Math.min(devicePixelRatio, 2, Math.sqrt(most[this.small ? 'small' : 'large'] / (w * h))) * this.share.now
    return [Math.round(w * dense), Math.round(h * dense)]
  }

  measure() {
    if (this.ended) return
    const [w, h] = this.wanted()
    if (w === this.canvas.width && h === this.canvas.height) return
    this.canvas.width = w
    this.canvas.height = h
    this.game.size(w, h)
    this.draw(0)
    this.wake() // a picture of another shape is aimed anew
  }

  /** The game stands still. Whoever looks around while it does still turns the picture. */
  set rest(on: boolean) {
    this.still = on
    this.wake()
  }

  private wake() {
    if (this.ended || this.frame || !this.seen || document.hidden) return
    this.last = 0
    this.frame = requestAnimationFrame((now) => this.tick(now))
  }

  private tick(now: number) {
    this.frame = 0
    if (this.ended || !this.seen || document.hidden) return
    const real = this.last ? (now - this.last) / 1000 : 1 / 60
    this.last = now
    if (this.share.took(real)) this.measure()
    const dt = clamp(real, 0.001, 0.05)
    const hands = this.hands?.()
    this.line.add(now, [hands?.steer ?? 0, hands?.gas ?? 0, hands?.brake ?? 0, this.look?.(dt) ?? 0])
    const [steer = 0, gas = 0, brake = 0] = this.line.read(now - this.set.delay)
    if (!this.still) this.drive.step(dt, hands ? { steer, gas, brake } : null)
    const there = this.glide(dt)
    this.draw(this.still ? 0 : dt, now, brake)
    this.after?.(now)
    if (this.still && there && !this.look) return // one picture is enough; whoever changes something sets `rest` again
    // the hands may have let go meanwhile, and that has asked for the next picture already
    this.frame ||= requestAnimationFrame((next) => this.tick(next))
  }

  /** Lets the view glide to where the page wants it, and answers whether it is there. */
  private glide(dt: number): boolean {
    const { drive, game, set } = this
    if (!this.still) this.camera = follow(this.camera, drive.x * 0.86, 7, dt) // as in engine/game.ts
    const next = this.calm.matches || this.shift === null ? set.shift : follow(this.shift, set.shift, 4, dt)
    const there = Math.abs(next - set.shift) < 0.002
    this.shift = there ? set.shift : next
    this.ahead = aim(drive, this.camera, game.camera.reach[0], this.shift)
    return there
  }

  private draw(dt: number, now = performance.now(), brake = 0) {
    const { game, pane, line, set } = this
    const looked = (at: number) => (this.look ? (line.read(at)[3] ?? 0) : 0)
    // the picture that arrives shows where one looked a moment ago
    const then = looked(now - set.delay)
    game.draw(this.drive, dt, brake, then, this.ahead)
    pane.draw(game.texture, turn(game.camera, within(game.camera, looked(now) - then)), set.from, this.canvas.width, this.canvas.height)
  }

  /** The browser has taken the canvas away. Nothing of this comes back; a new table can be opened on it later. */
  private end() {
    this.ended = true
    cancelAnimationFrame(this.frame)
    this.ears.abort()
    this.ruler.disconnect()
    this.eye.disconnect()
  }
}
