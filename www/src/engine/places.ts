/** The stops of the home page's journey, and where each one's picture sits in the window. */

import type { Last } from './dawn.ts'
import { type Area, type View, beside } from './lens.ts'
import type { Stop } from './journey.ts'
import type { Place, Screen, StageFile } from './stage.ts'
import type { Layout } from './trip.ts'

/** The windows the moon is hung up for, height divided by width: a laptop's, and the picture at the top of a phone. */
export const usual = { wide: 900 / 1440, tall: (664 * 0.56) / 390 }

interface Plan {
  place: Place
  on: Screen[]
  work?: boolean
  pass?: boolean
  /** Beside the text on a wide window; the whole width above the text on a tall one. */
  wide: Area
  tall: Area
  moon: readonly [number, number]
  tallMoon?: readonly [number, number]
  /** Where one stands for a tall window, if what is beside the box would be cut off there. */
  tallView?: Pick<View, 'eye' | 'box'>
}

/** Indoors it is out of sight: it is drawn up on its thread on the way in and let down again on the way out. */
const up = [0.5, 1.15] as const

const house = { wide: [0.47, 0.97, 0.04, 0.9], tall: [0.1, 0.9, 0.03, 0.9] } as const

/** 0 the roof and the living room, 1 the whole house, 2 sofa, 3 bed, 5 kitchen table, 7 a friend's cabin, 8 the train.
 *  On 4 and 6 one passes the whole house again, because the game moves up to the PC and out from there. */
export const plans: Plan[] = [
  { place: 'hero', on: ['tv'], wide: [0.47, 0.97, 0.02, 0.88], tall: [0.04, 0.96, 0.02, 0.9], moon: [0.928, 0.805], tallMoon: [0.88, 0.86] },
  { place: 'house', on: ['tv'], ...house, moon: [0.905, 0.82], tallMoon: [0.84, 0.82] },
  { place: 'living', on: ['tv'], wide: [0.44, 0.97, 0.1, 0.86], tall: [0.04, 0.96, 0.1, 0.84], moon: up },
  { place: 'bed', on: ['handheld'], wide: [0.54, 0.83, 0.24, 0.66], tall: [0.12, 0.86, 0.16, 0.8], moon: up },
  { place: 'house', on: ['monitor'], pass: true, ...house, moon: [0.905, 0.82], tallMoon: [0.84, 0.82] },
  { place: 'kitchen', on: ['monitor'], work: true, wide: [0.57, 0.8, 0.26, 0.7], tall: [0.2, 0.8, 0.2, 0.8], moon: up },
  { place: 'house', on: ['monitor'], pass: true, ...house, moon: [0.905, 0.82], tallMoon: [0.84, 0.82] },
  { place: 'cabin', on: ['monitor', 'cabin'], wide: [0.58, 0.86, 0.12, 0.76], tall: [0.06, 0.8, 0.17, 0.9], moon: [0.67, 0.74], tallMoon: [0.6, 0.86], tallView: { eye: [-6.15, -65, 3.5], box: [-6.1, -4.92, 2.7, 3.9] } },
  { place: 'train', on: ['train'], wide: [0.6, 0.78, 0.1, 0.6], tall: [0.16, 0.6, 0.14, 0.62], moon: [0.65, 0.63], tallMoon: [0.36, 0.78] },
]

/** Right in front of the television, for whoever takes the wheel. */
const wheel = { eye: [0.12, 1.72, 6.74], pitch: 0, box: [-1.03, 1.27, 6.09, 7.384], depth: 3.192, front: [0, -11, 7] } as const

/** What one sees at a stop of the way. */
export const seen = (views: StageFile['views'], { place, tallView }: Plan, tall: boolean): View => ({ ...views[place], ...(tall && tallView) })

/** `aspect` is the window's height divided by its width. */
export function stops(file: StageFile, aspect: number, tall: boolean): Stop[] {
  const out: Stop[] = plans.map((plan) => {
    const { place, on, work, pass, wide, tall: high, moon, tallMoon } = plan
    const view = seen(file.views, plan, tall)
    const area = tall ? high : wide
    const hook = beside(view, area, usual[tall ? 'tall' : 'wide'], tall ? (tallMoon ?? moon) : moon, aspect)
    return { view, on, area, moon: hook, outside: place === 'house', ...(work && { work }), ...(pass && { pass }) }
  })
  out.push({ view: wheel, on: ['tv'], area: aspect < 0.7 ? [0.03, 0.97, 0.05, 0.9] : [0.01, 0.99, 0.02, 0.98] })
  return out
}

/** The house at the end of the page, beside the last words or below them. */
export const last: Record<'wide' | 'tall', Last> = {
  wide: { area: [0.47, 0.97, 0.04, 0.9], moon: [0.905, 0.82], usual: usual.wide },
  tall: { area: [0.12, 0.88, 0.02, 0.56], moon: [0.86, 0.5], usual: 664 / 390 },
}

/** Where the monitor and the handheld are while one picture is followed. */
export const trips: Record<'wide' | 'tall', Layout> = {
  wide: { monitor: [0.715, 0.54, 0.4], handheld: [0.715, 0.52, 0.29], ring: [0.205, 0.15], last: { monitor: [0.62, 0.64, 0.25], handheld: [0.84, 0.36, 0.165] } },
  tall: { monitor: [0.5, 0.6, 0.66], handheld: [0.5, 0.58, 0.54], ring: [0.36, 0.25], last: { monitor: [0.34, 0.72, 0.46], handheld: [0.68, 0.36, 0.32] } },
}
