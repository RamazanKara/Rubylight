/** The way to play on the device somebody reads this on: one button, and what comes after it. /nightjar/, /pc/ and
 *  /download/ all take it from here, so nobody gets two answers. The words are in download-text.ts. */

import type { FileKey } from '@/data/releases.ts'
import { links } from '../../data/links.ts'
import { type Lang, to } from '../../i18n/routes.ts'
import { downloader, flatpak, type HereKind } from './download-text.ts'

/** Everything <html data-visitor> can say (Visitor.astro). */
export const visitors = [
  'windows',
  'windows-arm',
  'mac',
  'linux',
  'steam-deck',
  'chromebook',
  'android',
  'iphone',
  'ipad',
  'androidtv',
  'firetv',
  'lgtv',
  'samsungtv',
  'unknown',
] as const
export type Visitor = (typeof visitors)[number]

/** Those with an App Store of their own, those who hold or watch what they play on, those at a computer Rubylight doesn't go
 *  on, and those who may sit at the PC with the games. Everybody is in one of the last three. */
export const apple: Visitor[] = ['iphone', 'ipad']
export const hands: Visitor[] = ['android', ...apple, 'androidtv', 'firetv', 'lgtv', 'samsungtv']
export const others: Visitor[] = ['mac', 'linux', 'steam-deck', 'chromebook', 'windows-arm']
export const pcs: Visitor[] = visitors.filter((one) => ![...hands, ...others].includes(one))

export interface Here {
  words: HereKind
  who: Visitor[]
  /** The button loads this file, … */
  file?: FileKey
  /** … or leads to the App Store. Everything else has a line to copy, a code to type, or its place in the list. */
  store?: true
  line?: string
  code?: string
  /** Where the long version is: a device of the list on /nightjar/, or a page. */
  more: (lang: Lang) => string
}

const list = (id: string) => (lang: Lang) => to('nightjar', lang, id)

export const appStore: Record<Lang, string> = {
  en: 'https://apps.apple.com/us/app/moonlight-game-streaming/id1000551566',
  de: 'https://apps.apple.com/de/app/moonlight-game-streaming/id1000551566',
}

export const heres: Here[] = [
  { words: 'android', who: ['android'], file: 'android', more: () => links.play },
  { words: 'iphone', who: ['iphone', 'ipad'], store: true, more: list('iphone') },
  { words: 'mac', who: ['mac'], file: 'mac', more: list('mac') },
  { words: 'windows', who: ['windows'], file: 'windows', more: (lang) => to('pc', lang) },
  { words: 'windows', who: ['windows-arm'], file: 'windowsArm', more: (lang) => to('pc', lang) },
  { words: 'linux', who: ['linux'], line: flatpak, more: list('linux') },
  { words: 'deck', who: ['steam-deck'], line: flatpak, more: list('steam-deck') },
  { words: 'tv', who: ['androidtv'], code: downloader, more: list('android-tv') },
  { words: 'tv', who: ['firetv'], code: downloader, more: list('fire-tv') },
  { words: 'lg', who: ['lgtv'], more: list('lg') },
  { words: 'samsung', who: ['samsungtv'], more: (lang) => to('works', lang, 'samsung') },
  { words: 'any', who: ['chromebook', 'unknown'], more: list('get') },
]
