/** Where the game's view points. The page wants the middle of the road beside its words; a narrow picture also has to keep the
 *  car in it, which would be half gone in the outer lanes. */

import { heading } from '../../engine/drive.ts'

/** From the camera to the car and to its back, and half as wide as the car with its mirrors, in metres (engine/game.ts). */
const [middle, back, half] = [5.6, 5.2, 1.05] as const

/** Where the car is in the picture, from -1 to 1, with straight ahead in the middle. The camera follows it across the road a
 *  little later (`camera`) and looks ahead into the bend. `reach` is how far the picture reaches to the side at a distance of 1. */
export const place = (car: { s: number; x: number }, camera: number, reach: number) =>
  Math.tan(Math.atan2(car.x - camera, middle) - heading(car.s + 7) + heading(car.s - 3)) / reach

/** How far the middle of the car may be from the middle of the picture, so that all of it is seen. */
export const room = (reach: number) => Math.max(0, 0.93 - half / back / reach)

/** As far as one likes in the middle, slower and slower towards the edge, and never past it. */
function held(at: number, edge: number): number {
  const free = edge * 0.6
  const over = Math.abs(at) - free
  return over <= 0 ? at : Math.sign(at) * (free + (edge - free) * Math.tanh(over / (edge - free || 1)))
}

/** Where straight ahead has to be, from -1 to 1, so that all of the car is in the picture: at `shift` if that will do. */
export function aim(car: { s: number; x: number }, camera: number, reach: number, shift: number): number {
  const at = place(car, camera, reach) + shift
  return shift + (held(at, room(reach)) - at)
}
