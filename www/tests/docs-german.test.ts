/** Questions in German to guides in English: the words people type lead to the words the guides use, and an English question is
 *  never taken for a German one. */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { english, terms } from '../src/docs/browser/german.ts'
import { library } from '../src/docs/index.ts'
import { openRepository } from '../src/docs/repository.ts'

test('a German question becomes the words of the guides', () => {
  const asked = {
    ruckelt: 'stutter',
    'Das Spiel ruckelt auf dem Fernseher': 'game stutter TV',
    'kein Ton': 'no sound',
    'schwarzer Bildschirm': 'black screen',
    koppeln: 'pair',
    unterwegs: 'away from home',
    'PC wird nicht gefunden': 'cannot find PC',
    // with and without the right letters
    Verzögerung: 'latency',
    verzoegerung: 'latency',
    // the longest beginning wins
    Bild: 'screen',
    Bildrate: 'frame rate',
    // names stay as they were typed
    'Wie geht HDR?': 'HDR?',
    'Steam Deck einrichten': 'Steam Deck set up',
    // and with nothing else said, the pages with the problems
    'Geht nicht': 'problems fixes',
  }
  for (const [question, words] of Object.entries(asked)) assert.equal(english(question), words, question)
})

test('a question in English stays as it is', () => {
  for (const question of ['stutter', 'no sound', 'how do I pair', 'start the game', 'touch', 'MIT', 'was', '', '?']) assert.equal(english(question), undefined, question)
  // whatever word of the guides somebody types
  const { text } = openRepository()
  const words = new Set(library().guides.flatMap(({ file }) => text(file).match(/[\p{L}][\p{L}’'-]*/gu) ?? []))
  assert.ok(words.size > 5000)
  // both languages say WLAN
  assert.deepEqual(
    [...words].filter((word) => english(word) && word.toLowerCase() !== 'wlan'),
    [],
  )
})

test('every word it leads to is one the guides use', () => {
  const { text } = openRepository()
  const all = library()
    .guides.map(({ file }) => text(file))
    .join('\n')
    .toLowerCase()
  assert.ok(terms.length > 60)
  for (const [words] of terms) for (const word of words.split(' ')) assert.ok(all.includes(word.toLowerCase()), word)
  // no beginning is there twice, or the second one would never count
  const beginnings = terms.flatMap(([, german]) => german.split(/\s+/))
  assert.equal(new Set(beginnings).size, beginnings.length)
})
