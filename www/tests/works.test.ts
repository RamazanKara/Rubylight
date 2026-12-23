/** "Your PC. Your screen. Your steps.": every answer is whole, said in both languages and backed by a source, and the
 *  choice in the sentence gives one clear answer for every card and every screen. */

import assert from 'node:assert/strict'
import { existsSync, readFileSync } from 'node:fs'
import { test } from 'node:test'
import { type Answer, type Link, type Step, type Topic, cards, devices, getsRubylight, onThePc, places, sentence, topics } from '../src/data/works.ts'
import type { Text } from '../src/data/text.ts'
import { checked } from '../src/data/version.ts'
import { type Half, guessScreen, plan, read, recognise, stages, together, write } from '../src/lib/choice.ts'

const langs = ['en', 'de'] as const
const steps = (topic: Topic): Step[] => [...topic.steps, ...(topic.notes ?? [])]
const links = (topic: Topic): Link[] => [...(topic.links ?? []), ...steps(topic).flatMap((step) => step.link ?? [])]

/** Every text of an answer, with the place it stands in. */
function texts(topic: Topic): [string, Text][] {
  const own = topic as Topic & { inline?: Text; option?: Text }
  const parts: [string, Text | undefined][] = [
    ['name', own.name],
    ['verdict', own.verdict],
    ['get', own.get],
    ['short', own.short],
    ['inline', own.inline],
    ['option', own.option],
    ...steps(topic).map((step, i): [string, Text] => [`step ${i + 1}`, step]),
    ...steps(topic).map((step, i): [string, Text | undefined] => [`what step ${i + 1} is about`, step.about]),
    ...links(topic).map((link): [string, Text] => [`link ${link.href.en}`, link.text]),
  ]
  return parts.flatMap(([where, text]) => (text ? [[`${topic.id}, ${where}`, text] as [string, Text]] : []))
}
const all = topics.flatMap(texts)

test('every answer says everything in both languages', () => {
  assert.ok(all.length > 200)
  for (const [where, text] of all) for (const lang of langs) assert.ok(text[lang].trim() === text[lang] && text[lang].length > 1, `${where}: ${lang}`)
})

test('an id is a short address of its own', () => {
  const ids = [...topics.map((topic) => topic.id), ...places.map((place) => place.id), 'your-pc', 'your-screen', 'your-windows', 'your-network', 'your-hands', 'plan', 'main']
  for (const id of ids) assert.match(id, /^[a-z][a-z0-9-]+$/)
  assert.equal(new Set(ids).size, ids.length)
})

test('addresses that are already out there stay', () => {
  const known = ['radeon', 'rx-6400', 'nvidia', 'intel', 'two-cards', 'mac-linux', 'unknown', 'android-tv', 'fire-tv', 'fire-tv-vega', 'lg', 'samsung', 'apple-tv', 'other-tv', 'steam-deck', 'windows-handheld', 'android-handheld', 'android', 'iphone', 'windows', 'mac', 'linux', 'windows-11', 'windows-10', 'hdr-greyed-out', 'workstation-mode', 'cable', 'wifi', 'away', 'controller', 'touch', 'keyboard', 'remote']
  const now = new Set(topics.map((topic) => topic.id))
  assert.deepEqual(known.filter((id) => !now.has(id)), [])
})

