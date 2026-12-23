/** Brings the home page's paper house to life. Without this script, or where it had better not run, the page has the same
 *  words and still pictures. */

import type { Show } from '@/engine/show.ts'
import type { Screen } from '@/engine/stage.ts'
import { flip, onTheme, theme } from '@/lib/theme.ts'
import { bar } from './home/bar.ts'
import { Stills } from './home/stills.ts'

const root = document.querySelector<HTMLElement>('[data-journey]')
const canvas = document.querySelector<HTMLCanvasElement>('[data-canvas]')
const stage = document.querySelector<HTMLElement>('[data-stage]')
if (root && canvas && stage) prepare(root, canvas, stage)

/** A note for the next visit in this tab: a page that didn't survive its own picture doesn't try again. */
const note = 'scene'
function remember(starting: boolean) {
  try {
    if (starting) sessionStorage.setItem(note, 'starting')
    else sessionStorage.removeItem(note)
  } catch {
    // private windows may refuse; then nothing is remembered
  }
}
function crashed(): boolean {
  try {
    return sessionStorage.getItem(note) === 'starting'
  } catch {
    return false
  }
}

function prepare(root: HTMLElement, canvas: HTMLCanvasElement, stage: HTMLElement) {
  const tall = matchMedia('(max-width: 559px), (max-aspect-ratio: 1/1)')
  const calm = matchMedia('(prefers-reduced-motion: reduce)')
  /** A small phone held sideways: the desk is small from the start, or it would lie on the buttons beside it. */
  const cramped = matchMedia('(max-height: 540px) and (max-width: 699px)')
  const day = () => (theme() === 'light' ? 1 : 0)
  /** The side the words stand on is a little darker at night, and lighter by day. */
  const veil = () => (tall.matches ? [0, 1, 0] : [0.2, 0.72, day() ? -0.7 : 0.46]) as [number, number, number]
  const stills = new Stills(root, stage, tall)
  stills.begin()
  bar(root)
  onTheme(() => stills.follow())
  let started = false
  let seat: { stop(): void } | null = null

  /** No live picture, for now or for good. */
  function without(why?: string) {
    if (why) console.info(`The paper house goes on in still pictures (${why}).`)
    seat?.stop()
    document.documentElement.classList.remove('live')
    canvas.classList.remove('playing')
    root.classList.remove('driving', 'following', 'measuring', 'inside', 'sofa')
    for (const part of root.querySelectorAll<HTMLElement>('[data-desk], [data-sit], [data-lose]')) part.hidden = true
    stills.begin()
  }

  const parts = () => Promise.all([import('@/engine/show.ts'), import('@/engine/places.ts'), import('./home/way.ts'), import('./home/wheel.ts'), import('./home/dawn.ts')])

  async function start() {
    if (started) return
    started = true
    remember(true)
    // leaving the page while it loads is no crash
    addEventListener('pagehide', () => remember(false), { once: true })
    // a script that got lost on the way is fetched once more
    const [{ Show }, places, { Way }, { wheel }, { dawn }] = await parts().catch(() => new Promise((done) => setTimeout(done, 2000)).then(parts))
    const shape = () => (tall.matches ? 'tall' : 'wide')
    let way: InstanceType<typeof Way> | undefined
    const show = await Show.open({
      canvas,
      folder: '/world/',
      home: { url: stage.dataset['home'] ?? '', parts: JSON.parse(stage.dataset['parts'] ?? '{}') },
      stops: (file, aspect) => places.stops(file, aspect, tall.matches),
      trip: () => places.trips[shape()],
      last: () => places.last[shape()],
      before: (show) => {
        show.dawn(day(), true)
        show.veil = veil()
        way = new Way(root, tall, show)
        way.survey()
      },
      ready: () => {
        document.documentElement.classList.add('live')
        canvas.classList.add('playing')
        stills.end()
      },
      lost: without,
    }).catch((why: unknown) => {
      console.warn(why)
      return null
    })
    remember(false)
    if (!show || !way) return without()
    if (import.meta.env.DEV) Object.assign(window, { show })
    const along = way
    addEventListener('scroll', () => along.follow(), { passive: true })
    new ResizeObserver(() => along.survey()).observe(root)
    const morning = dawn(canvas, show, day)
    tall.addEventListener('change', () => {
      show.veil = veil()
      show.layout()
      along.survey()
    })
    onTheme(() => {
      show.veil = veil()
      show.dawn(day())
      morning.follow()
    })
    controls(show, along, wheel)
  }

  function controls(show: Show, way: { follow(settled?: boolean): void }, wheel: typeof import('./home/wheel.ts').wheel) {
    const find = <T extends HTMLElement>(name: string) => root.querySelector<T>(`[data-${name}]`)
    const desk = find('desk')
    if (desk) desk.hidden = false

    const pause = find<HTMLButtonElement>('pause')
    const hold = (on: boolean) => {
      show.pause = on
      document.documentElement.classList.toggle('held', on)
      pause?.toggleAttribute('data-held', on)
      pause?.setAttribute('aria-label', (on ? pause.dataset['go'] : pause.dataset['stopLabel']) ?? '')
    }
    pause?.addEventListener('click', () => hold(!show.pause))
    if (calm.matches) hold(true)

    const drive = find<HTMLButtonElement>('drive')
    const sit = find<HTMLButtonElement>('sit')
    if (sit) sit.hidden = false
    sit?.addEventListener('click', () => {
      drive?.click()
      // that button is gone from view now, the one to get up with isn't
      drive?.focus({ preventScroll: true })
    })
    let held = false
    seat = drive && wheel(drive, stage, show, () => {
      held = show.pause
      hold(false)
      root.classList.add('driving')
      document.documentElement.classList.add('at-the-wheel')
      show.veil = [0, 1, 0]
    }, () => {
      root.classList.remove('driving')
      document.documentElement.classList.remove('at-the-wheel')
      // in a large window one sat down with the other button, and this one goes
      if (sit?.checkVisibility() && document.activeElement === drive) sit.focus({ preventScroll: true })
      show.veil = veil()
      // what stood still before does so again
      hold(held || show.pause)
      way.follow(true)
    })
    // pressing the game itself does the same as the button, and pulling the moon the same as the switch for day and night
    const on = (what: 'plays' | 'hangs', { clientX, clientY }: MouseEvent) => {
      const { left, bottom, width, height } = canvas.getBoundingClientRect()
      return !root.classList.contains('driving') && show[what]((clientX - left) / width, (bottom - clientY) / height)
    }
    const aim = find('aim')
    canvas.addEventListener('pointermove', (event) => {
      const game = on('plays', event)
      canvas.style.cursor = game || on('hangs', event) ? 'pointer' : ''
      stage.classList.toggle('aimed', game && event.pointerType === 'mouse')
      const { left, top } = stage.getBoundingClientRect()
      if (game && aim) aim.style.translate = `${event.clientX - left}px ${event.clientY - top}px`
    })
    canvas.addEventListener('pointerleave', () => stage.classList.remove('aimed'))
    // the cats look at whatever moves, over the words as well
    for (const event of ['pointermove', 'pointerdown'] as const) {
      root.addEventListener(event, ({ clientX, clientY }) => {
        const { left, bottom, width, height } = canvas.getBoundingClientRect()
        show.lure((clientX - left) / width, (bottom - clientY) / height)
      })
    }
    canvas.addEventListener('click', (event) => {
      if (on('hangs', event)) {
        show.pull()
        return flip()
      }
      if (!on('plays', event)) return
      stage.classList.remove('aimed')
      drive?.click()
    })
    // the words can't be seen from behind the wheel: whoever goes on to them gets up
    root.addEventListener('focusin', ({ target }) => {
      if (!stage.contains(target as Node)) seat?.stop()
    })

    // pointing at a room's name lets the bird fly there. On the laptop somebody works while the PC's own screen plays. A
    // friend and the train are far away: the bird flies off over the hills, and comes home afterwards
    const lit: Record<string, Screen[]> = { tv: ['tv'], handheld: ['handheld'], laptop: ['monitor'], friend: ['cabin', 'monitor'], train: ['cabin'] }
    for (const link of root.querySelectorAll<HTMLElement>('[data-lights]')) {
      const name = link.dataset['lights'] ?? ''
      const fly = (on = lit[name], work = name === 'laptop') => {
        if (on) show.journey.move(1, on, work)
        show.wake()
      }
      for (const event of ['pointerenter', 'focus']) link.addEventListener(event, () => fly())
      if (lit[name]?.includes('cabin')) for (const event of ['pointerleave', 'blur']) link.addEventListener(event, () => fly(['monitor']))
    }

    const lose = find<HTMLButtonElement>('lose')
    if (lose) {
      lose.hidden = false
      lose.addEventListener('click', () => {
        show.trip.play()
        show.wake()
      })
    }

    const clock = find('clock')
    const told = find('told')
    const form = new Intl.NumberFormat(document.documentElement.lang, { minimumFractionDigits: 1, maximumFractionDigits: 1 })
    let shown = ''
    show.after = () => {
      const { now, active } = show.trip
      if (active) seat?.stop()
      root.classList.toggle('following', now > -0.8)
      desk?.classList.toggle('in-the-dark', now > -0.8 || show.tunnel > 0.6)
      root.classList.toggle('inside', cramped.matches || show.journey.at > 1.6)
      root.classList.toggle('sofa', Math.abs(show.journey.at - 2) < 0.4)
      root.classList.toggle('measuring', now > -0.12)
      const text = form.format(Math.max(0, Math.min(now, 16.7)))
      if (clock && text !== shown) clock.textContent = shown = text
      const tells = told?.dataset[show.trip.tells ?? ''] ?? ''
      if (told && told.textContent !== tells) told.textContent = tells
    }
  }

  // the first look belongs to the words; the house wakes up right after
  const saving = (navigator as { connection?: { saveData?: boolean } }).connection?.saveData
  const weak = ((navigator as { deviceMemory?: number }).deviceMemory ?? 8) < 3
  if (saving || weak || crashed()) return without()
  const begin = () =>
    start().catch((why: unknown) => {
      // a script got lost on the way, or the site has changed since this page was opened
      remember(false)
      without(String(why))
    })
  const soon = () => ('requestIdleCallback' in window ? requestIdleCallback(begin, { timeout: 1500 }) : setTimeout(begin, 200))
  if (document.readyState === 'complete') soon()
  else addEventListener('load', soon, { once: true })
}

// the link for the PC goes out through the phone's own share sheet
for (const link of document.querySelectorAll<HTMLAnchorElement>('[data-share]')) {
  link.addEventListener('click', (event) => {
    if (!navigator.share) return
    event.preventDefault()
    navigator.share({ text: link.dataset['share'] ?? '', url: link.href }).catch(() => undefined)
  })
}
