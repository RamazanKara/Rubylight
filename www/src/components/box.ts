/** Fetches the films of the little rooms, and lets them run (Box.astro). */

const calm = matchMedia('(prefers-reduced-motion: reduce)')
/** Nothing moves on this computer, or somebody has paused the page. */
export const still = () => calm.matches || document.documentElement.classList.contains('held')

const seen = (images: Iterable<HTMLImageElement>) => [...images].find((image) => image.offsetWidth > 0)
const runs = new WeakMap<HTMLElement, number>()

/** The films are the heaviest part of a page. It opens with those one sees; from the first movement on, each is fetched when
 *  one comes near its room (`near`). */
export function fetchFilms(boxes: readonly HTMLElement[]) {
  const fetch = (some: readonly HTMLElement[], margin: string) => {
    const watch = new IntersectionObserver(
      (seen) => {
        for (const { isIntersecting, target } of seen) {
          if (!isIntersecting) continue
          watch.unobserve(target)
          target.classList.add('near')
        }
      },
      // the second one counts in a row one swipes through
      { rootMargin: margin, scrollMargin: margin } as IntersectionObserverInit,
    )
    for (const box of some) watch.observe(box)
  }
  // where several films lie in one room, only one is visible
  fetch(
    boxes.filter((box) => getComputedStyle(box).visibility === 'visible'),
    '0px',
  )
  const moves = ['scroll', 'pointermove', 'touchstart', 'keydown'] as const
  const go = () => {
    for (const move of moves) removeEventListener(move, go)
    fetch(boxes, '100% 60%')
  }
  for (const move of moves) addEventListener(move, go, { passive: true })
}

/** From the dark: the light goes on, and the thing in it moves. Once it rests, its sharp picture takes over. */
export async function light(box: HTMLElement) {
  box.classList.add('near')
  const run = (runs.get(box) ?? 0) + 1
  runs.set(box, run)
  await seen(box.querySelectorAll('img'))
    ?.decode()
    .catch(() => undefined)
  box.classList.remove('lit', 'rested')
  // the dark picture has to be there once, or nothing would seem to happen
  requestAnimationFrame(() => requestAnimationFrame(() => box.classList.add('lit')))
  await new Promise((done) => setTimeout(done, still() ? 0 : box.classList.contains('rests') ? 3450 : 1000))
  await seen(box.querySelectorAll<HTMLImageElement>('.sharp'))
    ?.decode()
    .catch(() => undefined)
  if (runs.get(box) === run) box.classList.add('rested')
}
