/** The journey through the paper world: a row of stops, and what is between them. The page says where on the way the
 *  visitor is; the picture follows smoothly, never faster than the bird can fly, and takes the short way if somebody jumps. */

import type { Hills } from './far.ts'
import { type Air, Flight, type Start, arrived, arriving, folded, gone, leaving, natural, waiting } from './flight.ts'
import { type Area, type Hook, type Lens, type View, doors, fit, hung, travel } from './lens.ts'
import { type Vec3, clamp, follow, mix, scale, step } from './math.ts'
import { page, power } from './mood.ts'
import type { Panel, Show } from './screens.ts'
import type { Pose } from './sheet.ts'
import type { Guest, Place, Room, Screen, StageFile } from './stage.ts'
import type { Moment } from './world.ts'

export interface Stop {
  view: View
  /** Screens that show the game here. The bird lifts off from the last one. */
  on: Screen[]
  /** Somebody works at the kitchen's laptop. */
  work?: boolean
  /** Only passed on the way: nobody stays here. */
  pass?: boolean
  /** Seen from outside: a handheld lights its room as if one's eyes had got used to the dark in there. */
  outside?: boolean
  /** The free part of the window that the view's box fills. */
  area: Area
  /** Where the moon hangs; without it, it stays where it was. */
  moon?: Hook
}

const guests: Partial<Record<Screen, Guest>> = { tv: 'in living', handheld: 'in bed', monitor: 'in study', laptop: 'in kitchen' }
const screens: Screen[] = ['tv', 'monitor', 'handheld', 'laptop', 'cabin', 'train']
/** The cabin is behind whoever looks at the house. In that picture a lit window far away on the hills stands for it. */
const yonder: Panel = {
  name: 'cabin', room: 0, normal: [0, -1, 0], width: 0.64, height: 0.36, middle: [-6.6, 20, 6.18],
  corners: [[-6.92, 20, 6], [-6.28, 20, 6], [-6.28, 20, 6.36], [-6.92, 20, 6.36]],
}

type Levels = Partial<Record<Screen, number>>

/** A jump: from wherever the picture is to a stop, in one go. */
interface Leap {
  to: number
  h: number
  begin: number
  lens: Lens
  /** How fast the lens moves already, per second. */
  speed: Lens
  start: Start | null
  light: Levels
  there: Levels
  work: number
}

const still: Lens = { eye: [0, 0, 0], pitch: 0, span: 0, x: 0, y: 0 }
/** The camera waits until the sheet has folded and arrives before it opens. */
const [out, into] = [0.19, 0.85]

export class Journey {
  /** Where the picture is on the way, in stops. */
  at = 0
  /** Where the page wants it to be. */
  goal = 0
  /** How far the train has ridden, in metres. */
  ride = 0
  aspect = 0.6
  /** The last stop is a seat beside the way, right in front of the television. True while somebody sits there. */
  seated = false
  private pace = 0
  private way = 1
  private leap: Leap | null = null
  private readonly flight = new Flight()
  private before: Lens = still
  private speed: Lens = still
  /** Where the moon hangs now, and how far it has been pulled down, as a share of the window's height. */
  moon: Hook = [0.3, 0.8, 0.017]
  tug = 0
  private light: Levels = {}
  private there: Levels = {}
  private hills: Hills = { much: 0, lit: 0, train: 0, middle: yonder.middle }
  private work = 0
  private flying = false
  /** The screen the bird is on its way to. */
  private heads: Panel | null = null
  private h = 0
  private readonly file: StageFile
  private readonly panels: Record<Screen, Panel>
  private stops: Stop[]

  constructor(file: StageFile, panels: Record<Screen, Panel>, stops: Stop[]) {
    this.file = file
    this.panels = panels
    this.stops = stops
  }

