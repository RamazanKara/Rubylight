/** The small print and what machines read: complete, the same in both languages, and still true when the site changes. */

import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import { test } from 'node:test'
import { cast } from '../src/components/legal/cast.ts'
import { everybody, names } from '../src/components/legal/people.ts'
import { contactLink, country, mailLink, owner, phoneLink, taxName, variables } from '../src/data/imprint.ts'
import { links } from '../src/data/links.ts'
import { openLibrary } from '../src/docs/library.ts'
import { llms } from '../src/docs/llms.ts'
import { type Product, products } from '../src/docs/places.ts'
import { findPrivate } from '../src/docs/private.ts'
import { openRepository } from '../src/docs/repository.ts'
import { routes } from '../src/i18n/routes.ts'
import { elements } from '../tools/site.mjs'

const www = new URL('../', import.meta.url)
const read = (file: string) => readFileSync(new URL(file, www), 'utf8')
const all = (text: string, rule: RegExp) => [...text.matchAll(rule)].map((found) => found[1] ?? found[0])

/** Made up. The real ones are never in the repository. */
const sample = {
  SITE_OWNER_NAME: 'Erika Beispiel',
  SITE_OWNER_STREET: 'Beispielweg 1a',
  SITE_OWNER_CITY: '12345 Beispielstadt',
  SITE_OWNER_COUNTRY: 'DE',
  SITE_OWNER_MAIL: 'post@example.org',
  SITE_OWNER_PHONE: '+49 (0) 30 / 123456',
  SITE_OWNER_CONTACT: 'https://www.example.org/ask/?a=1&b=2',
  SITE_OWNER_TAX: 'DE123456789',
}

test('a build for the public stops and names every detail that is missing', () => {
  assert.deepEqual(owner({}), {})
  assert.equal(owner({ SITE_OWNER_CITY: ' 12345 Beispielstadt ' }).city, '12345 Beispielstadt')
  assert.throws(
    () => owner({ SITE_RELEASE: '1' }),
    ({ message }: Error) => Object.values(variables).every((name) => message.includes(`${name} is missing`)),
  )
  assert.deepEqual(Object.keys(owner({ ...sample, SITE_RELEASE: '1' })), Object.keys(variables))
  const none = { ...sample, SITE_OWNER_PHONE: 'no', SITE_OWNER_CONTACT: 'no', SITE_OWNER_TAX: 'no', SITE_RELEASE: '1' }
  assert.throws(() => owner(none), /are both "no"/, 'a second way beside the e-mail address isn’t left out by accident')
  const without = owner({ ...none, SITE_OWNER_CONTACT: 'only-mail' })
  assert.deepEqual([without.phone, without.contact, without.tax], ['', '', ''], 'left out on purpose')
  assert.equal(owner({ ...none, SITE_OWNER_CONTACT: sample.SITE_OWNER_CONTACT }).phone, '')
  assert.throws(() => owner({ ...sample, SITE_OWNER_MAIL: 'no', SITE_RELEASE: '1' }), /SITE_OWNER_MAIL should be/)
})

test('it also stops at details that can’t be right, without repeating them in the log', () => {
  for (const [name, value] of [
    ['SITE_OWNER_STREET', 'Postfach 12 34'],
    ['SITE_OWNER_STREET', 'P.O. Box 7'],
    ['SITE_OWNER_COUNTRY', 'Germany'],
    ['SITE_OWNER_MAIL', 'post(at)example.org'],
    ['SITE_OWNER_PHONE', '030 123456'],
    ['SITE_OWNER_CONTACT', 'http://example.org/ask'],
    ['SITE_OWNER_TAX', '12/345/67890'],
  ] as const) {
    assert.throws(
      () => owner({ ...sample, [name]: value, SITE_RELEASE: '1' }),
      ({ message }: Error) => message.includes(`${name} should be`) && !message.includes(value),
      value,
    )
  }
  assert.equal(country('DE', 'de'), 'Deutschland')
  assert.equal(country('DE', 'en'), 'Germany')
})

