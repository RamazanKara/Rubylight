/** One canvas, two places: the journey at the top of the page and the morning at its end. This moves it to where it is
 *  seen, and lets the morning come with the scrolling, and the last words with it. */

import type { Show } from '@/engine/show.ts'

/** The night ends while the last picture comes up: from and to, as shares of the window's height. It is on its way before one
 *  sees it, so nothing falls back into the dark behind the light sheet above. */
const [begin, finish] = [1.4, 0.2]

export function dawn(canvas: HTMLCanvasElement, show: Show, day: () => number) {
  const section = document.querySelector<HTMLElement>('[data-morning]')
  const hosts = [...document.querySelectorAll<HTMLElement>('[data-host]')]
  const seen = new Set<Element>()

  const follow = () => {
    const top = section ? section.getBoundingClientRect().top : Infinity
    const light = day() || Math.min(1, Math.max(0, (begin - top / innerHeight) / (begin - finish)))
    section?.style.setProperty('--light', light.toFixed(3))
    show.morning(canvas.parentElement === hosts[1] ? light : null)
  }

  const watch = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) isIntersecting ? seen.add(target) : seen.delete(target)
    const host = hosts.find((h) => seen.has(h))
    // the two are many screens apart, so nobody sees it move
    if (host && canvas.parentElement !== host) host.append(canvas)
    follow()
    show.visible = !!host
  }, { rootMargin: '20% 0px' })
  for (const host of hosts) watch.observe(host)
  addEventListener('scroll', follow, { passive: true })
  return { follow }
}
