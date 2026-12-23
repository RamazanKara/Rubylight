/** The words of /features/ around the list itself, which is data/features.ts. */

import type { Feature, System, Where } from '@/data/features.ts'
import type { Text } from '@/data/text.ts'
import type { Lang } from '@/i18n/routes.ts'

export const words = {
  tab: { en: 'All features of Rubylight and Nightjar', de: 'Alle Funktionen von Rubylight und Nightjar' },
  description: {
    en: 'Everything Rubylight and Nightjar can do: up to 8K and HDR, surround sound, controllers, one library for your launchers, clips, co-op and play away from home.',
    de: 'Alles, was Rubylight und Nightjar können: bis zu 8K und HDR, Surround-Ton, Controller, eine Bibliothek für deine Launcher, Clips, Koop und Spielen unterwegs.',
  },
  card: {
    en: 'Nine little rooms folded from paper: a shelf with a game in it, a controller, a house in a suitcase, a PC that sits up in bed.',
    de: 'Neun kleine Zimmer aus gefaltetem Papier: ein Regal mit einem Spiel, ein Controller, ein Haus im Koffer, ein PC, der sich im Bett aufsetzt.',
  },
  title: { en: 'Everything it can do.', de: 'Alles, was es kann.' },
  lead: { en: '{n} features. Pick a room and look inside.', de: '{n} Funktionen. Such dir ein Zimmer aus und schau hinein.' },
  find: { en: 'Find a feature', de: 'Funktion suchen' },
  search: { en: 'Search', de: 'Suchen' },
  hint: { en: 'HDR, clips, Steam …', de: 'HDR, Clips, Steam …' },
  clear: { en: 'Clear the search', de: 'Suche leeren' },
  tools: { en: 'Search and filter', de: 'Suchen und filtern' },
  device: { en: 'I play', de: 'Ich spiele' },
  everywhere: { en: 'on any device', de: 'auf jedem Gerät' },
  fresh: { en: 'New in {version}', de: 'Neu in {version}' },
  count: { en: '{n} of {all} features', de: '{n} von {all} Funktionen' },
  none: { en: 'No feature matches that.', de: 'Dazu passt keine Funktion.' },
  all: { en: 'Show all', de: 'Alle zeigen' },
  allHere: { en: 'Show all {n}', de: 'Alle {n} zeigen' },
  fewer: { en: 'Show fewer', de: 'Weniger zeigen' },
  whole: { en: 'All {n} features', de: 'Alle {n} Funktionen' },
  areas: { en: 'Areas', de: 'Bereiche' },
  rooms: { en: 'Little rooms', de: 'Kleine Zimmer' },
  end: { en: 'Ready when you are.', de: 'Es kann losgehen.' },
  endLead: {
    en: 'Rubylight goes on the PC with your games, Nightjar on the device you want to play on. Both are free.',
    de: 'Rubylight kommt auf den PC mit deinen Spielen, Nightjar auf das Gerät, auf dem du spielen willst. Beide sind kostenlos.',
  },
  getPc: { en: 'Get Rubylight', de: 'Rubylight holen' },
  getNightjar: { en: 'Get Nightjar', de: 'Nightjar holen' },
  house: { en: 'Visit the paper house', de: 'Ins Papierhaus' },
} satisfies Record<string, Text>

/** Where one plays, as the filter says it. */
export const choices: Record<System | 'moonlight', Text> = {
  android: { en: 'on Android or Android TV', de: 'auf Android oder Android TV' },
  ios: { en: 'on an iPhone or iPad', de: 'auf iPhone oder iPad' },
  windows: { en: 'on another Windows PC', de: 'auf einem anderen Windows-PC' },
  mac: { en: 'on a Mac', de: 'auf einem Mac' },
  linux: { en: 'on a Steam Deck or Linux', de: 'auf Steam Deck oder Linux' },
  appletv: { en: 'on an Apple TV', de: 'auf dem Apple TV' },
  lg: { en: 'on an LG TV', de: 'auf einem LG-Fernseher' },
  browser: { en: 'in a browser', de: 'im Browser' },
  moonlight: { en: 'with Moonlight', de: 'mit Moonlight' },
}

