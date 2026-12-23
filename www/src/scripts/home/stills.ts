/** The stage while there is no live picture: before it has loaded, and for good where it had better not run. Each text has
 *  its still picture, and the nearest text's one stands on the stage. A picture is only loaded when its turn comes. */

import { theme } from '@/lib/theme.ts'

/** As long as in Stills.astro. */
const fade = 500

const light = () => (theme() === 'light' ? 'day' : 'night')

export class Stills {
  private readonly all: HTMLImageElement[]
  private readonly texts: { stop: string; words: HTMLElement }[]
  private readonly stage: HTMLElement
  private readonly tunnel: HTMLElement | null
  /** One picture on its way, and the steps it goes with. */
  private readonly flying: HTMLImageElement[]
  private readonly steps: HTMLElement[]
  private readonly bead: HTMLElement | null
  private readonly tall: MediaQueryList
  private readonly listen = () => this.follow()
  private now: HTMLImageElement | null
  private on = false

  constructor(root: HTMLElement, stage: HTMLElement, tall: MediaQueryList) {
    this.stage = stage
    this.tall = tall
    this.all = [...stage.querySelectorAll<HTMLImageElement>('img[data-still]')]
    this.now = this.all.find((img) => img.classList.contains('now') && img.dataset['light'] === light()) ?? null
    this.texts = [...root.querySelectorAll<HTMLElement>('[data-stop]')].map((section) => ({
      stop: section.dataset['stop'] ?? '',
      words: section.querySelector<HTMLElement>('[data-words]') ?? section,
    }))
    this.tunnel = root.querySelector('[data-tunnel]')
    this.flying = [...stage.querySelectorAll<HTMLImageElement>('[data-flying]')]
    this.steps = [...root.querySelectorAll<HTMLElement>('[data-line] [data-at]')]
    this.bead = root.querySelector('[data-bead]')
  }

  begin() {
    if (this.on) return
    this.on = true
    addEventListener('scroll', this.listen, { passive: true })
    addEventListener('resize', this.listen)
    this.follow()
  }

  /** The live picture has taken over. */
  end() {
    this.on = false
    removeEventListener('scroll', this.listen)
    removeEventListener('resize', this.listen)
  }

  follow() {
    if (!this.on) return
    // the line one reads at: the middle of the window, or of the part below the picture
    const picture = this.stage.offsetHeight
    const line = this.tall.matches ? picture + (innerHeight - picture) * 0.42 : innerHeight * 0.5
    this.stage.classList.toggle('dark', !!this.tunnel && this.tunnel.getBoundingClientRect().top < (this.tall.matches ? picture - innerHeight * 0.2 : innerHeight * 0.5))
    // the bead stands at the present: the last step above it is the one that happens
    const now = (this.bead?.getBoundingClientRect().bottom ?? 0) + 4
    const at = Number(this.steps.findLast((step) => step.getBoundingClientRect().top < now)?.dataset['at'] ?? 0)
    const flies = this.flying.findLast((img) => Number(img.dataset['flying']) <= at) ?? this.flying[0]
    for (const img of this.flying) img.classList.toggle('now', img === flies)
    let best = { stop: '0', far: Infinity }
    for (const { stop, words } of this.texts) {
      const { top, bottom } = words.getBoundingClientRect()
      const far = Math.abs((top + bottom) / 2 - line)
      if (far < best.far) best = { stop, far }
    }
    // at the top of the page the first picture is right even where the next text already shows
    this.show(scrollY < innerHeight * 0.3 ? '0' : best.stop)
  }

  private show(stop: string) {
    const next = this.all.find((img) => img.dataset['still'] === stop && img.dataset['light'] === light())
    if (!next || next === this.now) return
    this.now = next
    next.loading = 'eager'
    // whoever goes on comes to the dark part
    for (const img of this.flying) img.loading = 'eager'
    void next.decode().catch(() => undefined).then(() => {
      // where a picture didn't come, the last one stays
      if (this.now !== next || !next.naturalWidth) return
      for (const img of this.all) img.classList.toggle('next', img === next)
      next.classList.add('now')
      setTimeout(() => {
        if (this.now === next) for (const img of this.all) img.classList.toggle('now', img === next)
      }, fade)
    })
  }
}
