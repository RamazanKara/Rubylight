/** The words on /nightjar/: both languages say the same amount, and the wording rules of the website hold. */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { platforms } from '../src/components/nightjar/platforms.ts'
import { words } from '../src/components/nightjar/text.ts'

type Lang = 'en' | 'de'

/** Every text below `value` with its place, such as "pad.names.xbox.3". */
function texts(value: unknown, at = ''): [at: string, text: string][] {
  if (typeof value === 'string') return [[at, value]]
  if (typeof value !== 'object' || !value) return []
  return Object.entries(value).flatMap(([key, inner]) => texts(inner, at ? `${at}.${key}` : key))
}

/** The same for the installation steps, where every text stands beside its other language. */
function steps(lang: Lang): [at: string, text: string][] {
  const other = lang === 'en' ? 'de' : 'en'
  return platforms.flatMap((platform) =>
    texts(platform, platform.id).filter(([at]) => at.endsWith(`.${lang}`) || (at.includes('.ways.') && !at.endsWith(`.${other}`) && !/\.(command|code|of)$/.test(at))),
  )
}
const all = (lang: Lang) => [...texts(words[lang]), ...steps(lang)]
const places = (list: [string, string][], ending = '') => list.map(([at]) => at.slice(0, at.length - ending.length))

test('both languages have the same texts', () => {
  assert.deepEqual(places(texts(words.de)), places(texts(words.en)))
  assert.deepEqual(places(steps('de'), '.de'), places(steps('en'), '.en'))
  assert.ok(all('en').length > 300)
  const holes = (text: string) => (text.match(/\{\w+\}/g) ?? []).sort()
  const german = new Map(texts(words.de))
  for (const [at, text] of texts(words.en)) assert.deepEqual(holes(german.get(at) ?? ''), holes(text), at)
})

test('quotes, apostrophes and dashes are the right ones', () => {
  for (const [at, text] of all('en')) assert.doesNotMatch(text, /["'„—]| – /, at)
  for (const [at, text] of all('de')) {
    assert.doesNotMatch(text, /["'”’—]| – /, at)
    assert.equal(text.split('„').length, text.split('“').length, `${at}: every „ needs its “`)
  }
})

test('no words the website stays away from', () => {
  const never = /\b(experiment\w*|nucleus|butterpollo|untested|not (yet )?tested|nicht getestet|ungetestet|nvidia)\b/i
  const boasts = {
    en: /\b(fastest|best|revolutionary|seamless\w*|zero[- ]latency|lag[- ]free|official\w*|effortless\w*|ultimate|host|client|console)\b/i,
    de: /\b(schnellste\w*|beste\w*|revolutionär\w*|nahtlos\w*|verzögerungsfrei\w*|offiziell\w*|ultimativ\w*|mühelos\w*|host|client|konsole)\b/i,
  }
  for (const lang of ['en', 'de'] as const) {
    for (const [at, text] of all(lang)) {
      assert.doesNotMatch(text, never, at)
      // "Konsole" is also the name of the Steam Deck's terminal.
      if (!/^steam-deck\..*\.title\./.test(at)) assert.doesNotMatch(text, boasts[lang], at)
    }
  }
  for (const [at, text] of all('de')) assert.doesNotMatch(text, /\bIhnen\b|\bIhre[mnrs]?\b/, `${at}: German says du`)
})

test('every device can be reached and has steps', () => {
  const ids = platforms.map(({ id }) => id)
  assert.equal(new Set(ids).size, ids.length)
  for (const { id, ways, main, play, store, files } of platforms) {
    assert.match(id, /^[a-z]+(-[a-z]+)*$/)
    for (const { steps } of ways) assert.ok(steps.length, id)
    // A file, a shop, or something to type: there's always a way to get it.
    assert.ok(main ?? play ?? store ?? files ?? ways[0].steps.some(({ command, code }) => command ?? code), id)
    // On an iPhone and an Apple TV one plays right away with Moonlight, and Nightjar's own file is the second way.
    assert.equal(store, id === 'iphone' || id === 'apple-tv' || undefined, id)
    if (store) assert.ok(!main && !ways[0].file && ways[1]?.file, id)
    for (const { command, lines = [], of } of ways.flatMap(({ steps }) => steps)) {
      // lib/releases.ts fills in the first {name} of a command, no more.
      for (const line of [...(command ? [command] : []), ...lines.map((one) => one.command)]) assert.equal(line.split('{name}').length - 1, of ? 1 : 0, `${id}: ${line}`)
    }
  }
})

test('marks in the steps are closed', () => {
  for (const lang of ['en', 'de'] as const) {
    for (const [at, text] of steps(lang)) {
      const open: string[] = []
      for (const [, slash, tag] of text.matchAll(/<(\/?)(\w+)>/g)) {
        if (slash) assert.equal(open.pop(), tag, at)
        else open.push(tag ?? '')
      }
      assert.deepEqual(open, [], at)
      assert.doesNotMatch(text.replace(/<\/?(b|code)>/g, ''), /[<>]/, at)
    }
  }
})
