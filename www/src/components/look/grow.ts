/** Something small is pressed and comes up large, in a <dialog>: it grows out of its place and goes back there. Used for the
 *  pictures of the apps and for the little rooms. */

import { still } from '../box.ts'

/** Where something small lies, and how much of it is cut off there on each side, in percent. */
export interface Place {
  at: { left: number; top: number; width: number; height: number }
  cut?: [top: number, right: number, bottom: number, left: number]
}

const whole = 'inset(0% 0% 0% 0%)'

/** How the large one has to lie to cover the small one. One that lies on its side turns on the way. */
function onto({ at, cut }: Place, large: HTMLElement) {
  const now = large.getBoundingClientRect()
  if (!at.width || !now.width || at.top + at.height < 0 || at.top > innerHeight) return undefined
  const turned = getComputedStyle(large).rotate === '90deg'
  const [width, height] = turned ? [now.height, now.width] : [now.width, now.height]
  const x = at.left + at.width / 2 - now.left - now.width / 2
  const y = at.top + at.height / 2 - now.top - now.height / 2
  return {
    transform: `rotate(${turned ? -90 : 0}deg) translate(${x}px, ${y}px) scale(${at.width / width}, ${at.height / height})`,
    clipPath: cut ? `inset(${cut.map((part) => `${part}%`).join(' ')})` : whole,
  }
}

/** `large` comes out of its small place. */
export function grow(small: Place, large: HTMLElement) {
  const from = still() ? undefined : onto(small, large)
  if (from) large.animate([from, { transform: 'none', clipPath: whole }], { duration: 420, easing: 'cubic-bezier(0.2, 0.8, 0.2, 1)' })
}

/** Closes the dialog; `large` goes back to its small place, if that is still in view. */
export async function shrink(dialog: HTMLDialogElement, small: Place | undefined, large: HTMLElement) {
  const to = small && !still() ? onto(small, large) : undefined
  dialog.classList.add('leaving')
  if (to) await large.animate([{ transform: 'none', clipPath: whole }, to], { duration: 260, easing: 'cubic-bezier(0.4, 0, 0.6, 1)' }).finished.catch(() => undefined)
  dialog.classList.remove('leaving')
  dialog.close()
}
