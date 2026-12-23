/** Keeps the reader's place when the window's width changes: turning a phone moves everything that stands above. */
export function stay() {
  let width = innerWidth
  /** What one reads, and how far down the window it is, from 0 to 1. */
  let here: { part: Element; down: number } | undefined
  let later = 0

  const look = () => {
    const part = document.elementFromPoint(innerWidth / 2, innerHeight * 0.3)?.closest('main :is(h1, h2, h3, p, li, pre, tr, summary, img)')
    here = part ? { part, down: part.getBoundingClientRect().top / innerHeight } : undefined
  }
  const soon = () => {
    clearTimeout(later)
    later = window.setTimeout(look, 120)
  }
  addEventListener('scroll', soon, { passive: true })
  addEventListener('resize', () => {
    if (innerWidth === width) return
    width = innerWidth
    clearTimeout(later)
    const was = scrollY > innerHeight / 2 ? here : undefined
    if (was) requestAnimationFrame(() => scrollBy({ top: was.part.getBoundingClientRect().top - was.down * innerHeight, behavior: 'instant' }))
    soon()
  })
}
