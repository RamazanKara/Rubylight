/** Torn shapes for the front page's sheets, drawn once when the page is built. The coordinates go from 0 to 100, so that a
 *  shape fits any place; its line keeps its width with vector-effect. */

/** The same number for the same seed, every time the page is built. */
export const dice = (n: number) => {
  const s = Math.sin(n * 127.1) * 43758.5453
  return s - Math.floor(s)
}

/** A loop that somebody tore into paper. `by` is how far its edge wanders, `right` where it ends on that side: beyond 100 the
 *  hole goes on past its place. */
export function hole(seed: number, { by = 1.5, right = 98, steps = 13 } = {}): string {
  const [low, high] = [2, 98]
  const wide = right - low
  const corner = 3.5
  const sides: [number, number, number, number][] = [
    [low + corner, low, right - corner, low],
    [right, low + corner, right, high - corner],
    [right - corner, high, low + corner, high],
    [low, high - corner, low, low + corner],
  ]
  const points = sides.flatMap(([ax, ay, bx, by_], side) =>
    Array.from({ length: steps }, (_, i) => {
      const t = i / (steps - 1)
      // long waves with small tears on them, as in Torn.astro
      const off = by * (Math.sin(t * 7 + seed + side * 2) * 0.55 + (dice(seed * 31 + side * 17 + i) - 0.5) * 0.9)
      return [ax + (bx - ax) * t + (side % 2 ? off : 0), ay + (by_ - ay) * t + (side % 2 ? 0 : off)] as const
    }),
  )
  return `M${points.map(([x, y]) => `${Math.min(x, low + wide + by).toFixed(2)} ${y.toFixed(2)}`).join('L')}Z`
}