test('the words are plain, and the quotation marks right', () => {
  // \b would end a word before an umlaut
  const word = (list: string) => new RegExp(`(?<!\\p{L})(?:${list})(?!\\p{L})`, 'iu')
  const boasts = word('fastest|best|revolutionary|seamless(?:ly)?|lag-free|zero latency|official|experimental|(?:un|not )tested|no account|schnellste[rsnm]?|beste[rsnm]?|einzige[rsnm]?|revolutionäre?|nahtlose?|offizielle?|experimentelle?|ungetestet|nicht getestet')
  const inside = word('hosts?|clients?|console')
  for (const [where, text] of all) {
    for (const lang of langs) {
      const words = text[lang]
      assert.doesNotMatch(words, /[—"]|\s'|'\s|\w'\w|\.\.\.| {2}|!/, `${where}: ${words}`)
      assert.doesNotMatch(words, boasts, `${where}: ${words}`)
      assert.equal(words.split('*').length % 2, 1, `${where}: a star is missing in ${words}`)
    }
    assert.doesNotMatch(text.en, /[„‚]/, `${where}: ${text.en}`)
    assert.doesNotMatch(text.de, /[”’]/, `${where}: ${text.de}`)
    assert.doesNotMatch(text.en, inside, `${where}: ${text.en}`)
  }
})

test('what one gets with a card or on a screen can stand on any page as it is', () => {
  for (const answer of [...cards, ...devices]) for (const lang of langs) assert.ok(!answer.short[lang].includes('*'), `${answer.id}: ${answer.short[lang]}`)
})

test('nothing private is in the answers', () => {
  const file = readFileSync(new URL('../src/data/works.ts', import.meta.url), 'utf8')
  assert.doesNotMatch(file, /\b(?:10|127|192\.168|172\.(?:1[6-9]|2\d|3[01]))\.\d+\.\d+|[\w.]+@[\w-]+\.\w{2,}/)
})

test('every answer names its sources', () => {
  for (const topic of topics) assert.ok(topic.sources.length > 0, topic.id)
  assert.match(checked.day, /^\d{4}-\d\d-\d\d$/)
})

const version = readFileSync(new URL('../../Cargo.toml', import.meta.url), 'utf8').match(/^version = "(\d+\.\d+)/m)?.[1]
test('the guides have the chapters the sources name', { skip: version === checked.version ? false : `the guides are those of ${version}, the answers those of ${checked.version}` }, () => {
  for (const topic of topics) {
    for (const source of topic.sources) {
      const name = source.match(/^[\w./-]+\.md/)?.[0]
      if (!name) continue
      const file = new URL(`../../${name}`, import.meta.url)
      assert.ok(existsSync(file), `${topic.id}: ${name}`)
      const headings = new Set([...readFileSync(file, 'utf8').matchAll(/^#+ (.*)$/gm)].map((found) => (found[1] ?? '').replace(/[`*]/g, '').trim().toLowerCase()))
      for (const [, heading = ''] of source.matchAll(/“([^”]*)”/g)) assert.ok(headings.has(heading.toLowerCase()), `${topic.id}: ${name} has no “${heading}”`)
    }
  }
})

test('links stay in their language, and say so when they can’t', () => {
  for (const topic of topics) {
    for (const link of links(topic)) {
      for (const lang of langs) assert.match(link.href[lang], /^(?:\/(?!\/)|https:\/\/)/, `${topic.id}: ${link.href[lang]}`)
      if (link.href.en.startsWith('/docs/')) assert.match(link.text.de, / \(Englisch\)$/, `${topic.id}: ${link.text.de}`)
      else if (link.href.en.startsWith('/')) assert.ok(link.href.de.startsWith('/de/'), `${topic.id}: ${link.href.de}`)
    }
  }
})

test('the answer is yes; where it is a way to go, it says which and shows every step of it', () => {
  const ways = topics.filter(({ result }) => result === 'way')
  assert.deepEqual(ways.map(({ id }) => id), ['mac-linux', 'unknown'])
  for (const { id, verdict, steps } of ways) assert.ok(verdict && steps.length > 1, id)
  for (const { id, result, verdict } of topics) {
    if (!verdict) continue
    assert.equal(/^Yes, /.test(verdict.en), result === 'yes', `${id}: ${verdict.en}`)
    assert.equal(/^Ja, /.test(verdict.de), result === 'yes', `${id}: ${verdict.de}`)
  }
})

test('the table says what one gets, in a few words that begin with it', () => {
  // a condition is for the steps, a limit for the guides
  const doubt = /(?<!\p{L})(?:no|not|only|but|however|unless|needs?|requires?|if|nein|nicht|nur|aber|allerdings|braucht|benötigt|wenn|kein\p{L}*)(?!\p{L})/iu
  for (const { id, get } of topics) {
    for (const lang of langs) {
      assert.ok(get[lang].length <= 42, `${id}: ${get[lang]} has ${get[lang].length} characters`)
      assert.doesNotMatch(get[lang], /[*.?]$|\*/, `${id}: ${get[lang]}`)
      assert.doesNotMatch(get[lang], doubt, `${id}: ${get[lang]}`)
    }
  }
})

test('what an answer promises, its steps turn on', () => {
  const promises: [promise: RegExp, about: string][] = [
    [/HDR|Dolby Vision/, 'HDR'],
    [/surround|7\.1/, 'surround sound'],
    [/One press wakes the PC/, 'wake the PC with one press'],
    [/gyro/, 'gyro and trackpads'],
  ]
  const whole = devices.filter(({ steps }) => onThePc.every((step) => steps.includes(step)))
  assert.ok(whole.length > 10)
  for (const { id, get, short, steps } of whole) {
    for (const [promise, about] of promises) if (promise.test(`${get.en} ${short.en}`)) assert.ok(steps.some((step) => step.at === 'more' && step.about?.en === about), `${id}: ${about}`)
  }
  for (const topic of topics) for (const step of topic.steps) assert.equal(step.at === 'more', !!step.about, `${topic.id}: ${step.en}`)
})

test('a card and a screen make one plan: first the PC, then the device, then the game', () => {
  const tasks = (answer: Answer) => answer.steps.map((step) => ({ step, at: step.at ?? 'device', rubylight: getsRubylight(step) }))
  for (const card of cards.filter(({ whole }) => !whole)) {
    for (const screen of devices) {
      const both = `${card.id}, ${screen.id}`
      const parts = plan(tasks(card), tasks(screen))
      const all = stages.flatMap((stage) => parts[stage])
      assert.equal(all.filter(({ rubylight }) => rubylight).length, 1, `${both}: one place to get Rubylight`)
      assert.equal(all.length, [...tasks(card), ...tasks(screen)].length - (card.steps.some(getsRubylight) ? 1 : 0), `${both}: no other step is lost`)
      for (const stage of ['pc', 'device', 'play'] as const) assert.ok(parts[stage].length > 0, `${both}: ${stage}`)
      for (const stage of stages) assert.ok(parts[stage].every(({ at }) => at === stage), `${both}: ${stage}`)
    }
  }
  assert.deepEqual(cards.filter(({ whole }) => whole).map(({ id }) => id), ['mac-linux'])
})

test('every screen lights up a room, and every place has its screens', () => {
  const placed = places.flatMap((place) => devices.filter((device) => place.screens.includes(device.screen)).map((device) => device.id))
  assert.deepEqual([...placed].sort(), devices.map((device) => device.id).sort())
})

test('the sentence reads as one', () => {
  for (const lang of langs) {
    const [before, between, after] = sentence[lang]
    for (const card of cards) for (const device of devices) assert.match(before + card.inline[lang] + between + device.inline[lang] + after, /^M\S.*[^ ]\.$/)
  }
})

test('a card and a screen give one answer', () => {
  for (const lang of langs) {
    const half = (answer: (typeof cards)[number]): Half => ({ id: answer.id, result: answer.result, verdict: answer.verdict?.[lang] })
    for (const card of cards) {
      for (const device of devices) {
        const { result, text } = together(half(card), half(device), lang)
        assert.equal(result, card.result === 'yes' && device.result === 'yes' ? 'yes' : 'way', `${card.id}, ${device.id}`)
        if (result === 'yes') assert.match(text, lang === 'en' ? /^Yes, .*[^.]$/ : /^Ja, .*[^.]$/, `${card.id}, ${device.id}: ${text}`)
        else assert.equal(text, card.verdict?.[lang], `${card.id}, ${device.id}`)
      }
    }
  }
  const yes: Half = { id: 'nvidia', result: 'yes' }
  const chip: Half = { id: 'rx-6400', result: 'yes', verdict: 'Yes, with the graphics chip in your processor' }
  const stick: Half = { id: 'fire-tv-vega', result: 'yes', verdict: 'Yes, with a Google TV stick in the same TV' }
  const linux: Half = { id: 'mac-linux', result: 'way', verdict: 'On Linux, Sunshine does this job' }
  assert.deepEqual(together(yes, { id: 'x', result: 'yes' }, 'en'), { result: 'yes', text: 'Yes, that works' })
  assert.deepEqual(together(yes, { id: 'x', result: 'yes' }, 'de'), { result: 'yes', text: 'Ja, das geht' })
  assert.deepEqual(together(yes, stick, 'en'), { result: 'yes', text: stick.verdict })
  // a stream begins at the PC, so its words come first
  assert.deepEqual(together(chip, stick, 'en'), { result: 'yes', text: chip.verdict })
  assert.deepEqual(together(linux, stick, 'en'), { result: 'way', text: linux.verdict })
})

test('the address keeps the choice', () => {
  const [known, screens] = [cards.map((card) => card.id), devices.map((device) => device.id)]
  const from = (address: string) => {
    const { search, hash } = new URL(address, 'https://rubylight.de/works/')
    return read({ search, hash }, known, screens)
  }
  assert.deepEqual(from('?card=nvidia&screen=fire-tv'), { card: 'nvidia', screen: 'fire-tv' })
  assert.deepEqual(from('#nvidia'), { card: 'nvidia' })
  assert.deepEqual(from('#steam-deck'), { screen: 'steam-deck' })
  assert.deepEqual(from('?card=intel#nvidia'), { card: 'intel' })
  assert.deepEqual(from('?card=<b>&screen=toString#workstation-mode'), {})
  assert.deepEqual(from(''), {})
  assert.equal(write('', { card: 'nvidia', screen: 'lg' }), '?card=nvidia&screen=lg')
  assert.equal(write('?ref=a&card=intel', { card: 'nvidia', screen: 'lg' }), '?ref=a&card=nvidia&screen=lg')
  assert.equal(write('', { screen: 'lg' }), '?screen=lg')
  assert.equal(write('', {}), '')
  for (const card of known) for (const screen of screens) assert.deepEqual(from(write('', { card, screen })), { card, screen })
})

test('it does so in a browser that can’t count the parts of an address, too', (t) => {
  const size = Object.getOwnPropertyDescriptor(URLSearchParams.prototype, 'size') ?? {}
  Reflect.deleteProperty(URLSearchParams.prototype, 'size')
  t.after(() => Object.defineProperty(URLSearchParams.prototype, 'size', size))
  assert.equal(write('', { card: 'nvidia' }), '?card=nvidia')
  assert.equal(write('', {}), '')
})

test('the browser’s name for a card is understood', () => {
  const seen: [string, string | undefined, string?][] = [
    ['ANGLE (NVIDIA, NVIDIA GeForce RTX 4070 (0x00002786) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'nvidia', 'NVIDIA GeForce RTX 4070'],
    ['ANGLE (NVIDIA, NVIDIA GeForce GTX 1660 SUPER Direct3D11 vs_5_0 ps_5_0, D3D11-31.0.15.2849)', 'nvidia', 'NVIDIA GeForce GTX 1660 SUPER'],
    ['ANGLE (NVIDIA GeForce GTX 1060 6GB Direct3D11 vs_5_0 ps_5_0)', 'nvidia', 'NVIDIA GeForce GTX 1060 6GB'],
    ['ANGLE (NVIDIA Corporation, NVIDIA GeForce RTX 3080/PCIe/SSE2, OpenGL 4.5.0)', 'nvidia', 'NVIDIA GeForce RTX 3080'],
    ['ANGLE (NVIDIA, NVIDIA GeForce GT 1030 (0x00001D01) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'two-cards', 'NVIDIA GeForce GT 1030'],
    ['ANGLE (NVIDIA, NVIDIA GeForce MX250 (0x00001D13) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'two-cards', 'NVIDIA GeForce MX250'],
    ['ANGLE (NVIDIA, NVIDIA GeForce MX450 (0x00001F97) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'two-cards', 'NVIDIA GeForce MX450'],
    ['ANGLE (NVIDIA, NVIDIA GeForce MX550 (0x00001F9F) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'nvidia', 'NVIDIA GeForce MX550'],
    ['ANGLE (AMD, AMD Radeon RX 9070 XT (0x00007550) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'radeon', 'AMD Radeon RX 9070 XT'],
    ['ANGLE (AMD, AMD Radeon(TM) Graphics (0x00001681) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'radeon', 'AMD Radeon Graphics'],
    ['ANGLE (ATI Technologies Inc., AMD Radeon RX 6800 XT, OpenGL 4.1)', 'radeon', 'AMD Radeon RX 6800 XT'],
    ['ANGLE (AMD, AMD Radeon RX 6400 (0x0000743F) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'rx-6400', 'AMD Radeon RX 6400'],
    ['ANGLE (AMD, AMD Radeon RX 6500 XT (0x0000743F) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'rx-6400', 'AMD Radeon RX 6500 XT'],
    ['ANGLE (AMD, AMD Radeon PRO W6400 (0x00007422) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'rx-6400', 'AMD Radeon PRO W6400'],
    ['ANGLE (Intel, Intel(R) Arc(TM) A770 Graphics (0x000056A0) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'intel', 'Intel Arc A770 Graphics'],
    ['ANGLE (Intel, Intel(R) UHD Graphics 630 (0x00003E92) Direct3D11 vs_5_0 ps_5_0, D3D11)', 'intel', 'Intel UHD Graphics 630'],
    ['ANGLE (NVIDIA, NVIDIA GeForce GTX 980 Direct3D11 vs_5_0 ps_5_0), or similar', 'nvidia', 'NVIDIA GeForce'],
    ['Radeon R9 200 Series, or similar', 'radeon', 'AMD Radeon'],
    ['ANGLE (Microsoft, Microsoft Basic Render Driver (0x0000008C) Direct3D11 vs_5_0 ps_5_0, D3D11)', undefined],
    ['ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)', undefined],
    ['WebKit WebGL', undefined],
    ['', undefined],
  ]
  const known = new Set(cards.map((card) => card.id))
  for (const [renderer, card, name] of seen) {
    const found = recognise(renderer)
    assert.equal(found?.card, card, renderer)
    assert.equal(found?.name, name, renderer)
    if (card) assert.ok(known.has(card), card)
  }
})

test('whoever holds a phone or sits before a TV finds it chosen', () => {
  const known = new Set(devices.map((device) => device.id))
  for (const who of ['android', 'iphone', 'ipad', 'androidtv', 'firetv', 'lgtv', 'samsungtv'] as const) assert.ok(known.has(guessScreen(who) ?? ''), who)
  for (const who of ['windows', 'mac', 'linux', 'chromebook', 'unknown'] as const) assert.equal(guessScreen(who), undefined)
})
