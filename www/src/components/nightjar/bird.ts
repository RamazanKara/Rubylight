/** The folds of Nightjar's bird, from the app's icon (client/site/assets/nightjar.svg): the whole outline first, which hides
 *  the hairlines between the others, then its faces, the two of the large wing first. The number is how light a face is. */
export const folds = [
  ['M1 3 39 24 48 16 54 18 63 25 52 24 46 41 36 45 4 61 24 39Z', 7],
  ['M1 3 39 24 25 23Z', 9],
  ['M1 3 25 23 24 39Z', 6],
  ['M25 23 46 41 24 39Z', 2],
  ['M25 23 39 24 46 41Z', 8],
  ['M24 39 46 41 36 45Z', 1],
  ['M24 39 36 45 4 61Z', 7],
  ['M4 61 24 39 25 45Z', 2],
  ['M39 24 48 16 52 24Z', 8],
  ['M48 16 54 18 52 24Z', 10],
  ['M52 24 54 18 63 25Z', 5],
  ['M39 24 52 24 46 41Z', 0],
  ['M39 24 52 24 46 30Z', 4],
] as const