  /** New places for the same stops, for instance because the window has another shape. The game stays on the screens it
   *  has moved to. */
  layout(stops: Stop[], aspect: number) {
    this.stops = stops.map((s, i) => ({ ...s, on: this.stops[i]?.on ?? s.on, work: this.stops[i]?.work ?? s.work ?? false }))
    this.aspect = aspect
    this.before = still
  }

  /** The game moves to other screens at a stop, and somebody works at the laptop or not; if the picture is there, the
   *  bird flies. */
  move(stop: number, on: Screen[], work = false) {
    const here = this.stops[stop] as Stop
    const same = here.on.join() === on.join()
    if (same && Boolean(here.work) === work) return
    const was = this.leap ? null : here
    const resting = !this.leap && Math.abs(this.at - stop) < 0.25
    this.stops = this.stops.map((s, i) => (i === stop ? { ...s, on, work } : s))
    if (same) return
    if (resting && was) this.jump(stop, { panel: this.panel(was) })
    else if (this.leap?.to === stop) this.jump(stop)
  }

  /** Puts the picture at the stop closest to the goal at once, without a flight. */
  cut() {
    this.at = this.seated ? this.stops.length - 1 : this.nearest(this.goal)
    this.pace = 0
    this.leap = null
    this.before = still
  }

  /** Whether the picture is on the train, at the way's end. */
  get riding(): boolean {
    return !this.leap && !this.seated && Math.abs(this.at - (this.stops.length - 2)) < 0.02
  }

  /** The stop somebody at this place on the way is closest to. */
  private nearest(at: number): number {
    let best = 0
    this.stops.forEach((s, i) => {
      if (!s.pass && Math.abs(i - at) < Math.abs(best - at)) best = i
    })
    return best
  }

  /** One of a stop's screens as the bird finds it there; without a name, the one it lifts off from. */
  private panel(stop: Stop, screen = stop.on.at(-1) as Screen): Panel {
    return stop.outside && screen === 'cabin' ? yonder : this.panels[screen]
  }

  private lens(stop: Stop): Lens {
    return fit(stop.view, stop.area, this.aspect)
  }

  /** Starts for a stop from wherever things are. */
  private jump(to: number, from?: Start) {
    const last = this.leap
    let begin = 0
    let start: Start | null = from ?? null
    if (!start && this.flying) {
      // the sheet is under way: it folds on, turns round in the air, or closes again where it was about to open
      if (this.h < folded && last?.start) [start, begin] = [last.start, this.h]
      else if (this.h > arrived && this.heads) [start, begin] = [{ panel: this.heads }, folded * (1 - (this.h - arrived) / (1 - arrived))]
      if (!start) {
        begin = Math.min(Math.max(this.h, folded + 0.02), 0.5)
        start = { spot: this.flight.last, at: begin }
      }
    }
    if (!start) {
      const here = this.stops[this.nearest(this.at)] as Stop
      const next = this.stops[to] as Stop
      if (next.on.some((s) => !here.on.includes(s))) start = { panel: this.panel(here) }
    }
    // right after a new layout there is no picture yet to go on from
    const known = this.before !== still
    const lens = known ? this.before : this.lens(this.stops[this.nearest(this.at)] as Stop)
    this.leap = { to, h: begin, begin, lens, speed: known ? this.speed : still, start, light: { ...this.light }, there: { ...this.there }, work: this.work }
  }

  private pair(): [number, number] {
    const a = clamp(Math.floor(this.at), 0, this.stops.length - 2)
    return [a, a + 1]
  }

