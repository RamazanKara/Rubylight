/** The rooms of /features/ that change with what one looks at. Some areas have one large room beside their entries: it shows
 *  the film of the entry one points at, has reached with the keyboard or has beside the room while scrolling, and a red
 *  thread leads from the room to it. In the others every entry has its own room. */

import { light, still } from '../box.ts'

type Point = readonly [x: number, y: number]

/** A thread between two points. It is longer than the way, so it hangs down in the middle, by `slack`. */
export const hang = ([x, y]: Point, [u, v]: Point, slack: number) =>
  `M${x.toFixed(1)} ${y.toFixed(1)}Q${((x + u) / 2).toFixed(1)} ${((y + v) / 2 + slack).toFixed(1)} ${u.toFixed(1)} ${v.toFixed(1)}`

let pointer = ''
/** Whether the pointer itself has moved. While one scrolls, the page moves below it, and Safari tells that as well. */
const moved = ({ clientX, clientY }: PointerEvent) => pointer !== (pointer = `${clientX} ${clientY}`)

/** What each area with a large room does with an entry. */
const stages = new Map<Element, (entry: HTMLElement, atOnce?: boolean) => void>()

/** The room in which one sees a feature: the large one beside it, or its own. */
export function roomOf(entry: HTMLElement): HTMLElement | undefined {
  const area = entry.closest('[data-area]')
  const stage = area?.querySelector<HTMLElement>('[data-stage]')
  const room = stage?.querySelector<HTMLElement>(`[data-film="${entry.id}"]`)
  if (area && stage?.offsetWidth && room) {
    stages.get(area)?.(entry, true)
    return room
  }
  const own = entry.querySelector<HTMLElement>('[data-box]')
  if (!own?.offsetWidth) return undefined
  own.classList.add('near')
  return own
}

/** Hangs an area's thread between two points, seen from the area's corner. When it is pulled, it swings and comes to rest. */
function hangUp(area: HTMLElement, ends: () => readonly [Point, Point] | undefined) {
  const thread = area.querySelector<SVGSVGElement>('[data-thread]')
  const line = thread?.querySelector('path')
  const knot = thread?.querySelector('circle')
  /** How far its end still is from where it belongs, and how much it swings. */
  let off: Point = [0, 0]
  let swing = 0
  let since = 0
  let frame = 0
  const draw = () => {
    const found = ends()
    thread?.classList.toggle('there', Boolean(found))
    if (!found) return
    const [a, [x, y]] = found
    const end: Point = [x + off[0], y + off[1]]
    const time = (performance.now() - since) / 1000
    line?.setAttribute('d', hang(a, end, 14 + Math.hypot(end[0] - a[0], end[1] - a[1]) * 0.12 + swing * Math.exp(-time * 4) * Math.sin(time * 17)))
    knot?.setAttribute('cx', end[0].toFixed(1))
    knot?.setAttribute('cy', end[1].toFixed(1))
  }
  const settle = () => {
    off = [off[0] * 0.8, off[1] * 0.8]
    draw()
    frame = performance.now() - since < 1200 ? requestAnimationFrame(settle) : 0
  }
  /** `from` is how far away its end was until now. */
  const pull = (from: Point = [0, 0]) => {
    if (still()) return draw()
    off = from
    swing = 26
    since = performance.now()
    frame ||= requestAnimationFrame(settle)
  }
  return { draw, pull }
}

/** Calls while a part of the page is in the window and moves. */
function whileSeen(area: HTMLElement, call: () => void) {
  let waiting = 0
  const later = () =>
    (waiting ||= requestAnimationFrame(() => {
      waiting = 0
      call()
    }))
  new IntersectionObserver(
    (seen) => {
      const there = Boolean(seen.at(-1)?.isIntersecting)
      for (const event of ['scroll', 'resize'] as const) {
        if (there) addEventListener(event, later, { passive: true })
        else removeEventListener(event, later)
      }
      if (there) call()
    },
    { rootMargin: '10% 0px' },
  ).observe(area)
}

