/** Everything Rubylight and Nightjar can do: every feature is whole, said in both languages and leads to a guide that has
 *  the chapter. The page tells the strongest of each area large, says in signs where a feature runs, and finds what one types. */

import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { test } from 'node:test'
import { asks, plain } from '../src/components/features/find.ts'
import { reaches, signs, tag, where, whole, words } from '../src/components/features/text.ts'
import { areas, features, systems } from '../src/data/features.ts'
import { checked } from '../src/data/version.ts'
import { openLibrary } from '../src/docs/library.ts'
import { read } from '../src/docs/markdown.ts'
import { openRepository } from '../src/docs/repository.ts'

const langs = ['en', 'de'] as const

test('an id is a short address of its own', () => {
  // areas and features are both anchors on one page
  const ids = [...areas.map(({ id }) => id as string), ...features.map(({ id }) => id)]
  for (const id of ids) assert.match(id, /^[a-z0-9][a-z0-9-]{2,28}$/)
  assert.equal(new Set(ids).size, ids.length, `twice: ${ids.filter((id, i) => ids.indexOf(id) !== i).join(', ')}`)
})

test('every area has features, and they stand together', () => {
  const order = features.map(({ area }) => area).filter((area, i, all) => area !== all[i - 1])
  assert.deepEqual(
    order,
    areas.map(({ id }) => id),
  )
})

test('every area is told with its strongest features, and leaves some for the list', () => {
  for (const { id, best } of areas) {
    assert.ok(best.length >= 4 && best.length <= 5, id)
    assert.equal(new Set<string>(best).size, best.length, id)
    for (const one of best) assert.equal(features.find((feature) => feature.id === one)?.area, id, one)
  }
  // on a phone the others wait behind a button that says how many there are
  for (const lang of langs) assert.match(words.allHere[lang], /\{n\}/)
})