  /** One step in time. `riding` lets the land go past the train. */
  step(dt: number, riding: boolean) {
    const seat = this.stops.length - 1
    const last = seat - 1
    const goal = clamp(this.goal, 0, last)
    const target = this.seated ? seat : this.nearest(goal)
    if (this.leap) {
      if (target !== this.leap.to && (this.seated || this.leap.to === seat || Math.abs(goal - this.leap.to) > 0.75)) this.jump(target)
      const leap = this.leap
      leap.h = Math.min(1, leap.h + dt / natural)
      if (leap.h >= 1) {
        this.at = leap.to
        this.pace = 0
        this.leap = null
      }
    } else if (this.seated !== this.at > last) this.jump(target)
    else if (!this.seated) {
      const [low, high] = [Math.min(this.at, goal), Math.max(this.at, goal)]
      const skipped = this.stops.some((s, i) => !s.pass && i > low + 0.12 && i < high - 0.12)
      if (skipped && target !== this.nearest(this.at)) this.jump(target)
      else {
        const most = 1 / 1.35
        const wish = clamp((goal - this.at) * 5, -most, most)
        this.pace = follow(this.pace, wish, 20, dt)
        const next = this.at + this.pace * dt
        this.at = Math.abs(goal - next) < 4e-4 && Math.abs(this.pace) < 0.01 ? goal : clamp(next, 0, last)
      }
    }
    if (Math.abs(this.pace) > 0.02) this.way = follow(this.way, Math.sign(this.pace), 5, dt)
    else if (this.leap) this.way = follow(this.way, 1, 8, dt)
    // the train only leaves once everybody is on board, and it is back at its place before anybody gets off
    if (riding && !this.leap && this.at > last - 0.02 && this.at <= last) this.ride += dt * 5.2 * step(0, 3, (this.aboard += dt))
    else {
      this.aboard = 0
      const round = this.file.period * 3
      const home = Math.round(this.ride / round) * round
      this.ride = Math.abs(this.ride - home) < 0.05 ? 0 : follow(this.ride, home, 4.5, dt)
      if (this.ride !== 0 && Math.abs(this.ride - home) > 0.6 && !this.leap && this.at <= last) this.at = Math.max(this.at, last - 0.05)
    }
  }
  private aboard = 0