function wireStage(area: HTMLElement, stage: HTMLElement) {
  const films = new Map([...stage.querySelectorAll<HTMLElement>('[data-film]')].map((film) => [film.dataset['film'], film]))
  const entries = [...area.querySelectorAll<HTMLElement>('.best .entry')]
  /** The entries pass by the room, or they stand around it. */
  const passing = stage.dataset['stage'] === 'passing'
  let [now] = entries
  let shown = stage.querySelector<HTMLElement>('.on')
  let pointed: HTMLElement | undefined
  let later = 0

  /** From the edge of the room to where the entry begins, if the room is the entry's own, one can see both and there is a way
   *  between them. */
  const ends = () => {
    if (!now || !films.has(now.id) || !stage.offsetWidth) return undefined
    const from = area.getBoundingClientRect()
    const room = stage.getBoundingClientRect()
    const to = now.getBoundingClientRect()
    if (to.top < 90 || to.top > innerHeight || (to.top > room.bottom - 8 && to.left < room.right)) return undefined
    const right = to.left > room.left + room.width / 2
    return [
      [(right ? room.right : room.left) - from.left, room.top + room.height * 0.42 - from.top],
      [(right ? to.left : to.right) - from.left, to.top - from.top],
    ] as const
  }
  const thread = hangUp(area, ends)

  const change = (film: HTMLElement) => {
    if (film === shown) return
    // the light goes out in the one room and on in the other, which looks like one room with something new in it
    const box = film.querySelector<HTMLElement>('[data-box]')
    box?.classList.remove('lit', 'rested')
    shown?.classList.remove('on')
    film.classList.add('on')
    shown = film
    if (box) light(box)
  }

  const show = (entry: HTMLElement, atOnce = false) => {
    const film = films.get(entry.id)
    clearTimeout(later)
    // whoever scrolls past quickly sees the room that matters
    if (film && atOnce) change(film)
    else if (film) later = window.setTimeout(() => change(film), 70)
    if (entry === now) return
    const before = ends()
    now?.classList.remove('now')
    entry.classList.add('now')
    now = entry
    const after = ends()
    // from one side of the room to the other the thread doesn't cross the picture
    const near = before && after && before[0][0] === after[0][0]
    thread.pull(near ? [before[1][0] - after[1][0], before[1][1] - after[1][1]] : [0, 0])
  }
  stages.set(area, show)
  now?.classList.add('now')

  /** The pointer or the keyboard is at an entry one can see. */
  const held = () => {
    if (pointed) return true
    const box = entries.find((entry) => entry.querySelector(':focus-visible'))?.getBoundingClientRect()
    return box !== undefined && box.bottom > 90 && box.top < innerHeight
  }

  for (const entry of entries) {
    entry.addEventListener('pointermove', (event) => {
      if (!moved(event) || event.pointerType !== 'mouse' || pointed === entry) return
      pointed = entry
      show(entry)
    })
    entry.addEventListener('pointerleave', () => (pointed = undefined))
    entry.addEventListener('focusin', () => {
      if (entry.querySelector(':focus-visible')) show(entry)
    })
  }

  whileSeen(area, () => {
    if (!stage.offsetWidth) return
    if (passing && !held()) {
      const room = stage.getBoundingClientRect()
      const far = (entry: HTMLElement) => {
        const { top, height } = entry.getBoundingClientRect()
        return Math.abs(top + height * 0.4 - room.top - room.height * 0.42)
      }
      const nearest = entries.reduce((a, b) => (far(b) < far(a) ? b : a))
      if (nearest !== now) show(nearest)
    }
    thread.draw()
  })
}

/** Two rooms with a string between them, as children do with two cups: it trembles when something happens in one of them. */
function wireString(area: HTMLElement) {
  const [one, other] = area.querySelectorAll<HTMLElement>('.best [data-box]')
  if (!one || !other) return
  const thread = hangUp(area, () => {
    const [from, a, b] = [area, one, other].map((part) => part.getBoundingClientRect())
    // where they stand below each other there is no way between them
    if (!from || !a || !b || b.left < a.right + 24 || b.top > a.bottom) return undefined
    return [
      [a.right - from.left, a.top + a.height * 0.56 - from.top],
      [b.left - from.left, b.top + b.height * 0.62 - from.top],
    ]
  })
  whileSeen(area, () => thread.draw())
  for (const room of [one, other]) {
    room.closest('.entry')?.addEventListener('pointerenter', () => thread.pull())
    new MutationObserver(() => room.classList.contains('lit') && thread.pull()).observe(room, { attributeFilter: ['class'] })
  }
}

export function wireStages() {
  for (const area of document.querySelectorAll<HTMLElement>('[data-area]')) {
    const stage = area.querySelector<HTMLElement>('[data-stage]')
    if (stage) wireStage(area, stage)
    else if (area.querySelector('[data-thread]')) wireString(area)
    // the keyboard lights a room as the mouse does (Box.astro)
    area.addEventListener('focusin', ({ target }) => {
      const entry = (target as HTMLElement).closest<HTMLElement>('.entry')
      const box = entry?.querySelector<HTMLElement>('[data-box].lit')
      if (box && (target as HTMLElement).matches(':focus-visible') && !still()) light(box)
    })
  }
  // a link can lead to an entry in the middle of the page
  const arrive = () => {
    const entry = document.getElementById(location.hash.slice(1))
    if (entry?.matches('.entry')) roomOf(entry)
  }
  addEventListener('hashchange', arrive)
  arrive()
}