/** The Windows a feature takes, behind where it runs. */
const windows: Record<NonNullable<Feature['pc']>, Text> = {
  windows11: { en: ', from Windows 11', de: ', von Windows 11 aus' },
  editions: { en: ', from Windows Pro, Education or Enterprise', de: ', von Windows Pro, Education oder Enterprise aus' },
}

/** The same in the tag. */
const machines: Record<NonNullable<Feature['pc']>, Text> = {
  windows11: { en: 'PC with Windows 11', de: 'PC mit Windows 11' },
  editions: { en: 'PC with Windows Pro', de: 'PC mit Windows Pro' },
}

/** Where a feature runs, in a few words. */
export function where({ on, pc }: Pick<Feature, 'on' | 'pc'>, lang: Lang): string {
  return apps(on, lang) + (pc ? windows[pc][lang] : '')
}

function apps(on: Where, lang: Lang): string {
  const say = (en: string, de: string) => (lang === 'en' ? en : de)
  if (on === 'any') return say('Rubylight, with any app', 'Rubylight, mit jeder App')
  if (on === 'apps') return say('Nightjar and Moonlight', 'Nightjar und Moonlight')
  if (on === 'nightjar') return 'Nightjar'
  const has = (...all: System[]) => all.every((name) => on.includes(name))
  const computers = has('windows', 'mac', 'linux')
  const names = [
    has('android') && 'Android',
    has('ios') && 'iPhone',
    has('ios') && 'iPad',
    computers ? say('computers', 'Computern') : has('windows') && 'Windows',
    !computers && has('mac') && 'Mac',
    !computers && has('linux') && 'Linux',
    has('appletv') && 'Apple TV',
    has('lg') && say('LG TVs', 'LG-Fernsehern'),
  ].filter((name) => name !== false)
  if (!names.length) return say('In the browser', 'Im Browser')
  const list = new Intl.ListFormat(say('en-GB', 'de'), { type: 'conjunction' }).format(names)
  return `Nightjar ${say('on', 'auf')} ${list}${has('browser') ? say(', and in the browser', ' und im Browser') : ''}`
}

/** Whether somebody who plays there has it. */
export function reaches(on: Where, place: System | 'moonlight') {
  if (on === 'any') return true
  if (on === 'apps') return place !== 'browser'
  if (place === 'moonlight') return false
  return on === 'nightjar' ? place !== 'browser' : on.includes(place)
}

/** The drawn signs of the tag that says where a feature runs. */
export const signs = ['phone', 'tv', 'computer', 'browser'] as const
export type Sign = (typeof signs)[number]

/** The same as `where`, as the tag shows it: a sign when every device of a kind has the feature, or else the names of those
 *  that do. Android TVs are among Android, so a missing Apple TV or LG TV is all that keeps the TV's sign away. */
export function tag({ on, pc }: Pick<Feature, 'on' | 'pc'>, lang: Lang): (Sign | { says: string })[] {
  const has = (place: System) => reaches(on, place)
  const kinds: [sign: Sign, needs: System[], names: Partial<Record<System, string>>][] = [
    ['phone', ['android', 'ios'], { android: 'Android', ios: 'iPhone, iPad' }],
    ['tv', ['android', 'appletv', 'lg'], { appletv: 'Apple TV', lg: 'LG TV' }],
    ['computer', ['windows', 'mac', 'linux'], { windows: 'Windows', mac: 'Mac', linux: has('windows') || has('mac') ? 'Linux' : 'Steam Deck, Linux' }],
    ['browser', ['browser'], {}],
  ]
  const parts = kinds.flatMap(([sign, needs, names]): (Sign | string)[] => (needs.every(has) ? [sign] : needs.filter(has).flatMap((place) => names[place] ?? [])))
  const shown: (Sign | { says: string })[] = []
  for (const part of parts) {
    const before = shown.at(-1)
    if (signs.some((sign) => sign === part)) shown.push(part as Sign)
    // names that follow each other are one list
    else if (typeof before === 'object') before.says += `, ${part}`
    else shown.push({ says: part })
  }
  return pc ? [...shown, { says: machines[pc][lang] }] : shown
}

/** What must not be torn apart at a line's end: the hyphen of Wi-Fi, G-Sync and 10-bit. */
export const whole = (text: string) => text.replace(/(?<![\p{L}\d-])([\p{L}\d]{1,2}-)(?=[\p{L}\d])/gu, '$1\u2060')
