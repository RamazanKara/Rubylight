/** Shows one picture as large as the window (Look.astro): a press on a picture in a link with `data-print` is enough. It
 *  comes out of its place and goes back there. Without this script the link leads to the picture. */

import { grow, type Place, shrink } from './grow.ts'
import { zoom } from './zoom.ts'

const dialog = document.querySelector<HTMLDialogElement>('[data-look]')
const place = dialog?.querySelector<HTMLElement>('[data-place-for]')
const whole = dialog?.querySelector<HTMLImageElement>('[data-whole]')
if (dialog && place && whole) prepare(dialog, place, whole)

/** Where the whole picture lies whose frame may show only a part of it (home/Apps.astro on a phone). */
function spread(frame: Element, picture: HTMLImageElement): Place {
  const [seen, own] = [frame.getBoundingClientRect(), picture.getBoundingClientRect()]
  const ratio = Number(picture.getAttribute('width')) / Number(picture.getAttribute('height'))
  const width = Math.max(own.width, own.height * ratio)
  const height = width / ratio
  const [x = 50, y = 50] = getComputedStyle(picture).objectPosition.split(' ').map(parseFloat)
  const left = own.left + ((own.width - width) * x) / 100
  const top = own.top + ((own.height - height) * y) / 100
  const part = (length: number, of: number) => Math.max(0, (length / of) * 100)
  return {
    at: { left, top, width, height },
    cut: [part(seen.top - top, height), part(left + width - seen.right, width), part(top + height - seen.bottom, height), part(seen.left - left, width)],
  }
}

function prepare(dialog: HTMLDialogElement, place: HTMLElement, whole: HTMLImageElement) {
  const { reset } = zoom(place, whole.parentElement as HTMLElement)
  let from = (): Place | undefined => undefined

  document.addEventListener('click', (event) => {
    const print = (event.target as Element).closest<HTMLAnchorElement>('a[data-print]')
    const small = print?.querySelector('img')
    // a press that means something else was prevented on its way here (the pile in home/Apps.astro)
    if (!print || !small || event.defaultPrevented || event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
    event.preventDefault()
    from = () => spread(print, small)
    const [width, height] = [Number(small.getAttribute('width')), Number(small.getAttribute('height'))]
    Object.assign(whole, { width, height, alt: small.alt })
    place.style.setProperty('--ratio', String(width / height))
    place.classList.toggle('wide', width > height)
    // what is there already is shown until the sharp one has arrived
    whole.style.backgroundImage = `url("${small.currentSrc}")`
    whole.src = print.href
    dialog.showModal()
    grow(from() as Place, whole)
  })

  const leave = () => {
    reset()
    void shrink(dialog, from(), whole)
  }
  dialog.addEventListener('cancel', (event) => {
    event.preventDefault()
    leave()
  })
  // beside the picture a press closes, and on it a mouse does the same; fingers may want to bring it nearer
  dialog.addEventListener('click', ({ target }) => {
    const button = (target as Element).closest('button')
    if (button || target === dialog || (matchMedia('(hover: hover)').matches && place.contains(target as Node))) leave()
  })
}
