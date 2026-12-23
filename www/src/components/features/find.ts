/** What the search on /features/ understands. */

/** Small letters without accents and signs, so that "hören" is found by "horen", and "Wi-Fi" by "wifi". */
export const plain = (text: string) =>
  text
    .toLowerCase()
    .normalize('NFD')
    .replace(/[^\p{L}\p{N}\s]/gu, '')

/** Other words for the same thing: each finds what the others find. */
const same = [
  ['gamepad', 'controller'],
  ['rumble', 'vibration', 'vibrat', 'vibrier'],
  ['recording', 'aufnahme', 'clip'],
  ['clipboard', 'zwischenablage', 'copy', 'kopier'],
  ['invite', 'einladen', 'friend', 'freund'],
  ['koop', 'coop'],
  ['splitscreen', 'split screen', 'geteilter bildschirm'],
  ['zuhause', 'zu hause'],
  ['aufwecken', 'wecken', 'weck'],
  ['wifi', 'wlan'],
  ['pip', 'pictureinpicture', 'bildimbild', 'in a corner', 'in der ecke'],
]

/** Whether a text answers what somebody typed: it has every word of it, or another word for the same thing. The text has to
 *  be plain already. */
export function asks(typed: string): (text: string) => boolean {
  const wanted = plain(typed)
    .split(/\s+/)
    .filter(Boolean)
    .map((word) => [word, ...same.filter((group) => group.includes(word)).flat()])
  return (text) => wanted.every((words) => words.some((word) => text.includes(word)))
}
