/** Fills the window on /nightjar/ with what this browser says about its screen (Screen.astro). Nothing leaves the page. */

import { visitor } from '@/lib/visitor.ts'
import { androidStartKbps, pixels, refreshRate, startKbps } from './screen.ts'

/** Milliseconds between the pictures this browser draws. */
function gaps(count: number): Promise<number[]> {
  return new Promise((done) => {
    const found: number[] = []
    let before = 0
    const next = (now: number) => {
      if (before) found.push(now - before)
      before = now
      if (found.length < count) requestAnimationFrame(next)
      else done(found)
    }
    requestAnimationFrame(next)
  })
}

function measure(box: HTMLElement) {
  const part = (name: string) => box.querySelector<HTMLElement>(`[data-${name}]`)
  const [long, short] = pixels(screen.width, screen.height, devicePixelRatio)
  const upright = matchMedia('(orientation: portrait)').matches && screen.width < screen.height
  // Whoever plays on a phone turns it, so it lies on its side here, too.
  const phone = upright && screen.width < 600
  const ratio = upright && !phone ? short / long : long / short
  const view = part('view')
  view?.style.setProperty('--ratio', String(ratio))
  view?.classList.toggle('long', ratio > 2 && !phone)
  view?.classList.toggle('tall', ratio < 1)

  const size = part('size')
  if (size) size.textContent = `${long} × ${short}`
  const range = part('range')
  if (range) range.textContent = (matchMedia('(dynamic-range: high)').matches ? range.dataset['high'] : range.dataset['standard']) ?? ''

  const hertz = part('hertz')
  const bitrate = part('bitrate')
  const start = visitor().startsWith('android') || visitor() === 'firetv' ? androidStartKbps : startKbps
  const say = (rate: number) => {
    if (hertz) hertz.textContent = `${rate} Hz`
    if (bitrate) bitrate.textContent = (box.dataset['start'] ?? '').replace('{mbps}', String(Math.max(1, Math.round(start(long, short, rate) / 1000))))
  }
  say(60) // unseen, to keep the room until the real one is counted

  // Counting starts shortly before it comes into view: a browser draws at full speed only then.
  const seen = new IntersectionObserver(
    (entries) => {
      if (!entries.some((entry) => entry.isIntersecting)) return
      seen.disconnect()
      void gaps(48).then((found) => {
        const rate = refreshRate(found)
        if (rate) say(rate)
        box.classList.add(rate ? 'known' : 'busy') // too busy to count: the examples stay
      })
    },
    { rootMargin: '30%' },
  )
  seen.observe(box)
}

for (const box of document.querySelectorAll<HTMLElement>('[data-screen]')) measure(box)
