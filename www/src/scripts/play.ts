/** /play/: puts the game into the picture, and wires the wheel, the delay, the blind test and Frame Warp to it. */

import { ready } from '@/data/one.ts'
import { clamp, follow } from '@/engine/math.ts'
import { Hands, controller } from './hands.ts'
import { Blind, type Side, told } from './play/blind.ts'
import { Table } from './play/table.ts'
import { Trace } from './play/trace.ts'

type Mode = 'drive' | 'delay' | 'blind' | 'warp'

const root = document.querySelector<HTMLElement>('[data-play]')
if (root) prepare(root)

function prepare(root: HTMLElement) {
  const find = <T extends HTMLElement>(name: string) => root.querySelector<T>(`[data-${name}]`) as T
  const words = JSON.parse(root.dataset['words'] ?? '{}') as { trouble: Record<'never' | 'now', string>; delay: Record<'none' | 'one' | 'some' | 'unit', string>; blind: Record<string, string> }
  const picture = find('picture')
  const canvas = find<HTMLCanvasElement>('canvas')
  const start = find<HTMLButtonElement>('start')
  const pause = find<HTMLButtonElement>('pause')
  const trouble = find('trouble')
  const form = find<HTMLFormElement>('panel')
  /** The words and the modes stand below the picture. */
  const tall = matchMedia('(max-width: 899px), (max-aspect-ratio: 1/1), (max-height: 500px)')
  /** A phone held sideways: the picture fills the window, the words are on its left and the modes on its right. */
  const low = matchMedia('(max-height: 500px) and (orientation: landscape) and (min-width: 560px)')
  const slider = form.elements.namedItem('delay') as HTMLInputElement
  let table: Table | null = null
  let opening: Promise<Table | null> | null = null
  let mode: Mode = 'drive'
  let driving = false
  /** The visitor wants the game to stand still while nobody drives. */
  let held = false

  // the light the page is in doesn't reach the evening in the game: its bar stays dark over it
  const head = document.querySelector<HTMLElement>('[data-head]')
  let above = true
  new IntersectionObserver(([entry]) => {
    above = entry?.isIntersecting ?? false
    head?.classList.toggle('in-the-dark', above)
    arrange()
  }, { rootMargin: '0px 0px -95% 0px' }).observe(root)

  // ---- the game itself

  /** The game, as soon as it is there; null if it doesn't come. Whoever asks after that tries again. */
  async function open(): Promise<Table | null> {
    if (table) return table
    opening ??= load().finally(() => (opening = null))
    return opening
  }

  async function load(): Promise<Table | null> {
    const made = await Table.open(canvas, '/world/car.bin').catch((why: unknown) => console.warn(why))
    if (made === null) never()
    if (!made) return null
    table = made
    table.after = picturesDrawn
    trouble.textContent = ''
    arrange()
    table.measure()
    root.classList.add('ready')
    return table
  }

  /** The same for a visitor who has asked for it: they are told when it doesn't come. */
  async function want(): Promise<Table | null> {
    trouble.textContent = ''
    const came = await open()
    if (!came && !start.hidden) trouble.textContent = words.trouble.now
    return came
  }

  /** This browser can't draw the game, and trying again wouldn't help. */
  function never() {
    choose('drive')
    start.hidden = true
    form.hidden = true
    trouble.textContent = words.trouble.never
    root.classList.add('broken')
  }

  // a phone may take the picture away while the page is in the background, and give it back later
  canvas.addEventListener('webglcontextlost', (event) => {
    event.preventDefault()
    table = null
    root.classList.remove('ready')
    stop()
  })
  canvas.addEventListener('webglcontextrestored', async () => {
    await opening
    void open()
  })

  /** How much of the window's width is taken at its left and at its right. The road runs in the middle of the rest. */
  function taken(busy: boolean): [left: number, right: number] {
    const edge = (what: string, side: 'left' | 'right') => (root.querySelector(what)?.getBoundingClientRect()[side] ?? 0) / innerWidth
    if (low.matches) return busy ? [0, mode === 'drive' ? 0 : 1 - edge('.panel', 'left')] : [edge('.words', 'right'), 0]
    if (tall.matches) return [0, 0]
    // whoever drives has the road nearly in the middle; the modes are only in the corner then
    return [edge('.side', 'right') * (busy && mode !== 'warp' ? 0.45 : 1), 0]
  }

  /** Makes room for the game, and tells it what the chosen experiment needs. */
  function arrange() {
    // on a small window the picture and an experiment have it to themselves
    const busy = driving || mode === 'warp' || (tall.matches && mode !== 'drive')
    root.classList.toggle('busy', busy)
    document.documentElement.classList.toggle('at-the-wheel', busy && above)
    if (!table) return
    const [left, right] = taken(busy)
    table.set.shift = clamp((left - right) * 0.86, -0.5, 0.5)
    const seam = (table.set.shift + 1) / 2
    root.style.setProperty('--seam', `${(seam * 100).toFixed(1)}%`)
    const warp = root.dataset['warp']
    table.set.from = mode !== 'warp' || warp === 'off' ? 1 : warp === 'half' ? seam : 0
    table.set.delay = mode === 'delay' || mode === 'warp' ? Number(slider.value) : mode === 'blind' && blind && current === blind.late ? blind.level : 0
    table.look = mode === 'warp' ? look : null
    table.hands = driving && mode !== 'warp' ? () => hands.read() : null
    table.rest = held && !driving
  }
  tall.addEventListener('change', arrange)
  addEventListener('resize', arrange)

  /** Lets the game stand still or go on. Driving moves it in any case. */
  function hold(on: boolean) {
    held = on
    pause.toggleAttribute('data-held', on)
    pause.setAttribute('aria-label', (on ? pause.dataset['go'] : pause.dataset['stopLabel']) ?? '')
    arrange()
  }
  pause.addEventListener('click', () => hold(!held))

  // ---- the wheel

  const hands = new Hands(picture, stop)

  /** Answers whether somebody drives then. */
  async function go(): Promise<boolean> {
    const game = await want()
    if (!game || driving) return driving
    driving = true
    root.classList.add('driving')
    hands.take()
    streak = game.drive.passed
    knocks = game.drive.hits
    if (mode === 'warp') choose('drive')
    else arrange()
    settle()
    picture.focus({ preventScroll: true })
    return true
  }

  /** On a phone the game and its sheet fill the window, so the page moves to them. */
  function settle() {
    if (!tall.matches) return
    if (Math.abs(root.getBoundingClientRect().top) > 1) root.scrollIntoView({ block: 'start', behavior: 'instant' })
    root.scrollTop = 0 // when it fills the screen, it is what scrolls
  }

  function stop() {
    if (!driving) return
    driving = false
    root.classList.remove('driving')
    hands.rest()
    if (mode === 'blind' && blind && !blind.done) quit()
    arrange()
    // the picture does nothing any more, and a question of the blind test is gone: the focus goes to where one can start
    const at = document.activeElement
    if (at === picture || !at?.getClientRects().length) (start.getClientRects().length ? start : find('test')).focus({ preventScroll: !tall.matches })
    // on a tall window everything has just moved down, and what has the focus should stay in sight
    else if (tall.matches && at.getBoundingClientRect().bottom > innerHeight) at.scrollIntoView({ block: 'center', behavior: 'instant' })
  }
  /** What the red button does, and holding the picture. */
  const begin = async () => void (await (mode === 'blind' ? test() : go()))
  start.addEventListener('click', () => (driving ? stop() : void begin()))

  // whoever holds the picture and moves it aside drives at once. Upright a finger scrolls the page: the browser takes it then
  let touched: { id: number; x: number } | null = null
  picture.addEventListener('pointerdown', ({ pointerId, clientX, isPrimary }) => {
    if (isPrimary && !driving && mode !== 'warp' && box.dataset['blind'] !== 'after') touched = { id: pointerId, x: clientX }
  })
  picture.addEventListener('pointermove', async ({ pointerId, pointerType, clientX, clientY }) => {
    if (touched?.id !== pointerId || Math.abs(clientX - touched.x) < 8) return
    const { x } = touched
    touched = { id: pointerId, x: NaN } // still down, but nothing more to wait for
    await begin()
    // the hands only know a finger they have seen coming down
    if (driving && touched?.id === pointerId) picture.dispatchEvent(new PointerEvent('pointerdown', { pointerId, pointerType, clientX: x, clientY }))
    touched = null
  })
  for (const name of ['pointerup', 'pointercancel'] as const) picture.addEventListener(name, () => (touched = null))

  // ---- the numbers

  const [speed, passed, best, bestRow] = ['speed', 'passed', 'best', 'best-row'].map((name) => find(name)) as [HTMLElement, HTMLElement, HTMLElement, HTMLElement]
  let [streak, knocks, record] = [0, 0, 0]
  let shown = 0
  const trace = new Trace(find<HTMLCanvasElement>('trace'))

  function picturesDrawn(now: number) {
    if (!table) return
    const { drive } = table
    if (drive.hits !== knocks) {
      knocks = drive.hits
      streak = drive.passed
    }
    if (mode === 'delay') trace.draw(table.line, now, table.set.delay)
    if (now - shown < 120) return
    shown = now
    const run = drive.passed - streak
    if (driving && run > record) record = run
    speed.textContent = String(Math.round(drive.speed * 3.6))
    passed.textContent = String(run)
    best.textContent = String(record)
    bestRow.hidden = record < 1 || record === run
  }

  // ---- the sheet with the experiments

  function choose(next: Mode) {
    if (mode === 'blind' && next !== 'blind') quit()
    mode = next
    root.dataset['mode'] = next
    const radio = form.querySelector<HTMLInputElement>(`[name=mode][value=${next}]`)
    if (radio) radio.checked = true
    if (next === 'warp') {
      stop()
      gaze = 0
      idle = 9
    }
    // here the arrow keys look around, so the keyboard has to get to the picture
    picture.tabIndex = next === 'warp' ? 0 : -1
    arrange()
    if (next !== 'drive') settle()
  }

  function tellDelay() {
    const ms = Number(slider.value)
    const frames = (ms * 60) / 1000
    const text = ms === 0 ? words.delay.none : frames < 1.6 ? words.delay.one : words.delay.some
    find('ms').textContent = `${ms} ms`
    find('late').textContent = text.replace('{ms}', String(ms)).replace('{frames}', String(Math.round(frames)))
    slider.setAttribute('aria-valuetext', `${ms} ${words.delay.unit}`)
    slider.style.setProperty('--share', `${(ms / Number(slider.max)) * 100}%`)
  }

  root.style.setProperty('--ours', (ready / Number(slider.max)).toFixed(4))
  form.addEventListener('submit', (event) => event.preventDefault())
  form.addEventListener('input', (event) => {
    const { name, value } = event.target as HTMLInputElement
    if (name === 'mode') {
      choose(value as Mode)
      void want()
    } else if (name === 'warp') root.dataset['warp'] = value
    else if (name === 'side') current = value as Side
    if (name === 'delay') tellDelay()
    arrange()
  })
  // whoever clicks wants to go on driving: the arrow keys belong to the car again. With the keyboard they stay here
  let clicked = false
  form.addEventListener('pointerdown', () => (clicked = true))
  form.addEventListener('keydown', () => (clicked = false))
  form.addEventListener('change', () => clicked && (driving || mode === 'warp') && setTimeout(() => picture.focus({ preventScroll: true })))

  // ---- Frame Warp: the car drives itself, somebody looks around

  let gaze = 0
  let idle = 9
  let pull: { id: number; from: number; gaze: number } | null = null
  const keys = new Set<string>()
  const widest = 0.62

  picture.addEventListener('pointerdown', (event) => {
    if (mode !== 'warp' || event.pointerType === 'mouse') return
    pull = { id: event.pointerId, from: event.clientX, gaze }
    picture.setPointerCapture(event.pointerId)
  })
  picture.addEventListener('pointermove', (event) => {
    if (mode !== 'warp') return
    const { left, width } = picture.getBoundingClientRect()
    if (event.pointerType === 'mouse') gaze = clamp(((event.clientX - left) / width - (table ? (table.set.shift + 1) / 2 : 0.5)) * 1.9, -widest, widest)
    else if (pull?.id === event.pointerId) gaze = clamp(pull.gaze + ((event.clientX - pull.from) / width) * 1.7, -widest, widest)
    else return
    idle = 0
  })
  for (const name of ['pointerup', 'pointercancel'] as const) picture.addEventListener(name, () => (pull = null))
  addEventListener('keydown', (event) => {
    if (event.ctrlKey || event.metaKey || event.altKey) return
    if (mode === 'warp' && document.activeElement === picture && /^Arrow(Left|Right)$/.test(event.key)) {
      keys.add(event.key)
      event.preventDefault()
    }
  })
  addEventListener('keyup', (event) => keys.delete(event.key))
  addEventListener('blur', () => keys.clear())

  let sway = 0
  /** Where somebody looks now. While nobody does, the camera swings by itself, so that there is something to see. */
  function look(dt: number): number {
    const pad = controller()
    const stick = [pad?.axes[2] ?? 0, pad?.axes[0] ?? 0].find((v) => Math.abs(v) > 0.12) ?? 0
    const push = (keys.has('ArrowRight') ? 1 : 0) - (keys.has('ArrowLeft') ? 1 : 0) + stick
    if (push) {
      gaze = clamp(gaze + push * 2.1 * dt, -widest, widest)
      idle = 0
    }
    idle += dt
    if (idle > 2.5 && !held) {
      sway += dt
      gaze = follow(gaze, 0.34 * Math.sin(sway * 2), 5, dt)
    } else sway = 0
    return gaze
  }

  // ---- the blind test

  const box = root.querySelector<HTMLElement>('[data-blind]') as HTMLElement
  let blind: Blind | null = null
  let current: Side = 'a'
  /** What a friend gets to read. */
  let message = ''

  function quit() {
    blind = null
    box.dataset['blind'] = 'before'
  }

  function ask() {
    if (!blind) return
    find('question').textContent = (words.blind['question'] ?? '').replace('{n}', String(blind.answers + 1))
    for (const mark of box.querySelectorAll<HTMLElement>('[data-level]')) {
      const ms = Number(mark.dataset['level'])
      mark.classList.toggle('felt', ms > blind.level || blind.done)
      mark.classList.toggle('now', !blind.done && ms === blind.level)
      mark.style.setProperty('--part', `${blind.half ? 50 : 0}%`)
    }
    arrange()
  }

  async function test(): Promise<void> {
    if (!(await go()) || mode !== 'blind') return
    blind = new Blind()
    current = 'a'
    const first = form.querySelector<HTMLInputElement>('[name=side][value=a]')
    if (first) first.checked = true
    find('verdict').textContent = ''
    box.dataset['blind'] = 'during'
    ask()
    picture.focus({ preventScroll: true })
  }

  function answer(side: Side) {
    if (!blind || blind.done) return
    const before = blind.level
    const right = blind.answer(side)
    if (blind.done) return finish()
    find('verdict').textContent = (right ? (blind.level === before ? words.blind['again'] : words.blind['right']) : words.blind['wrong']) ?? ''
    ask()
    // whoever clicks drives on with the space bar too; with the keyboard the next answer stays one press away
    if (clicked) picture.focus({ preventScroll: true })
  }

  function finish() {
    if (!blind) return
    const { felt } = blind.result
    const { found, limit, message: said } = told(blind.result, words.blind)
    ask()
    for (const mark of box.querySelectorAll<HTMLElement>('[data-level]')) mark.classList.toggle('felt', felt !== null && Number(mark.dataset['level']) >= felt)
    find('found').textContent = found
    find('limit').textContent = limit
    message = said
    box.dataset['blind'] = 'after'
    arrange()
    // the buttons for the answers are gone, and this way a screen reader says the result
    find('found').focus()
  }

  for (const button of box.querySelectorAll<HTMLButtonElement>('[data-test]')) button.addEventListener('click', () => void test())
  for (const button of box.querySelectorAll<HTMLButtonElement>('[data-pick]')) button.addEventListener('click', () => answer(button.dataset['pick'] as Side))
  addEventListener('keydown', (event) => {
    if (mode !== 'blind' || !blind || blind.done || !/^[12]$/.test(event.key)) return
    const other = form.querySelector<HTMLInputElement>(`[name=side][value=${event.key === '1' ? 'a' : 'b'}]`)
    if (other) other.checked = true
    current = event.key === '1' ? 'a' : 'b'
    arrange()
  })

  const tell = find<HTMLButtonElement>('tell')
  tell.addEventListener('click', async () => {
    const text = message
    const url = `${location.origin}${location.pathname}#blind`
    const label = tell.querySelector('span')
    try {
      if (navigator.share) return await navigator.share({ text, url })
      await navigator.clipboard.writeText(`${text} ${url}`)
      if (!label) return
      const before = label.textContent
      label.textContent = words.blind['copied'] ?? ''
      setTimeout(() => (label.textContent = before), 1600)
    } catch {
      // the visitor changed their mind, or the browser says no
    }
  })

  // ---- the whole screen

  const full = find<HTMLButtonElement>('full')
  if (document.fullscreenEnabled) {
    full.hidden = false
    const plain = full.getAttribute('aria-label') ?? ''
    full.addEventListener('click', () => void (document.fullscreenElement ? document.exitFullscreen() : root.requestFullscreen()).catch(() => undefined))
    document.addEventListener('fullscreenchange', () => full.setAttribute('aria-label', document.fullscreenElement ? (full.dataset['back'] ?? '') : plain))
  }

  // a controller can start by itself
  let waiting = 0
  addEventListener('gamepadconnected', () => {
    clearInterval(waiting)
    let before = false
    waiting = window.setInterval(() => {
      if (document.hidden) return
      const pad = controller()
      if (!pad) return clearInterval(waiting)
      const pressed = pad.buttons[0]?.pressed || (pad.buttons[7]?.value ?? 0) > 0.5
      if (pressed && !before && !driving && mode !== 'warp') void begin()
      before = pressed
    }, 100)
  })

  // ---- the first look belongs to the words, the game follows

  start.hidden = false
  form.hidden = false
  tellDelay()
  // a link on another page can lead to one of the experiments
  const asked = location.hash.slice(1)
  if (asked === 'blind' || asked === 'warp') choose(asked)
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) hold(true)
  if (import.meta.env.DEV) Object.assign(window, { play: { get table() { return table }, get blind() { return blind } } })
  const saving = (navigator as { connection?: { saveData?: boolean } }).connection?.saveData
  if (saving) return
  const soon = () => ('requestIdleCallback' in window ? requestIdleCallback(() => void open(), { timeout: 1200 }) : setTimeout(() => void open(), 200))
  if (document.readyState === 'complete') soon()
  else addEventListener('load', soon, { once: true })
}
