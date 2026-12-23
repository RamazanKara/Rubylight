/** The blind test: one of two ways to drive answers late, and the visitor says which. The delay gets smaller until it can
 *  no longer be told. The first two are a warm-up; from the third on a delay must be found twice in a row, because one
 *  answer in two is right by chance. One mistake is forgiven in the whole test. */

export const levels = [160, 110, 75, 50, 33, 17] as const
export type Side = 'a' | 'b'

export class Blind {
  /** The side that answers late in this round. */
  late: Side = 'a'
  /** How many questions have been answered. */
  answers = 0
  done = false
  private at = 0
  private found = 0
  private forgiven = false
  private readonly chance: () => number

  constructor(chance: () => number = Math.random) {
    this.chance = chance
    this.deal()
  }

  private deal() {
    this.late = this.chance() < 0.5 ? 'a' : 'b'
  }

  /** Milliseconds added to one of the two now. */
  get level(): number {
    return levels[this.at] ?? 0
  }

  /** True when this delay was found once and has to be found again. */
  get half(): boolean {
    return this.found > 0
  }

  /** Takes an answer and says whether it was right. */
  answer(side: Side): boolean {
    if (this.done) return false
    this.answers++
    const right = side === this.late
    if (right) {
      this.found++
      if (this.found >= (this.at < 2 ? 1 : 2)) {
        this.found = 0
        this.at++
        this.done = this.at === levels.length
      }
    } else if (this.forgiven) this.done = true
    else {
      this.forgiven = true
      this.found = 0
    }
    if (!this.done) this.deal()
    return right
  }

  /** The smallest delay that was found, and the one that wasn't any more; null when there is none. */
  get result(): { felt: number | null; missed: number | null } {
    return { felt: levels[this.at - 1] ?? null, missed: levels[this.at] ?? null }
  }
}

/** What the page says to a result, the line below it, and what a friend gets to read (components/play/text.ts). */
export function told({ felt, missed }: Blind['result'], words: Record<string, string>): { found: string; limit: string; message: string } {
  const fill = (key: string) => (words[key] ?? '').replace('{felt}', String(felt)).replace('{missed}', String(missed))
  if (felt === null) return { found: fill('none'), limit: '', message: fill('messageNone') }
  return { found: fill('result'), limit: fill(missed === null ? 'all' : 'limit'), message: fill('message') }
}
