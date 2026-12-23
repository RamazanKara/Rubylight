/** A press on a little room opens it large (Room.astro): it comes closer, its film runs, and one can go on from room to room.
 *  The address follows, so a room can be sent to somebody. Without this script the link in the room leads to the list of
 *  features. */

import { light, still } from '../box.ts'
import { grow, shrink } from '../look/grow.ts'

const dialog = document.querySelector<HTMLDialogElement>('dialog[data-room]')
const places = [...document.querySelectorAll<HTMLElement>('[data-room-of]')]
if (dialog && places.length) prepare(dialog)

function prepare(dialog: HTMLDialogElement) {
  const find = <Kind extends HTMLElement>(what: string) => dialog.querySelector<Kind>(`[data-${what}]`) as Kind
  const [card, film, name, where, about] = [find('card'), find<HTMLButtonElement>('film'), find('name'), find('where'), find('about')]
  const ways = [...dialog.querySelectorAll<HTMLButtonElement>('[data-step]')]
  let now: HTMLElement | undefined

  /** The wall's rooms, in their order; before the first one comes the last. */
  const beside = (place: HTMLElement, step: number) => {
    const row = [...(place.parentElement?.children ?? [])] as HTMLElement[]
    return row[(row.indexOf(place) + step + row.length) % row.length]
  }
  /** Where its little room is on the screen. */
  const at = (place: HTMLElement) => {
    const small = place.querySelector('[data-box]')
    return small ? { at: small.getBoundingClientRect() } : undefined
  }
  const called = (place?: HTMLElement) => place?.querySelector('h3')?.textContent ?? ''

  const play = () => {
    const box = film.querySelector<HTMLElement>('[data-box]')
    if (box) void light(box)
  }

  function fill(place: HTMLElement) {
    now = place
    const more = place.querySelector<HTMLElement>('[data-more]')
    const box = place.querySelector('[data-box]')?.cloneNode(true) as HTMLElement | undefined
    if (!more || !box) return
    box.classList.add('near', 'lit')
    name.textContent = called(place)
    where.textContent = more.dataset['where'] ?? ''
    about.replaceChildren(...(more.cloneNode(true) as HTMLElement).children)
    film.replaceChildren(box)
    for (const way of ways) (way.querySelector('[data-neighbor]') as HTMLElement).textContent = called(beside(place, Number(way.dataset['step'])))
    if (place.id) history.replaceState(history.state, '', `#${place.id}`)
  }

  function open(place: HTMLElement, from = true) {
    fill(place)
    dialog.showModal()
    card.scrollTop = 0
    name.focus({ preventScroll: true })
    const small = at(place)
    if (from && small) grow(small, film)
    setTimeout(play, from && !still() ? 340 : 0)
  }

  function step(by: number) {
    const next = now && beside(now, by)
    if (!next) return
    fill(next)
    card.scrollTop = 0
    if (!still()) about.parentElement?.animate({ opacity: [0, 1], translate: [`${by * 14}px`, '0px'] }, { duration: 260, easing: 'ease-out' })
    play()
  }

  async function close() {
    history.replaceState(history.state, '', location.pathname + location.search)
    // back to the room one has walked to
    now?.scrollIntoView({ block: 'nearest', inline: 'center', behavior: 'instant' })
    await shrink(dialog, now && at(now), film)
    now?.querySelector('a')?.focus({ preventScroll: true })
  }

  for (const place of places) {
    place.addEventListener('click', (event) => {
      const link = (event.target as Element).closest('a')
      if (!link || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
      event.preventDefault()
      open(place)
    })
  }
  for (const way of ways) way.addEventListener('click', () => step(Number(way.dataset['step'])))
  film.addEventListener('click', play)
  find('shut').addEventListener('click', () => void close())
  dialog.addEventListener('click', ({ target }) => target === dialog && void close())
  dialog.addEventListener('cancel', (event) => {
    event.preventDefault()
    void close()
  })
  dialog.addEventListener('keydown', ({ key }) => {
    if (key === 'ArrowRight' || key === 'ArrowLeft') step(key === 'ArrowRight' ? 1 : -1)
  })
  // the page behind it stays where it is
  dialog.addEventListener(
    'wheel',
    (event) => {
      if (card.scrollHeight <= card.clientHeight || event.target === dialog) event.preventDefault()
    },
    { passive: false },
  )
  // a finger that wipes across goes on to the next one
  let from: { x: number; y: number } | undefined
  card.addEventListener('touchstart', ({ touches }) => (from = touches.length === 1 && touches[0] ? { x: touches[0].clientX, y: touches[0].clientY } : undefined), {
    passive: true,
  })
  card.addEventListener('touchend', ({ changedTouches }) => {
    const [to] = changedTouches
    if (!from || !to) return
    const [x, y] = [to.clientX - from.x, to.clientY - from.y]
    if (Math.abs(x) > 56 && Math.abs(x) > 2 * Math.abs(y)) step(x < 0 ? 1 : -1)
  })

  const wanted = () => places.find((place) => `#${place.id}` === location.hash)
  const first = wanted()
  if (first) open(first, false)
  addEventListener('hashchange', () => {
    const place = wanted()
    if (place && !dialog.open) open(place, false)
  })
}