  /** Everything the picture shows now. */
  moment(time: number, dt: number, day: number, veil: Moment['veil']): Moment {
    const leap = this.leap
    const [i, k] = this.pair()
    const b = this.stops[leap ? leap.to : k] as Stop
    const a = leap ? null : (this.stops[i] as Stop)
    const h = leap ? leap.h : clamp(this.at - i)
    const next = this.lens(b)
    const sheets: Pose[] = []

    // who gets the picture, and from whom
    const has = (s: Screen) => (a ? a.on.includes(s) : (leap?.light[s] ?? 0) > 0.5 && !!leap?.start && 'panel' in leap.start)
    const gets = b.on.find((s) => !has(s)) ?? (a?.on.find((s) => !b.on.includes(s)) ? b.on.at(-1) : undefined)
    const start: Start | null = leap ? leap.start : gets ? { panel: this.panel(a as Stop) } : null
    const source = start && 'panel' in start ? start.panel.name : null
    const hands = !!start && !!gets && !(source === gets && b.on.includes(gets))

    // the camera
    let lens: Lens
    if (leap) {
      const begin = hands ? Math.max(leap.begin, out) : leap.begin
      const t = clamp((h - begin) / (into - begin))
      lens = this.glide(leap, next, b.view, t, (into - begin) * natural)
    } else {
      const from = this.lens(a as Stop)
      const t = hands ? (h - out) / (into - out) : h
      lens = travel(from, next, doors((a as Stop).view, b.view), clamp(t))
    }
    if (this.before !== still && dt > 0) this.speed = change(this.before, lens, dt)
    this.before = lens

    // light and people
    const light: Levels = {}
    const there: Levels = {}
    for (const s of screens) {
      const [was, will] = [leap ? (leap.light[s] ?? 0) : a?.on.includes(s) ? 1 : 0, b.on.includes(s) ? 1 : 0]
      const keeps = was && will && !(hands && gets === s)
      light[s] = keeps ? mix(was, 1, step(0, 0.6, h)) : hands ? Math.max(was * this.fade(leaving, h, leap), will * arriving(h)) : mix(was, will, step(0.25, 0.85, h))
      const [stood, waits] = [leap ? (leap.there[s] ?? 0) : was, will]
      there[s] = keeps ? 1 : Math.max(stood * this.fade(gone, h, leap), waits * waiting(h))
    }
    const work = mix(leap ? leap.work : a?.work ? 1 : 0, b.work ? 1 : 0, step(b.work ? 0.55 : 0.02, b.work ? 0.92 : 0.4, h))
    Object.assign(this, { light, there, work, flying: hands && h > 0.004 && h < 0.996, h })

    // the picture itself
    const shows = {} as Record<Screen, Show>
    for (const s of screens) {
      const settled = (light[s] ?? 0) > 0.98 && (!hands || (s !== source && s !== gets) || (s === source && b.on.includes(s)))
      const play = settled || (hands && s === gets && h >= 0.996) || (hands && s === source && h <= 0.004) || (!hands && (light[s] ?? 0) > 0.5) ? 1 : 0
      const awake = hands && s === gets && s !== 'tv' && s !== 'monitor' ? step(0.3, 0.42, h) * (1 - step(0.84, 0.95, h)) : 0
      shows[s] = { play, idle: s === 'laptop' ? work : play ? 0 : awake * 0.85 }
    }
    const [x0, x1, y0, y1] = b.area
    const air: Air = { x: (x0 + x1) / 2, y: (y0 + y1) / 2 + 0.03, wide: x1 - x0, time, way: this.way, far: Math.abs(next.eye[1] - (leap ? leap.lens : this.lens(a as Stop)).eye[1]) > 20 }
    this.heads = gets ? this.panel(b, gets) : null
    if (hands && start && gets && h > 0.004 && h < 0.996) sheets.push(this.flight.pose(h, start, this.panel(b, gets), lens, this.aspect, air))
    // the window on the hills has no light but the game itself; it is dark while the bird is on its way there or back
    const flies = hands && h > 0.004 && h < 0.996 && (gets === 'cabin' || source === 'cabin')
    if ((a ?? b).outside && (leap || a?.on.includes('cabin')) && light.cabin && !flies) {
      const far = this.flight.pose(1, { panel: yonder }, yonder, lens, this.aspect, air)
      sheets.push({ ...far, wide: far.wide * light.cabin })
    }

    // around that window stands a friend's house, where the PC's own screen plays as well, or the train
    const { hills } = this
    const goes = leap ? b : (a as Stop)
    const far = goes.outside && goes.on.includes('cabin')
    const train = goes.on.includes('monitor') ? 0 : 1
    if (far && (hills.much < 0.03 || !dt)) hills.train = train
    const much = far && hills.train === train ? 1 : 0
    hills.much = dt ? follow(hills.much, much, 3.4, dt) : much
    hills.lit = flies ? 0 : (light.cabin ?? 0)

    const rooms: Moment['screens'] = {}
    const room = (s: Screen) => this.file.rooms[this.panels[s].room] as Room
    const outside = mix(leap ? 0 : a?.outside ? 1 : 0, b.outside ? 1 : 0, h)
    for (const s of screens) if (light[s]) rooms[room(s)] = { game: power[s] * (light[s] as number) * (s === 'handheld' ? 1 + 5 * outside : 1) }
    if (work > 0) rooms.kitchen = { own: scale(page, power.laptop * work) }
    rooms.outside = { game: 6 * (light.tv ?? 0) + 3 * Math.max(light.monitor ?? 0, (light.cabin ?? 0) * (1 - outside), light.train ?? 0) }

    const hangs = b.moon ?? this.moon
    const from = a?.moon ?? this.moon
    const m = leap ? 1 - Math.exp(-dt * 3) : step(0.1, 0.9, h)
    const was = leap ? this.moon : from
    const moon: Hook = [mix(was[0], hangs[0], m), mix(was[1], hangs[1], m), mix(was[2], hangs[2], m)]
    this.moon = moon
    const people: Moment['there'] = {}
    for (const s of screens) {
      const who = guests[s]
      if (who) people[who] = s === 'laptop' ? step(0.02, 0.4, work) : (there[s] ?? 0)
    }
    return {
      lens, shows, sheets, veil, time, day, there: people, screens: rooms, ride: this.ride,
      ruby: 1 + (hands ? 0.9 * Math.sin(Math.PI * clamp(h / 0.45)) : 0),
      turn: 0.35 + 0.5 * Math.sin(time * 0.25),
      ...(hills.much > 0.01 && { hills }),
      moon: hung(lens, this.aspect, [moon[0], moon[1] - this.tug, moon[2]]),
    }
  }

