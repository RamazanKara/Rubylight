/** The product pages say what one gets and what to do for it. What stands in the way of something belongs into the claim
 *  itself ("On Windows 11, ..."), or into the guide it leads to: no page here may turn into a list of conditions. */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import * as download from '../src/components/downloads/download-text.ts'
import * as pc from '../src/components/downloads/pc-text.ts'
import * as room from '../src/components/features/room-text.ts'
import * as list from '../src/components/features/text.ts'
import * as later from '../src/components/home/later.ts'
import * as home from '../src/components/home/text.ts'
import * as platforms from '../src/components/nightjar/platforms.ts'
import * as nightjar from '../src/components/nightjar/text.ts'
import * as play from '../src/components/play/text.ts'
import * as words from '../src/components/works/words.ts'
import * as features from '../src/data/features.ts'
import * as rooms from '../src/data/rooms.ts'
import * as scenes from '../src/data/scenes.ts'
import * as works from '../src/data/works.ts'

const pages = { home, later, pc, download, nightjar, platforms, list, features, rooms, room, scenes, play, works, words }

const doubt = {
  en: /\b(?:can’t|cannot|won’t|isn’t (?:possible|available|supported|in)|not (?:possible|available|supported|every|all)|unsupported|doesn’t (?:work|run|support|have)|unless|by default|(?<!when you )needs?|requires?|required|missing|lacks?|unfortunately|sadly|limitations?|limited to|at most|may not|might not|has to|have to|sorry|warning|careful|depends on|only (?:works?|runs?|on|with|in|if|when))\b/i,
  de: /(?<!\p{L})(?:(?:kann|können|kannst|geht|gehen|läuft|laufen|funktioniert|funktionieren|unterstützt) (?:\p{L}+ )?nicht|nicht (?:möglich|verfügbar|unterstützt|jede[rs]?|alle)|braucht|brauchen|(?<!wenn du sie )brauchst|benötigt|benötigst|fehlt|fehlen|außer|es sei denn|standardmäßig|leider|höchstens|muss|musst|müssen|möglicherweise|eventuell|womöglich|hängt \p{L}* ?davon|Einschränkung\p{L}*|Warnung|Vorsicht|nur (?:auf|mit|in|unter|wenn|für))(?!\p{L})/iu,
}

/** Where such a word is right, by its place or by the words themselves. */
const fine: [at: RegExp, why: string][] = [
  [/^pc\.pcText\.open\.(?:dialog|picture)/, 'the words of Windows'],
  [/^nightjar\.words\.pad\./, 'what this browser does with this controller'],
  [/^play\.head\.(?:trouble|scriptless)/, 'why there is no game to see'],
  [/^later\.questions\.list\.\d+\.ask/, 'what people ask'],
  [/ (?:the spot|what) you (?:don’t )?need|, (?:die du|was du nicht) brauchst/, 'what the visitor wants'],
  [/ noch ein Update laden muss/, 'what a game does'],
  [/^works\.\w+\.\d+\.sources\./, 'what a guide calls its chapter'],
]

/** What we measured on a device of ours says little about anybody else's. */
const ours = {
  en: /\bour (?:own )?(?:handheld|phone|tablet|laptop|TV|PC|computer|device|screen|graphics card|test|measurement)s?\b/i,
  de: /(?<!\p{L})unser\p{L}* (?:eigenen? )?(?:Handheld|Handy|Tablet|Laptop|Fernseher|PC|Computer|Gerät|Bildschirm|Grafikkarte|Test|Messung)\p{L}*/iu,
}

/** Every sentence of a module with the place where it stands. */
function* sentences(value: unknown, path: string[] = []): Generator<[place: string, lang: 'en' | 'de', text: string]> {
  if (typeof value === 'string') {
    if (/\s/.test(value)) yield [path.filter((key) => key !== 'en' && key !== 'de').join('.'), path.includes('de') ? 'de' : 'en', value]
  } else if (value && typeof value === 'object') for (const [key, inner] of Object.entries(value)) yield* sentences(inner, [...path, key])
}

/** The sentences that have one of these words. */
const having = (words: typeof doubt, fine: [at: RegExp, why: string][] = []) =>
  Object.entries(pages).flatMap(([name, module]) =>
    [...sentences(module, [name])].flatMap(([place, lang, text]) => {
      const word = text.match(words[lang])?.[0]
      return word && !fine.some(([at]) => at.test(`${place} ${text}`)) ? [`${place} [${word}] ${text}`] : []
    }),
  )

test('the product pages say what one gets, not what is in the way', () => {
  assert.deepEqual(having(doubt, fine), [])
})

test('no product page speaks of our own devices and tests', () => {
  assert.deepEqual(having(ours), [])
})
