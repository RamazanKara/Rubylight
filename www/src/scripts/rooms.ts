/** Shows the room of the paper house that belongs to a screen (components/works/Rooms.astro), by night or by day like the
 *  page around it. The next picture takes over once it is there, so there is never an empty frame. */

import { onTheme, theme } from '../lib/theme.ts'

export function rooms(box: HTMLElement): (room: string) => void {
  const stills = [...box.querySelectorAll<HTMLImageElement>('img[data-screen]')]
  let room = ''
  async function light() {
    const mine = room
    const next = stills.filter((still) => still.dataset['screen'] === mine)
    if (!next.length || next.every((still) => !still.hidden)) return
    const seen = next.find((still) => still.classList.contains(theme() === 'dark' ? 'by-night' : 'by-day'))
    if (seen) seen.loading = 'eager'
    await seen?.decode().catch(() => undefined)
    if (mine !== room) return
    box.dataset['moved'] = ''
    for (const still of stills) still.hidden = !next.includes(still)
  }
  onTheme(() => void light())
  return (name) => {
    room = name
    void light()
  }
}
