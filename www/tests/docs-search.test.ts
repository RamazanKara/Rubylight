/** The help search over the real guides, asked the way a browser asks it: everyday questions lead to their answer. */

import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { pathToFileURL } from 'node:url'
import { answers } from '../src/docs/answers.ts'
import { answer, begin } from '../src/docs/browser/search.ts'
import { files, folder } from '../src/docs/search.ts'

test('every answer leads to a place that exists', () => {
  const pc = readFileSync(new URL('../src/components/downloads/Pc.astro', import.meta.url), 'utf8')
  assert.equal(new Set(answers.map(({ address }) => address)).size, answers.length)
  for (const { address, title, html } of answers) {
    assert.match(address, /^\/(works|pc)\/#[a-z][a-z0-9-]+$/)
    assert.ok(title && html.length > 60, address)
    // the ids of /works/ are those of the answers themselves
    if (address.startsWith('/pc/')) assert.ok(pc.includes(` id="${address.slice(5)}"`), address)
  }
})

test('everyday questions find the page that answers them first', async (t) => {
  const served = await files()
  t.mock.method(globalThis, 'fetch', async (address: string) => new Response(new Uint8Array(served.get(address.slice(folder.length).replace(/\?.*/, '')) ?? [])))
  const own = mkdtempSync(join(tmpdir(), 'search-'))
  t.after(() => rmSync(own, { recursive: true }))
  writeFileSync(join(own, 'pagefind.mjs'), served.get('pagefind.js') ?? '')
  const index = begin(await import(pathToFileURL(join(own, 'pagefind.mjs')).href))

  const expected = {
    'fire tv': '/works/#fire-tv',
    'install on fire tv': '/works/#fire-tv',
    'google tv': '/works/#android-tv',
    chromecast: '/works/#android-tv',
    radeon: '/works/#radeon',
    'windows protected your pc': '/pc/#open',
    virus: '/docs/troubleshooting/',
    trojan: '/docs/troubleshooting/',
    // where a guide says more than a short answer, it stays ahead
    controller: '/docs/controllers/',
    'steam deck': '/docs/nightjar/steam-deck/',
    'black screen': '/docs/troubleshooting/',
    'no sound': '/docs/nightjar/troubleshooting/',
    // in German too, although the guides are in English
    ruckelt: '/docs/nightjar/stream-health/',
    'kein Ton': '/docs/nightjar/troubleshooting/',
    'Bild bleibt schwarz': '/docs/troubleshooting/',
    'PC wird nicht gefunden': '/docs/troubleshooting/',
    'Verbindung bricht ab': '/docs/troubleshooting/',
    'Bild friert ein': '/docs/troubleshooting/',
    koppeln: '/docs/nightjar/pairing/',
    unterwegs: '/docs/nightjar/remote-setup/',
    Portfreigabe: '/docs/play-anywhere/',
    'zu zweit spielen': '/docs/play-together/',
    'Freund einladen': '/docs/play-together/',
    installieren: '/docs/getting-started/',
    aktualisieren: '/docs/getting-started/',
    'Passwort vergessen': '/docs/getting-started/',
    Einstellungen: '/docs/nightjar/settings/',
    Verzögerung: '/docs/nightjar/video-and-latency/',
    Mikrofon: '/docs/microphone/',
    Tastatur: '/docs/controllers/',
    'Controller vibriert nicht': '/docs/controllers/',
    Zwischenablage: '/docs/nightjar/sharing/',
    'Steam Deck einrichten': '/docs/nightjar/steam-deck/',
    Virenscanner: '/docs/troubleshooting/',
  }
  for (const [question, address] of Object.entries(expected)) assert.equal((await answer(question, index)).pages[0]?.url, address, question)
})