  /** A light that is on its way out goes on from where it was when the jump began. */
  private fade(curve: (h: number) => number, h: number, leap: Leap | null): number {
    if (!leap || leap.begin === 0) return curve(h)
    return curve(h) / Math.max(curve(leap.begin), 1e-3)
  }

  /** The way of a jump: it takes up the speed the lens already has, leaves through the front and comes to rest. */
  private glide(leap: Leap, to: Lens, view: View, t: number, seconds: number): Lens {
    const moving = Math.hypot(...leap.speed.eye) > 0.4
    const here: View = { ...view, eye: leap.lens.eye, pitch: leap.lens.pitch, front: this.door(leap.lens.eye), back: this.door(leap.lens.eye) }
    const [leave, arrive] = doors(here, view)
    if (!moving) return travel(leap.lens, to, [leave, arrive], t)
    const push = (k: 0 | 1 | 2) => leap.lens.eye[k] + clamp((leap.speed.eye[k] * seconds) / 3, -14, 14)
    const k = t + t * t - t * t * t
    const lens = travel(leap.lens, to, [[push(0), push(1), push(2)], arrive], 1)
    const curve = (n: 0 | 1 | 2) => {
      const s = 1 - k
      return leap.lens.eye[n] * s ** 3 + 3 * push(n) * s * s * k + 3 * arrive[n] * s * k * k + to.eye[n] * k ** 3
    }
    const soft = (from: number, speed: number, end: number) => {
      const [t2, t3] = [t * t, t * t * t]
      return from * (2 * t3 - 3 * t2 + 1) + clamp(speed * seconds, -1.2, 1.2) * (t3 - 2 * t2 + t) + end * (3 * t2 - 2 * t3)
    }
    return {
      ...lens,
      eye: [curve(0), curve(1), curve(2)],
      pitch: mix(leap.lens.pitch, to.pitch, step(0, 1, t)),
      span: Math.exp(soft(Math.log(leap.lens.span), leap.speed.span / leap.lens.span, Math.log(to.span))),
      x: soft(leap.lens.x, leap.speed.x, to.x),
      y: soft(leap.lens.y, leap.speed.y, to.y),
    }
  }

  /** The opening closest to a place inside the house, the cabin or the train. */
  private door(eye: Vec3): Vec3 {
    let best: Vec3 = eye
    let far = 3.5
    for (const place of Object.keys(this.file.views) as Place[]) {
      const view = this.file.views[place]
      const d = Math.hypot(view.eye[0] - eye[0], view.eye[1] - eye[1], view.eye[2] - eye[2])
      if (d < far) [best, far] = [view.front, d]
    }
    return best
  }
}

function change(a: Lens, b: Lens, dt: number): Lens {
  return {
    eye: [(b.eye[0] - a.eye[0]) / dt, (b.eye[1] - a.eye[1]) / dt, (b.eye[2] - a.eye[2]) / dt],
    pitch: (b.pitch - a.pitch) / dt,
    span: (b.span - a.span) / dt,
    x: (b.x - a.x) / dt,
    y: (b.y - a.y) / dt,
  }
}
