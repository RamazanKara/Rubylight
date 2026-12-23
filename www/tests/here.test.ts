/** Whoever opens /nightjar/, /pc/ or /download/ on a device gets the way to play on that device, and the same one everywhere. */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import vm from 'node:vm'
import { downloadText } from '../src/components/downloads/download-text.ts'
import { heres, visitors } from '../src/components/downloads/here.ts'
import { platforms } from '../src/components/nightjar/platforms.ts'
import { pick, releases } from '../src/data/releases.ts'
import { visitor } from '../src/lib/visitor.ts'

test('every kind of device has one answer', () => {
  assert.deepEqual(heres.flatMap(({ who }) => who).sort(), [...visitors].sort())
  for (const { words, file, store, line, code, who } of heres) {
    assert.ok([file, store, line, code].filter(Boolean).length <= 1, who.join())
    if (file) assert.ok(pick(releases, file), file)
    for (const lang of ['en', 'de'] as const) assert.equal(downloadText[lang].here.on[words].steps.length, 3, words)
  }
})

test('on an iPhone and an iPad it is Moonlight from the App Store', () => {
  const [apple] = heres.filter(({ who }) => who.includes('iphone'))
  assert.ok(apple?.store && apple.who.includes('ipad'))
  for (const lang of ['en', 'de'] as const) assert.match(downloadText[lang].here.on.iphone.get, /Moonlight.*App Store/)
})

test('the long version of an answer is on the page it leads to', () => {
  const chapters = ['get', ...platforms.map(({ id }) => id)]
  for (const { more } of heres)
    for (const lang of ['en', 'de'] as const) {
      const [path = '', anchor] = more(lang).split('#')
      if (path.endsWith('/nightjar/')) assert.ok(chapters.includes(anchor ?? ''), anchor)
    }
})

test('the guess also works as text in the head of a page', () => {
  const says = { userAgent: 'Mozilla/5.0 (Linux; Android 16; Pixel 10) Chrome/143.0.0.0 Mobile Safari/537.36', maxTouchPoints: 5 }
  assert.equal(vm.runInNewContext(`(${visitor})(navigator)`, { navigator: says }), 'android')
})
