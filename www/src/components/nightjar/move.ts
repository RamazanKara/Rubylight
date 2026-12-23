/** Moves the game between the two rooms of Move.astro, as "Continue here" does between two devices: Nightjar's bird unfolds
 *  from the one screen, flies over and folds itself into the other. The pictures wait for it by themselves, for as many
 *  milliseconds as --flight says. */

type Place = 'tv' | 'handheld'
/** The middle of the screen in each room, as a share of what shows of the room's picture. */
const screens: Record<Place, readonly [x: number, y: number]> = { tv: [0.55, 0.51], handheld: [0.49, 0.575] }
const calm = matchMedia('(prefers-reduced-motion: reduce)')

/** How long it unfolds, flies, and folds itself up again. */
const [out, flying, away] = [420, 900, 300]

/** The bird's own way: from one point to the other in a bow over the gap, a little larger in the middle, because there it's
 *  nearer to the one who looks. It tips into the direction it flies in. */
function fly(bird: SVGElement, from: DOMPoint, to: DOMPoint, sizes: readonly [number, number]): Animation[] {
  const side = bird.getBoundingClientRect().width || 200
  const left = to.x < from.x
  const steep = Math.abs(to.y - from.y) > Math.abs(to.x - from.x)
  const top = new DOMPoint((from.x + to.x) / 2 + (steep ? side * 0.9 : 0), Math.min(from.y, to.y) - (steep ? -Math.abs(to.y - from.y) * 0.42 : side * 0.75))
  const at = (t: number) => {
    const s = 1 - t
    return [s * s * from.x + 2 * s * t * top.x + t * t * to.x, s * s * from.y + 2 * s * t * top.y + t * t * to.y] as const
  }
  const frames: Keyframe[] = Array.from({ length: 25 }, (_, i) => {
    const t = i / 24
    const [x, y] = at(t)
    const [ahead, below] = at(Math.min(1, t + 0.02))
    const tip = Math.atan2(below - y, Math.abs(ahead - x) + side * 0.004) * (180 / Math.PI)
    const size = (sizes[0] * (1 - t) + sizes[1] * t) * (1 + 0.28 * Math.sin(Math.PI * t))
    // seen from the left it is mirrored, and so is how it tips
    return { transform: `translate(${x - side / 2}px, ${y - side / 2}px) scale(${left ? -size : size}, ${size}) rotate(${(t === 1 ? 0 : tip * 0.6).toFixed(1)}deg)` }
  })
  const way = bird.animate(frames, { delay: out, duration: flying, easing: 'cubic-bezier(0.45, 0, 0.35, 1)', fill: 'both' })
  const [whole, ...faces] = bird.querySelectorAll('path')
  const all = [way]
  // the outline is only there while the bird is whole
  if (whole)
    all.push(
      whole.animate(
        [
          { opacity: 0 },
          { opacity: 0, offset: out / (out + flying + away) },
          { opacity: 1, offset: (out + 40) / (out + flying + away) },
          { opacity: 1, offset: (out + flying) / (out + flying + away) },
          { opacity: 0, offset: (out + flying + 20) / (out + flying + away) },
          { opacity: 0 },
        ],
        { duration: out + flying + away, fill: 'both' },
      ),
    )
  faces.forEach((face, i) => {
    // every face turns out from the crease it hangs on, one after the other, and back the same way
    const crease = i < 2 ? '39px 24px' : i < 7 ? '24px 39px' : '39px 24px'
    const flat = { transform: `rotate(${i % 2 ? -70 : 70}deg) scale(0, 0.2)`, transformOrigin: crease }
    const open = { transform: 'none', transformOrigin: crease }
    all.push(face.animate([flat, open], { duration: out * 0.6, delay: (i / faces.length) * out * 0.4, easing: 'cubic-bezier(0.2, 0, 0.1, 1.15)', fill: 'backwards' }))
    all.push(
      face.animate([open, flat], {
        duration: away * 0.6,
        delay: out + flying + (1 - i / faces.length) * away * 0.4,
        easing: 'cubic-bezier(0.5, 0, 1, 1)',
        fill: 'forwards',
      }),
    )
    // two strokes of the wings on the way
    if (i < 2 || i === 5 || i === 6) {
      const wing = i < 2 ? 1 : -1
      const up = { transform: `rotate(${10 * wing}deg) scaleY(0.72)`, transformOrigin: i < 2 ? '39px 24px' : '36px 45px' }
      const down = { transform: `rotate(${-7 * wing}deg) scaleY(1.08)`, transformOrigin: i < 2 ? '39px 24px' : '36px 45px' }
      const rest = { ...down, transform: 'none' }
      all.push(face.animate([rest, up, down, up, down, rest], { duration: flying, delay: out, easing: 'ease-in-out' }))
    }
  })
  return all
}

for (const rooms of document.querySelectorAll<HTMLElement>('[data-move]')) {
  const bird = rooms.querySelector<SVGElement>('[data-bird]')
  const buttons = [...rooms.querySelectorAll<HTMLButtonElement>('[data-take]')]
  const place = (name: Place) => {
    const [box, room] = [rooms.getBoundingClientRect(), rooms.querySelector(`.${name}`)?.getBoundingClientRect() ?? new DOMRect()]
    const [x, y] = screens[name]
    return new DOMPoint(room.x - box.x + room.width * x, room.y - box.y + room.height * y)
  }
  let now: Animation[] = []

  const show = (name: Place) => {
    rooms.dataset['at'] = name
    for (const button of buttons) button.hidden = button.dataset['take'] === name
  }
  show('tv')

  const go = (name: Place) => {
    for (const one of now) one.cancel()
    now = []
    if (bird && !calm.matches) {
      rooms.style.setProperty('--flight', String(out + flying + away * 0.5))
      bird.style.visibility = 'visible'
      const mine = fly(bird, place(name === 'tv' ? 'handheld' : 'tv'), place(name), name === 'tv' ? [0.62, 1] : [1, 0.62])
      now = mine
      void Promise.all(mine.map((one) => one.finished)).then(
        () => {
          if (now !== mine) return
          bird.style.visibility = 'hidden'
          for (const one of mine) one.cancel()
        },
        () => {}, // called back before it was there
      )
    } else rooms.style.removeProperty('--flight')
    show(name)
  }

  rooms.addEventListener('click', (event) => {
    const button = (event.target as Element).closest<HTMLElement>('[data-take]')
    if (!button) return
    go(button.dataset['take'] === 'tv' ? 'tv' : 'handheld')
    // The button that was pressed is gone now: the other one takes over the keyboard's place, in view. After a mouse or a
    // finger the page stays where the game has just arrived.
    rooms.querySelector<HTMLButtonElement>('button:not([hidden])')?.focus({ preventScroll: event.detail > 0 })
  })
}
