/** Moves the controller studio on /nightjar/ (Studio.astro): reads a controller through the browser, or the paper one on
 *  the page, and shows both sticks, every button and what Nightjar makes of them. Nothing leaves the page. */

import { type App, clamp, type Family, familyOf, initial, nameOf, type Point, ranges, Rate, Reach, response, Rest, stick, trigger, type Zones } from '@/lib/pad.ts'
import type { Words } from '../text.ts'
import { drag, set, spot, write } from './dom.ts'
import { handles, hill, type Mark, radius, reachLine, rim, side, trail } from './draw.ts'
import { PaperPad, type Reading } from './paper-pad.ts'

type Say = Words['pad']
interface Rumble {
  playEffect: (type: 'dual-rumble', effect: { duration: number; strongMagnitude: number; weakMagnitude: number }) => Promise<unknown>
  effects?: readonly string[]
}

const lasting = 1200 // milliseconds a stick's trail stays
const pressed = 0.12 // a trigger pulled this far counts as pressed

const calm = matchMedia('(prefers-reduced-motion: reduce)')

function studio(root: HTMLElement) {
  const one = <T extends Element = HTMLElement>(selector: string) => root.querySelector<T>(selector)
  const all = <T extends Element = HTMLElement>(selector: string) => [...root.querySelectorAll<T>(selector)]
  const say = JSON.parse(root.dataset['words'] ?? '{}') as Say
  const lang = document.documentElement.lang
  const share = new Intl.NumberFormat(lang, { style: 'percent' })
  const percent = (value: number) => share.format(value)
  const fill = (text: string, values: Record<string, string | number>) => text.replace(/\{(\w+)\}/g, (_, key: string) => String(values[key] ?? ''))

  /* ---- What is known ---- */

  let app: App = 'android'
  const kept: Record<App, Zones> = { android: { ...initial.android }, other: { ...initial.other } }
  const zones = () => kept[app]
  const paper = new PaperPad()
  const rate = new Rate()
  const sides = [0, 1].map(() => ({ x: 0, y: 0, marks: [] as Mark[], reach: new Reach(), rest: new Rest() }))
  const most = [0, 0]
  let tried = new Set<number>()
  let reading: Reading = paper.now
  /** The connected controller's place in the browser's list; none means the paper one. */
  let real: number | undefined
  let known = true
  let family: Family | undefined
  let example = false

  function forget() {
    for (const s of sides) {
      s.marks.length = 0
      s.reach.clear()
      s.rest.clear()
    }
    most.fill(0)
    tried = new Set()
    rate.clear()
    drawReach()
  }

  /* ---- Drawing ---- */

  const art = one<SVGSVGElement>('[data-art]')
  const parts = all<SVGGElement>('[data-part]').map((group) => ({ id: Number(group.dataset['part']), group }))
  const caps = all<SVGGElement>('[data-cap]')
  const pulls = [6, 7].map((id) => ({ group: one<SVGGElement>(`[data-pull="${id}"]`), fill: one<SVGRectElement>(`[data-fill="${id}"]`) }))
  const letters = all<SVGTextElement>('[data-letter]')
  const dials = [0, 1].map((which) => {
    const box = one<SVGSVGElement>(`[data-dial="${which}"]`)
    const part = <T extends SVGElement>(name: string) => box?.querySelector<T>(`[data-${name}]`)
    return {
      box,
      hole: part('hole'),
      rim: part('rim'),
      edges: { inner: box?.querySelector('[data-edge="inner"]'), outer: box?.querySelector('[data-edge="outer"]') },
      grabs: { inner: box?.querySelector('[data-grab="inner"]'), outer: box?.querySelector('[data-grab="outer"]') },
      reach: part('reach'),
      trail: [...(part('trail')?.children ?? [])],
      link: part('link'),
      sent: part('sent'),
      raw: part('raw'),
      tilt: one(`[data-tilt="${which}"]`),
      sentTilt: one(`[data-sent-tilt="${which}"]`),
      tell: one(`[data-tell="${which}"]`),
    }
  })
  const land = {
    ground: one('[data-ground]'),
    slope: one('[data-slope]'),
    ball: one('[data-ball]'),
    drop: one('[data-drop]'),
    inner: one('[data-grip="inner"]'),
    outer: one('[data-grip="outer"]'),
  }
  const slits = [0, 1].map((i) => ({ box: one(`[data-slit="${i}"]`), number: one(`[data-trigger="${i}"]`), name: one(`[data-trigger-name="${i}"]`) }))
  const output = one('[data-pressed]')
  const triedLine = one('[data-tried]')

  const nameOfButton = (id: number): string => {
    if (!known) return fill(say.names.number, { n: id })
    if (id === 17) return say.names.touchpad
    return (id < 10 ? say.names[family ?? (real === undefined ? 'xbox' : 'place')][id] : say.names.rest[id - 10]) ?? fill(say.names.number, { n: id })
  }

  function drawReach() {
    for (const [i, dial] of dials.entries()) set(dial.reach, { d: reachLine(sides[i]?.reach.far ?? new Float32Array()) })
  }

  /** Everything that depends on the three settings. */
  function drawZones() {
    const z = zones()
    const least = Math.abs(z.inner)
    for (const dial of dials) {
      set(dial.hole, { r: least })
      dial.hole?.classList.toggle('lift', z.inner < 0)
      set(dial.rim, { d: rim(z.outer) })
      set(dial.edges.inner, { r: least })
      set(dial.edges.outer, { r: radius - z.outer })
      set(dial.grabs.inner, { r: Math.max(12, least) })
      set(dial.grabs.outer, { r: radius - z.outer })
    }
    const shape = hill(app, z)
    set(land.ground, { d: shape.ground })
    set(land.slope, { d: shape.line })
    const at = handles(app, z)
    set(land.inner, { transform: `translate(${at.inner[0]} ${at.inner[1]})` })
    set(land.outer, { transform: `translate(${at.outer[0]} ${at.outer[1]})` })
    for (const slit of slits) set(slit.box?.querySelector('[data-dead]'), { width: z.trigger * 2.6, rx: Math.min(5, z.trigger * 1.3) })
    for (const key of ['inner', 'outer', 'trigger'] as const) {
      const [from, to] = ranges[app][key]
      const text = percent(z[key] / 100)
      const slider = one<HTMLInputElement>(`[data-zone="${key}"]`)
      if (slider) {
        set(slider, { min: from, max: to, 'aria-valuetext': text })
        slider.value = String(z[key])
        // The bar runs from zero to the value, to either side.
        const ends = [clamp(0, from, to), z[key]].map((value) => (value - from) / (to - from))
        slider.style.setProperty('--from', String(Math.min(...ends)))
        slider.style.setProperty('--to', String(Math.max(...ends)))
      }
      write(one(`[data-zone-is="${key}"]`), text)
    }
    write(one('[data-app-note]'), app === 'android' ? say.androidNote : say.otherNote)
    drawHints()
    busy = true
  }

  /** What was learned about this controller, and which setting helps. */
  function drawHints() {
    const z = zones()
    for (const [i, dial] of dials.entries()) {
      const s = sides[i]
      if (!s) continue
      const least = s.reach.least
      const lines = [
        s.rest.tilt === undefined ? '' : fill(say.rests, { n: percent(s.rest.tilt) }),
        least === undefined ? say.circle : fill(say.reaches, { n: percent(Math.min(1, least)) }),
      ]
      write(dial.tell, lines.filter(Boolean).join(' '))
    }
    const rests = Math.max(...sides.map((s) => s.rest.tilt ?? 0))
    const needs = Math.ceil(rests * 100)
    hint('inner', needs > Math.max(1, z.inner) && needs <= ranges[app].inner[1] ? fill(say.innerHint, { n: percent(rests), least: percent(needs / 100) }) : '')
    const reached = Math.min(...sides.map((s) => s.reach.least ?? 1))
    const gap = Math.ceil((1 - reached) * 100)
    hint('outer', gap > Math.max(1, z.outer) && gap <= 50 ? fill(say.outerHint, { n: percent(reached), least: percent(gap / 100) }) : '')
  }

  function hint(key: 'inner' | 'outer', text: string) {
    const line = one(`[data-hint="${key}"]`)
    write(line, text)
    if (line) line.hidden = !text
  }

  let sway = 0
  let swing = 0
  let shake = 0 // until when the paper controller shakes

  function draw(time: number, passed: number) {
    const z = zones()
    for (const [i, s] of sides.entries()) {
      const dial = dials[i]
      if (!dial) continue
      const [x, y] = stick(app, s.x, s.y, z)
      set(dial.raw, { cx: (s.x * radius).toFixed(1), cy: (s.y * radius).toFixed(1) })
      set(dial.sent, { cx: (x * radius).toFixed(1), cy: (y * radius).toFixed(1) })
      set(dial.link, { d: `M${(s.x * radius).toFixed(1)} ${(s.y * radius).toFixed(1)}L${(x * radius).toFixed(1)} ${(y * radius).toFixed(1)}` })
      while (s.marks.length > 1 && time - (s.marks[1]?.at ?? 0) > lasting) s.marks.shift()
      for (const [n, d] of trail(s.marks, time, dial.trail.length, lasting).entries()) set(dial.trail[n], { d })
      write(dial.tilt, percent(Math.min(1, Math.hypot(s.x, s.y))))
      write(dial.sentTilt, percent(Math.min(1, Math.hypot(x, y))))
      if (known) set(caps[i], { transform: `translate(${(s.x * 13).toFixed(1)} ${(s.y * 13).toFixed(1)})` })
    }

    const [left, right] = sides
    const tilt = Math.min(1, Math.max(Math.hypot(left?.x ?? 0, left?.y ?? 0), Math.hypot(right?.x ?? 0, right?.y ?? 0)))
    const at: Point = [tilt * side, side - response(app, tilt, z) * side]
    set(land.ball, { cx: at[0].toFixed(1), cy: at[1].toFixed(1) })
    set(land.drop, { d: `M${at[0].toFixed(1)} ${side}V${at[1].toFixed(1)}H0` })

    for (const [i, slit] of slits.entries()) {
      const travel = known ? (reading.buttons[6 + i] ?? 0) : 0
      const sent = trigger(app, travel, z.trigger) / 255
      set(slit.box?.querySelector('[data-finger]'), { cx: (travel * 260).toFixed(1) })
      set(slit.box?.querySelector('[data-got]'), { width: (sent * 260).toFixed(1) })
      const far = slit.box?.querySelector('[data-most]')
      set(far, { transform: `translate(${((most[i] ?? 0) * 260).toFixed(1)} 0)` })
      far?.classList.toggle('seen', (most[i] ?? 0) > 0.03)
      write(slit.number, percent(sent))
      set(pulls[i]?.group, { transform: `translate(0 ${(travel * 11).toFixed(1)})` })
      set(pulls[i]?.fill, { height: (travel * 96).toFixed(1) })
    }

    const down = reading.buttons.flatMap((value, id) => (value > (id === 6 || id === 7 ? pressed : 0.5) ? [id] : []))
    for (const { id, group } of parts) group.classList.toggle('on', known && down.includes(id))
    for (const [id, chip] of chips.entries()) chip.classList.toggle('on', down.includes(id))
    write(output, down.map(nameOfButton).join(' + '))
    const count = reading.buttons.length
    write(triedLine, tried.size === count ? fill(say.all, { all: count }) : tried.size ? fill(say.tried, { n: tried.size, all: count }) : '')

    if (art && !calm.matches) {
      // It hangs on two threads: a push to one side makes it swing.
      const push = ((left?.x ?? 0) + (right?.x ?? 0)) * 0.8 + (shake > time ? Math.sin(time / 9) * 3.4 : 0)
      const step = Math.min(0.04, passed / 1000)
      swing += ((push - sway) * 90 - swing * 9) * step
      sway += swing * step
      art.style.rotate = `${sway.toFixed(3)}deg`
    }
  }

  /* ---- Reading ---- */

  let busy = true
  function feed(next: Reading, time: number) {
    reading = next
    for (const [i, s] of sides.entries()) {
      const x = next.axes[i * 2] ?? 0
      const y = next.axes[i * 2 + 1] ?? 0
      if (x !== s.x || y !== s.y || !s.marks.length) {
        s.marks.push({ x, y, at: time })
        busy = true
      }
      s.x = x
      s.y = y
      if (example) continue
      const before = s.reach.least
      if (s.reach.add(x, y)) {
        set(dials[i]?.reach, { d: reachLine(s.reach.far) })
        if (s.reach.least !== before) drawHints()
      }
      if (s.rest.add(x, y, time)) drawHints()
    }
    if (example) return
    for (const i of [0, 1]) most[i] = Math.max(most[i] ?? 0, next.buttons[6 + i] ?? 0)
    for (const [id, value] of next.buttons.entries()) if (value > 0.5) tried.add(id)
  }

  const who = one('[data-who]')
  const chipList = one('[data-chips]')
  let chips: HTMLElement[] = []

  const pads = (): (Gamepad | null)[] => {
    try {
      return navigator.getGamepads()
    } catch {
      return [] // the page isn't allowed to ask
    }
  }

  /** Which controller is on show: the one that was last used. */
  function change(pad: Gamepad | undefined, lost = false) {
    real = pad?.index
    root.classList.toggle('own', !!pad)
    known = !pad || pad.mapping === 'standard'
    family = pad && familyOf(pad.id)
    const { name } = nameOf(pad?.id ?? '')
    if (who) {
      const title = document.createElement('strong')
      title.textContent = name || say.nameless
      if (pad) who.replaceChildren(title, ' ', known ? say.connected : say.unknown)
      else who.textContent = lost ? say.gone : say.paper
    }
    chips = pad && !known ? pad.buttons.map((_, id) => Object.assign(document.createElement('li'), { textContent: String(id) })) : []
    chipList?.replaceChildren(...chips)
    if (chipList) chipList.hidden = !chips.length
    // Where a PlayStation controller has its sticks: both low, the D-pad above.
    const low = family === 'playstation'
    for (const part of all('[data-swap]')) set(part, { transform: `translate(${(part.dataset['swap'] === 'stick') === low ? '251 228' : '170 170'})` })
    const shown = pad ? family : 'xbox'
    for (const [i, letter] of letters.entries()) write(letter, shown === 'xbox' ? 'ABXY'.charAt(i) : shown === 'nintendo' ? 'BAYX'.charAt(i) : '')
    for (const [i, slit] of slits.entries()) write(slit.name, known ? shortName(6 + i) : '')
    forget()
    drawRumble(pad)
    drawRate()
    drawHints()
    busy = true
  }
  const shortName = (id: number) => (family === 'playstation' ? ['L2', 'R2'] : family === 'nintendo' ? ['ZL', 'ZR'] : ['LT', 'RT'])[id - 6] ?? ''

  /* ---- New readings a second ---- */

  const rateNumber = one('[data-rate]')
  const rateNote = one('[data-rate-note]')
  function drawRate() {
    if (rateNumber) rateNumber.hidden = rate.perSecond === undefined
    if (rate.perSecond !== undefined) write(rateNumber, String(rate.perSecond))
    write(rateNote, real === undefined ? say.readingsPaper : rate.perSecond === undefined ? say.readingsTurn : say.readingsNote)
  }

  /* ---- Vibration ---- */

  const motors = all<HTMLButtonElement>('[data-motor]')
  const rumbleNote = one('[data-rumble-note]')
  const engine = (pad: Gamepad | null | undefined): Rumble | undefined => {
    const found = pad?.vibrationActuator as unknown as Rumble | null | undefined
    return found && 'playEffect' in found && (!found.effects || found.effects.includes('dual-rumble')) ? found : undefined
  }
  function drawRumble(pad: Gamepad | undefined) {
    const can = !pad || !!engine(pad)
    for (const motor of motors) motor.disabled = !can
    write(rumbleNote, !pad ? say.paperRumble : can ? '' : say.noRumble)
    if (rumbleNote) rumbleNote.hidden = !!pad && can
  }
  for (const motor of motors) {
    motor.addEventListener('click', () => {
      const strong = motor.dataset['motor'] === 'strong'
      const length = 380
      shake = performance.now() + length
      busy = true
      if (real === undefined) return
      engine(pads()[real])
        ?.playEffect('dual-rumble', { duration: length, strongMagnitude: strong ? 1 : 0, weakMagnitude: strong ? 0 : 1 })
        .catch(() => write(rumbleNote, say.noRumble))
    })
  }

  /* ---- The settings ---- */

  function turn(key: keyof Zones, value: number) {
    const [from, to] = ranges[app][key]
    const next = Math.round(clamp(value, from, to))
    if (kept[app][key] === next) return
    kept[app][key] = next
    drawZones()
  }
  for (const slider of all<HTMLInputElement>('[data-zone]')) slider.addEventListener('input', () => turn(slider.dataset['zone'] as keyof Zones, slider.valueAsNumber))
  for (const choice of all<HTMLInputElement>('[data-app]')) {
    choice.addEventListener('change', () => {
      app = choice.value as App
      drawZones()
    })
  }
  one('[data-reset]')?.addEventListener('click', () => {
    kept[app] = { ...initial[app] }
    drawZones()
  })

  for (const dial of dials) {
    drag(dial.grabs.inner, dial.box, dial.edges.inner, ([x, y]) => turn('inner', Math.hypot(x, y) * (zones().inner < 0 ? -1 : 1)))
    drag(dial.grabs.outer, dial.box, dial.edges.outer, ([x, y]) => turn('outer', radius - Math.hypot(x, y)))
  }
  const landBox = one<SVGSVGElement>('[data-land]')
  drag(land.inner, landBox, land.inner, ([x, y]) => turn('inner', ((x >= side - y ? x : y - side) / side) * 100))
  drag(land.outer, landBox, land.outer, ([x]) => turn('outer', 100 - (x / side) * 100))

  /* ---- The paper controller ---- */

  const pad = one('[data-pad]')
  const hits = all<SVGGraphicsElement>('[data-hit]')
  /** The part under a finger. A finger is wide, so it also gets the nearest one. */
  function under(event: PointerEvent): string | undefined {
    const direct = (event.target as Element).closest<SVGElement>('[data-hit]')?.dataset['hit']
    if (direct || event.pointerType === 'mouse') return direct
    let best: string | undefined
    let least = 24
    for (const hit of hits) {
      const box = hit.getBoundingClientRect()
      const away = Math.hypot(Math.max(box.left - event.clientX, 0, event.clientX - box.right), Math.max(box.top - event.clientY, 0, event.clientY - box.bottom))
      if (away < least) {
        least = away
        best = hit.dataset['hit']
      }
    }
    return best
  }

  /** What was tried before the last touch. */
  let earlier = new Set<number>()

  function touched() {
    if (example) {
      example = false
      forget()
    }
    if (real !== undefined) change(undefined)
    busy = true
  }

  if (pad && art) {
    set(pad, { tabindex: 0, role: 'application' })
    // the frame around it is for those whose last word was a key
    window.addEventListener('keydown', () => pad.classList.add('keyed'), true)
    window.addEventListener('pointerdown', () => pad.classList.remove('keyed'), true)
    pad.addEventListener('pointerdown', (event) => {
      const part = event.button ? undefined : under(event)
      if (!part) return
      touched()
      earlier = new Set(tried)
      paper.take(event.pointerId, part, spot(art, event), performance.now())
      pad.setPointerCapture(event.pointerId)
      // With a mouse there's a keyboard, too, and it plays from now on.
      if (event.pointerType === 'mouse') pad.focus({ preventScroll: true })
      event.preventDefault()
    })
    pad.addEventListener('pointermove', (event) => {
      if (pad.hasPointerCapture(event.pointerId)) paper.move(event.pointerId, spot(art, event))
    })
    // a finger that scrolls past has tried nothing
    pad.addEventListener('pointercancel', () => (tried = earlier))
    pad.addEventListener('lostpointercapture', (event) => paper.drop(event.pointerId, performance.now()))
    pad.addEventListener('keydown', (event) => {
      if (event.ctrlKey || event.altKey || event.metaKey) return
      if (event.code === 'Escape') return pad.blur()
      if (!paper.key(event.code, true)) return
      event.preventDefault()
      if (!event.repeat) touched()
    })
    pad.addEventListener('keyup', (event) => paper.key(event.code, false))
    pad.addEventListener('blur', () => paper.release())
  }

  /* ---- Running, only while someone can see it ---- */

  let inView = false
  let running = false
  let before = 0
  let timer = 0
  let next = 0
  let stamp = 0

  /** A connected controller is asked as often as the browser allows, about every 4 ms, so that its path is the real one. */
  function poll() {
    if (!running) return
    const list = pads()
    for (const found of list) {
      if (!found?.connected || found.index === real) continue
      if (found.buttons.some((button) => button.pressed) || found.axes.slice(0, 4).some((axis) => Math.abs(axis) > 0.6 && Math.abs(axis) < 1)) {
        example = false
        change(found)
      }
    }
    const pad = real === undefined ? undefined : list[real]
    if (pad?.connected) {
      if (pad.timestamp !== stamp) {
        stamp = pad.timestamp
        feed({ axes: [...pad.axes], buttons: pad.buttons.map((button) => button.value) }, performance.now())
      }
      const moves = sides.some((s) => Math.hypot(s.x, s.y) > 0.3)
      if (moves && rate.add(pad.timestamp)) drawRate()
    }
    timer = list.some((found) => found?.connected) ? window.setTimeout(poll, 0) : 0
  }

  function frame(time: number) {
    next = requestAnimationFrame(frame)
    const passed = Math.min(80, time - before)
    before = time
    if (real === undefined) {
      const was = [...reading.axes, ...reading.buttons].join()
      feed(paper.step(time, passed), time)
      if (example && !paper.showing) example = false
      if ([...reading.axes, ...reading.buttons].join() !== was) busy = true
    }
    const trailing = sides.some((s) => s.marks.length > 1)
    if (busy || trailing || shake > time || Math.abs(swing) > 0.002) draw(time, passed)
    busy = real !== undefined
  }

  function run() {
    const should = inView && !document.hidden
    if (should === running) return
    running = should
    if (!running) {
      clearTimeout(timer)
      cancelAnimationFrame(next)
      timer = 0
      return
    }
    before = performance.now()
    next = requestAnimationFrame(frame)
    poll()
  }
  new IntersectionObserver((entries) => {
    inView = entries.at(-1)?.isIntersecting ?? false
    run()
  }).observe(root)
  document.addEventListener('visibilitychange', run)
  window.addEventListener('gamepadconnected', () => running && !timer && poll())
  window.addEventListener('gamepaddisconnected', (event) => event.gamepad.index === real && change(undefined, true))

  // The first time it comes into view, it shows what it can do.
  if (pad && !calm.matches) {
    const once = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return
        once.disconnect()
        if (real !== undefined || tried.size) return
        example = true
        paper.show(performance.now())
      },
      { threshold: 0.8 },
    )
    once.observe(pad)
  }

  change(undefined)
  if (!('getGamepads' in navigator)) write(who, say.blocked)
  drawZones()
}

for (const root of document.querySelectorAll<HTMLElement>('[data-studio]')) studio(root)