test('the address reads and works like any other, but doesn’t stand in the page’s code', () => {
  const [mail, phone] = [mailLink(sample.SITE_OWNER_MAIL), phoneLink(sample.SITE_OWNER_PHONE)]
  assert.doesNotMatch(mail, /@|post|example|mailto|at\)/i)
  assert.doesNotMatch(phone, /tel:|123456|\+49/)
  const link = (html: string) => elements(html).find(({ name }) => name === 'a')
  assert.equal(link(mail)?.text, sample.SITE_OWNER_MAIL)
  assert.equal(decodeURIComponent(link(mail)?.attributes['href'] ?? ''), `mailto:${sample.SITE_OWNER_MAIL}`)
  assert.equal(link(phone)?.text, sample.SITE_OWNER_PHONE)
  assert.equal(link(phone)?.attributes['href'], 'tel:+4930123456')
  assert.equal(contactLink(sample.SITE_OWNER_CONTACT), '<a href="https://www.example.org/ask/?a=1&amp;b=2">example.org/ask/?a=1&amp;b=2</a>')
  assert.equal(taxName(sample.SITE_OWNER_TAX, 'de'), 'Umsatzsteuer-Identifikationsnummer')
  assert.equal(taxName('DE123456789-00001', 'de'), 'Wirtschafts-Identifikationsnummer')
})

const pages = [
  ['src/pages/privacy.astro', 'src/pages/de/datenschutz.astro'],
  ['src/pages/legal.astro', 'src/pages/de/impressum.astro'],
  ['src/pages/credits.astro', 'src/pages/de/credits.astro'],
] as const

