/** Two fingers make a picture larger, one finger moves it, and two quick taps go in and out again. */

const most = 5

export function zoom(place: HTMLElement, picture: HTMLElement) {
  let [scale, x, y] = [1, 0, 0]
  const fingers = new Map<number, { x: number; y: number }>()
  let last = { time: 0, x: 0, y: 0 }
  let moved = false

  const show = (soft = false) => {
    // the picture never leaves its place
    const [wide, high] = [place.clientWidth * (scale - 1) * 0.5, place.clientHeight * (scale - 1) * 0.5]
    x = Math.min(wide, Math.max(-wide, x))
    y = Math.min(high, Math.max(-high, y))
    picture.style.transition = soft ? 'transform 0.26s cubic-bezier(0.2, 0.8, 0.2, 1)' : 'none'
    picture.style.transform = scale === 1 ? '' : `translate(${x}px, ${y}px) scale(${scale})`
    place.classList.toggle('near', scale > 1)
  }
  /** Changes the size so that the point under the finger stays there. */
  const to = (next: number, at: { x: number; y: number }, soft = false) => {
    const { left, top, width, height } = place.getBoundingClientRect()
    const size = Math.min(most, Math.max(1, next))
    const [px, py] = [at.x - left - width / 2, at.y - top - height / 2]
    x = px - ((px - x) * size) / scale
    y = py - ((py - y) * size) / scale
    scale = size
    show(soft)
  }
  const middle = () => {
    const [a, b] = [...fingers.values()]
    return a && b ? { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, far: Math.hypot(a.x - b.x, a.y - b.y) } : undefined
  }

  place.addEventListener('pointerdown', (event) => {
    place.setPointerCapture(event.pointerId)
    fingers.set(event.pointerId, { x: event.clientX, y: event.clientY })
    if (fingers.size === 1) moved = false
  })
  place.addEventListener('pointermove', (event) => {
    const was = fingers.get(event.pointerId)
    if (!was) return
    const before = middle()
    fingers.set(event.pointerId, { x: event.clientX, y: event.clientY })
    const now = middle()
    if (before && now) {
      x += now.x - before.x
      y += now.y - before.y
      to((scale * now.far) / before.far, now)
      moved = true
    } else if (scale > 1) {
      x += event.clientX - was.x
      y += event.clientY - was.y
      show()
      moved ||= Math.hypot(event.clientX - was.x, event.clientY - was.y) > 3
    }
  })
  const lift = (event: PointerEvent) => {
    if (!fingers.delete(event.pointerId) || fingers.size || moved || event.type === 'pointercancel') return
    const quick = event.timeStamp - last.time < 320 && Math.hypot(event.clientX - last.x, event.clientY - last.y) < 30
    last = quick ? { time: 0, x: 0, y: 0 } : { time: event.timeStamp, x: event.clientX, y: event.clientY }
    if (quick) to(scale > 1 ? 1 : 2.4, { x: event.clientX, y: event.clientY }, true)
  }
  place.addEventListener('pointerup', lift)
  place.addEventListener('pointercancel', lift)
  // a trackpad's two fingers arrive as a wheel with Ctrl
  place.addEventListener(
    'wheel',
    (event) => {
      if (!event.ctrlKey) return
      event.preventDefault()
      to(scale * Math.exp(-event.deltaY / 120), { x: event.clientX, y: event.clientY })
    },
    { passive: false },
  )

  return {
    /** The whole picture again. */
    reset() {
      ;[scale, x, y] = [1, 0, 0]
      fingers.clear()
      show()
    },
  }
}
