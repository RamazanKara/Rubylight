/** The little rooms: every one has its film, its sharp picture and its words, for the night and the day, in both languages. */

import assert from 'node:assert/strict'
import { readdirSync } from 'node:fs'
import { test } from 'node:test'
import { features } from '../src/data/features.ts'
import { roomOf, rooms } from '../src/data/rooms.ts'
import { routes } from '../src/i18n/routes.ts'

const langs = ['en', 'de'] as const
const pictures = (folder: string) => readdirSync(new URL(`../src/assets/${folder}/`, import.meta.url)).sort()

test('every little room has its words, and they speak of a feature', () => {
  const ids = rooms.map(({ id }) => id)
  assert.equal(new Set(ids).size, ids.length)
  for (const id of ids)
    assert.ok(
      features.some((feature) => feature.id === id),
      id,
    )
  // the workshop on the front page belongs to the people, not to a feature
  const films = new Set(pictures('boxes').map((file) => file.replace(/-(?:night|day)\.avif$/, '')))
  assert.deepEqual([...films].filter((film) => film !== 'workshop').sort(), ids.toSorted())
  assert.throws(() => roomOf('nowhere'))
})

test('every little room has a sharp picture for the night and one for the day', () => {
  assert.deepEqual(pictures('rooms'), pictures('boxes'))
})

test('a room says in a few sentences what one gets, in both languages', () => {
  for (const { id, text, next } of rooms) {
    for (const lang of langs) {
      const words = text[lang]
      assert.equal(words.trim(), words, id)
      assert.doesNotMatch(words, /[—"]|\s'|'\s|\w'\w|\.\.\.| {2}|!/, `${id}: ${words}`)
      assert.doesNotMatch(words, lang === 'en' ? /[„‚]/ : /[”’]/, `${id}: ${words}`)
      const sentences = words.match(/[.?](?=[”“]?(?:\s|$))/g)?.length ?? 0
      assert.ok(sentences >= 2 && sentences <= 4, `${id} has ${sentences} sentences`)
      assert.ok(words.length <= 330, `${id} says a lot: ${words.length}`)
      if (next) assert.match(next.text[lang], /^\p{Lu}.*[^.]$/u, id)
    }
    if (next) assert.ok(next.route in routes, id)
  }
})
