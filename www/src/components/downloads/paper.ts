/** The hills of the drawings on /pc/ and /download/. */

/** A soft ridge across `wide` units, closed at `floor`. Every seed gives another one. It goes on a little on both sides, where
 *  its picture has to let it (overflow: visible): a shadow gets pale where its paper ends. */
export function hill(wide: number, base: number, height: number, seed: number, floor: number): string {
  const y = (x: number) => base - height * (0.5 + 0.36 * Math.sin(x * 0.0052 + seed * 1.9) + 0.14 * Math.sin(x * 0.013 + seed * 2.7))
  const at = Array.from({ length: 23 }, (_, i) => ((i - 1) * wide) / 20)
  const [left, right] = [-wide / 20, (wide * 21) / 20]
  const line = at.slice(1).map((x, i) => {
    const before = at[i] ?? 0
    return `Q${before.toFixed(1)} ${y(before).toFixed(1)} ${((before + x) / 2).toFixed(1)} ${((y(before) + y(x)) / 2).toFixed(1)}`
  })
  return `M${left} ${y(left).toFixed(1)}${line.join('')}L${right} ${y(right).toFixed(1)}V${floor}H${left}Z`
}