test('every feature says everything in both languages', () => {
  for (const { id, name, text } of [
    ...features,
    ...areas.map(({ id, name, lead }) => ({ id, name: name as { en: string; de: string }, text: lead as { en: string; de: string } })),
  ]) {
    for (const lang of langs) {
      for (const words of [name[lang], text[lang]]) {
        assert.equal(words.trim(), words, id)
        assert.doesNotMatch(words, /[—"]|\s'|'\s|\w'\w|\.\.\.| {2}|!/, `${id}: ${words}`)
        assert.doesNotMatch(words, lang === 'en' ? /[„‚]/ : /[”’]/, `${id}: ${words}`)
      }
      assert.ok(name[lang].length <= 56, `${id} has a long name: ${name[lang]}`)
      assert.doesNotMatch(name[lang], /[.:]$/, id)
      assert.match(text[lang], /[.?]$/, id)
      assert.ok(text[lang].length <= 190, `${id} says a lot: ${text[lang]}`)
    }
  }
  const names = features.flatMap(({ name }) => (name.en === name.de ? [name.en] : [name.en, name.de]))
  assert.equal(new Set(names).size, names.length, names.filter((name, i) => names.indexOf(name) !== i).join(', '))
})

test('where a feature runs reads well for every one', () => {
  for (const one of features) for (const lang of langs) assert.match(where(one, lang), /^(?:Nightjar|Rubylight|In the browser|Im Browser)/, one.id)
  assert.equal(where({ on: ['android', 'windows', 'mac', 'linux', 'ios'] }, 'en'), 'Nightjar on Android, iPhone, iPad and computers')
  assert.equal(where({ on: ['android', 'windows', 'linux'] }, 'de'), 'Nightjar auf Android, Windows und Linux')
  // each choice in the filter shows a good part of the list
  for (const place of [...systems, 'moonlight'] as const) assert.ok(features.filter(({ on }) => reaches(on, place)).length > 20, place)
})

test('the tag says the same in signs: one for a whole kind of screen, or the names of those that have it', () => {
  const said = (on: Parameters<typeof tag>[0]['on'], pc?: 'windows11' | 'editions') =>
    tag({ on, ...(pc && { pc }) }, 'en').map((part) => (typeof part === 'string' ? part : part.says))
  assert.deepEqual(said('any'), ['phone', 'tv', 'computer', 'browser'])
  assert.deepEqual(said('nightjar'), ['phone', 'tv', 'computer'])
  assert.deepEqual(said(['android', 'ios', 'windows', 'mac', 'linux', 'appletv']), ['phone', 'Apple TV', 'computer'])
  assert.deepEqual(said(['ios', 'appletv']), ['iPhone, iPad, Apple TV'])
  assert.deepEqual(said(['linux']), ['Steam Deck, Linux'])
  assert.deepEqual(said('apps', 'windows11'), ['phone', 'tv', 'computer', 'PC with Windows 11'])
  for (const one of features) {
    for (const lang of langs) {
      const parts = tag(one, lang)
      const drawn = parts.filter((part) => typeof part === 'string')
      assert.ok(parts.length, one.id)
      assert.deepEqual(
        drawn,
        signs.filter((sign) => drawn.includes(sign)),
        one.id,
      )
      // short enough for one line beside the mark for what is new
      assert.ok(parts.map((part) => (typeof part === 'string' ? '' : part.says)).join(' ').length <= 30, `${one.id}: ${JSON.stringify(parts)}`)
    }
  }
})

test('a line never ends behind the hyphen of Wi-Fi', () => {
  assert.equal(whole('From Wi-Fi to 10-bit, G-Sync and X-ray'), 'From Wi-\u2060Fi to 10-\u2060bit, G-\u2060Sync and X-\u2060ray')
  // longer words may be divided there
  for (const text of ['Alt+Tab and co-operative-looking', 'Einzelspieler-Spiel', 'sign-up', '4:4:4']) assert.equal(whole(text).replace('co-\u2060', 'co-'), text)
  for (const { name, text } of features)
    for (const lang of langs) assert.doesNotMatch(whole(`${name[lang]} ${text[lang]}`), /(?<![\p{L}\d-])[\p{L}\d]{1,2}-(?=[\p{L}\d])/u)
})

test('the search finds a feature by any of its words, and by other words for the same', () => {
  const found = (typed: string, lang: 'en' | 'de' = 'en') => {
    const fits = asks(typed)
    return features.filter(({ name, text }) => fits(plain(`${name[lang]} ${text[lang]}`))).map(({ id }) => id)
  }
  assert.equal(found('').length, features.length)
  assert.deepEqual(found('hdr dolby'), ['dolby-vision'])
  assert.deepEqual(found('HDR  Dolby '), found('dolby hdr'))
  for (const [typed, id] of [
    ['wifi', 'roaming'],
    ['Wi-Fi', 'roaming'],
    ['gamepad', 'controllers'],
    ['rumble', 'sound-to-rumble'],
    ['frame warp', 'frame-warp'],
    ['coop', 'split-screen'],
    ['pip', 'small-window'],
    ['recording', 'clips'],
  ] as const)
    assert.ok(found(typed).includes(id), typed)
  for (const [typed, id] of [
    ['koppeln', 'from-moonlight'],
    ['gerausch', 'headphones'],
    ['wecken', 'wake-from-away'],
    ['wlan', 'roaming'],
    ['gamepad', 'controllers'],
    ['einladen', 'invite'],
    ['zwischenablage', 'clipboard'],
  ] as const)
    assert.ok(found(typed, 'de').includes(id), typed)
  assert.deepEqual(found('qwertz'), [])
})

test('a mark says what is new in the version the site speaks of', () => {
  for (const { id, since } of features) if (since) assert.match(since, /^\d+\.\d+$/, id)
  assert.ok(features.some(({ since }) => since === checked.version))
})

const version = readFileSync(new URL('../../Cargo.toml', import.meta.url), 'utf8').match(/^version = "(\d+\.\d+)/m)?.[1]
test(
  'every feature leads to a guide that has the chapter',
  { skip: version === checked.version ? false : `the guides are those of ${version}, the features those of ${checked.version}` },
  () => {
    const repository = openRepository()
    const files = new Map([...openLibrary(repository).byFile.values()].map(({ address, file }) => [address, file]))
    for (const { id, guide } of features) {
      const [address = '', anchor] = `/docs/${guide}`.split('#')
      const file = files.get(address)
      assert.ok(file, `${id}: there is no ${address}`)
      if (!anchor) continue
      const text = repository.text(file)
      assert.ok(text.includes(`id="${anchor}"`) || read(text).headings.some((heading) => heading.id === anchor), `${id}: ${file} has no #${anchor}`)
    }
  },
)

test('every little room has a sheet for the night and one for the day, and is shown somewhere', () => {
  const sheets = new Set(readdirSync(new URL('../src/assets/boxes/', import.meta.url)))
  const source = new URL('../src/components/', import.meta.url)
  const components = readdirSync(source, { recursive: true, encoding: 'utf8' })
    .filter((file) => file.endsWith('.astro'))
    .map((file) => readFileSync(new URL(file, source), 'utf8'))
  for (const sheet of sheets) {
    const [, name, time] = sheet.match(/^(.+)-(night|day)\.avif$/) ?? []
    assert.ok(name && sheets.has(`${name}-${time === 'night' ? 'day' : 'night'}.avif`), sheet)
    // those of the features are all on /features/
    assert.ok(features.some(({ id }) => id === name) || components.some((component) => component.includes(`<Box name="${name}"`)), name)
  }
})