test('both languages say the same: the same parts in the same order, the same links and the same numbers', () => {
  for (const pair of pages) {
    const [en, de] = pair.map((file) => read(file).split(/^---$/m).slice(2).join('')) as [string, string]
    const parts = (text: string) => all(text, /<(Part id="\w+"|\w+(?: class="[^"]+")?)/g)
    assert.deepEqual(parts(de), parts(en), pair[1])
    const targets = (text: string) => all(text, /href=("[^"]+"|\{.+?\}(?=[ >]))/g).map((target) => target.replace(/(\/|hl=)(en|de)\b/, '$1'))
    assert.deepEqual(targets(de), targets(en), pair[1])
    const numbers = (text: string) => all(text.replaceAll(/\\u\w{4}/g, ' '), /\d+/g).sort()
    assert.deepEqual(numbers(de), numbers(en), pair[1])
  }
})

test('everybody who sent a change is in the cast, and everybody who tested is thanked once', () => {
  const lists = [readFileSync(new URL('../CONTRIBUTORS.md', www), 'utf8'), readFileSync(new URL('../client/CONTRIBUTORS.md', www), 'utf8')]
  const credited = new Set(cast.flatMap(({ credits }) => credits.flatMap(({ by }) => by.map(([, address]) => address.replace('https://github.com/', '').toLowerCase()))))
  const missing = everybody(...lists.map((list) => names(list, 'Pull requests'))).filter((name) => !credited.has(name.toLowerCase()))
  assert.deepEqual(missing, [], 'add them to “Guest stars” in src/components/legal/cast.ts')
  assert.deepEqual(everybody(['zoe', 'Adam'], ['ADAM', 'Émile']), ['ADAM', 'Émile', 'zoe'])
  assert.throws(() => names('# Contributors\n', 'Testers'), /no section/)
})

/** What the site keeps in a visitor's browser. A new line here needs a sentence on both privacy pages first. */
const kept = { theme: 'localStorage', lang: 'localStorage', scene: 'sessionStorage' } as const

test('the site keeps nothing in the browser that the privacy pages don’t name', () => {
  const source = readdirSync(new URL('src', www), { recursive: true, encoding: 'utf8' }).filter((file) => /\.(astro|ts)$/.test(file))
  for (const file of source) {
    const text = read(`src/${file}`)
    for (const [, store, word, constant] of text.matchAll(/\b(localStorage|sessionStorage)\b(?:\.\w+\(\s*(?:['"`]([\w-]+)['"`]|(\w+)))?/g)) {
      const name = word ?? new RegExp(`const ${constant} = '([\\w-]+)'`).exec(text)?.[1]
      assert.equal(kept[name as keyof typeof kept], store, `src/${file} uses ${store} for “${name ?? '?'}”: name it on /privacy/ and /de/datenschutz/, then here`)
    }
    assert.doesNotMatch(text, /document\.cookie|cookieStore|indexedDB|caches\.open|serviceWorker\.register|sendBeacon/, `src/${file}: the privacy pages say that there is nothing like it`)
  }
  for (const page of pages[0]) for (const name of Object.keys(kept)) assert.match(read(page), new RegExp(`[“„]${name}[”“]`), page)
})

test('robots.txt lets everybody in and leads to the list of pages', () => {
  const lines = read('public/robots.txt').split('\n')
  assert.ok(lines.includes('Allow: /'))
  assert.ok(lines.includes('Sitemap: https://rubylight.de/sitemap-index.xml'))
  assert.ok(!lines.some((line) => line.startsWith('Disallow')))
})

test('security.txt leads to both private forms and is not about to expire', () => {
  const fields = read('public/.well-known/security.txt').split('\n').filter((line) => line && !line.startsWith('#')).map((line) => line.split(/: (.*)/, 2))
  const values = (name: string) => fields.filter(([field]) => field === name).map(([, value]) => value)
  assert.deepEqual(values('Contact'), [links.security, `${links.client}/security/advisories/new`])
  assert.deepEqual(values('Canonical'), ['https://rubylight.de/.well-known/security.txt'])
  const [expires, ...more] = values('Expires')
  assert.equal(more.length, 0)
  const days = (Date.parse(expires ?? '') - Date.now()) / 86_400_000
  assert.ok(days > 30, 'check the addresses in public/.well-known/security.txt, then move “Expires” to a year from now')
  assert.ok(days < 366, 'more than a year ahead is too far (RFC 9116)')
})

test('the icons are there in the sizes that are promised', () => {
  /** Width, height and whether there is an alpha channel, from a PNG's first bytes. */
  const png = (data: Buffer) => {
    assert.equal(data.toString('latin1', 1, 4), 'PNG')
    return { width: data.readUInt32BE(16), height: data.readUInt32BE(20), clear: data[25] === 6 }
  }
  const load = (file: string) => readFileSync(new URL(`public/${file}`, www))
  const manifest = JSON.parse(read('public/site.webmanifest')) as { icons: { src: string; sizes: string; type: string; purpose?: string }[] }
  for (const { src, sizes, type, purpose } of manifest.icons.filter((icon) => icon.type === 'image/png')) {
    const { width, height, clear } = png(load(src.slice(1)))
    assert.equal(`${width}x${height}`, sizes, src)
    assert.equal(clear, purpose !== 'maskable', `${src}: only the maskable one fills its square (${type})`)
  }
  assert.ok(manifest.icons.some(({ purpose }) => purpose === 'maskable'))
  assert.deepEqual(png(load('apple-touch-icon.png')), { width: 180, height: 180, clear: false })
  const ico = load('favicon.ico')
  assert.deepEqual(Array.from({ length: ico.readUInt16LE(4) }, (_, at) => ico[6 + 16 * at]), [16, 32, 48])
})

test('llms.txt has the usual form, and its addresses are pages of this site', () => {
  const text = llms(read('src/docs/llms.txt'))
  const [head = '', ...sections] = text.split(/^## /m)
  assert.match(head, /^# Rubylight\n\n> .+\n\n/)
  const known = new Set<string>(Object.values(routes).flatMap((route) => Object.values(route)))
  for (const product of Object.keys(products) as Product[]) known.add(products[product].home)
  for (const { address } of openLibrary(openRepository()).guides) known.add(address)
  const seen = new Set<string>()
  for (const section of sections) {
    const [title, ...lines] = section.trim().split('\n').filter(Boolean)
    for (const line of lines) {
      const [, name, address] = /^- \[([^\]]+)\]\((https:[^)#]+)(?:#[^)]+)?\): .+$/.exec(line) ?? []
      assert.ok(address, `“${line}” is no list item with a link and a note`)
      // a guide has its own line, and one for every feature it explains
      const what = title === 'Everything they can do' ? `${name}` : address
      assert.ok(!seen.has(what), `${what} is there twice`)
      seen.add(what)
      if (address.startsWith('https://rubylight.de/')) assert.ok(known.has(address.replace('https://rubylight.de', '')), `${address} is no page`)
      else assert.ok(address.startsWith(links.host) || address.startsWith(links.client), address)
    }
  }
  assert.match(text, /Keep the copyright and license notices and credit RamazanKara as the original author, as the GPL-3\.0 requires for notices and modifications\./)
})

test('no address from somebody’s home, no private mail and none of the words this site avoids', () => {
  const own = [
    ...pages.flat(),
    'src/pages/404.astro',
    'src/components/Data.astro',
    'src/data/imprint.ts',
    ...readdirSync(new URL('src/components/legal', www)).map((file) => `src/components/legal/${file}`),
    'src/docs/llms.txt',
    'public/robots.txt',
    'public/.well-known/security.txt',
  ]
  for (const file of own) {
    const text = read(file)
    assert.deepEqual(findPrivate(text), [], file)
    assert.doesNotMatch(text, /—|experimental|\b(seamless|lag-free|zero.latency|revolutionary|nahtlos)\b/i, file)
  }
})
