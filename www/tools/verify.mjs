/** Checks a finished build before anybody sees it: node tools/verify.mjs [folder], normally as npm run verify.
 *  - every link and every file a page needs exists, and every #anchor stands on the page it leads to,
 *  - nothing is loaded from another server, and nothing needs what the security policy forbids,
 *  - the sitemap names every page that search engines may show, and no other,
 *  - no page or other text shows an address or a serial number from somebody's home,
 *  - the titles and descriptions of the site's own pages fit into a search result,
 *  - the web server knows every kind of file, and iPhones every AVIF,
 *  - no page is heavier than the budget. */

import { existsSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { extname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'
import { brotliCompress } from 'node:zlib'
import { findPrivate } from '../src/docs/private.ts'
import { elements, list } from './site.mjs'

const site = 'https://rubylight.de'

/** Bytes that travel for a page's HTML, styles, fonts and scripts. What a page fetches later, like the 3D world, isn't in it. */
export const budget = 150_000

/** Characters of a title and a description that a search engine shows. Guides and release notes keep the words of their documents. */
const shown = { title: 60, description: 160 }

/** Answered by the web server itself (deploy/nginx.conf). */
const answered = new Set(['/apk', '/github', '/data/releases.json'])

/** Hosts that scripts may name, because they only make plain links of them or mean a file format. */
const named = new Set(['rubylight.de', 'github.com', 'www.w3.org'])

const loading = {
  audio: ['src'],
  embed: ['src'],
  iframe: ['src'],
  image: ['href', 'xlink:href'],
  img: ['src', 'srcset'],
  input: ['src'],
  object: ['data'],
  script: ['src'],
  source: ['src', 'srcset'],
  track: ['src'],
  use: ['href', 'xlink:href'],
  video: ['src', 'poster'],
}
const plainLink = /^(alternate|author|canonical|help|license|me|next|prev|search)$/i

/** The addresses in an attribute; srcset holds several, each with a size behind it. */
const addresses = (name, value) => (name === 'srcset' ? value.split(/,\s+/).map((part) => part.trim().split(/\s+/)[0]) : [value.trim()])
const inStyles = (css) => [...css.matchAll(/url\(\s*(['"]?)(.*?)\1\s*\)|@import\s+(['"])(.*?)\3/g)].map((m) => m[2] ?? m[4])
const imports = (js) => [...js.matchAll(/(?:\bfrom|\bimport)\s*(['"`])([^'"`]+)\1/g)].map((m) => m[2])
const lateImports = (js) => [...js.matchAll(/\bimport\(\s*(['"`])(\.[^'"`]+)\1/g)].map((m) => m[2])

/** Whether an AVIF is of the plainest kind, AV1's main profile with 8 bits and 4:2:0. Its av1C box says so. */
function plain(avif) {
  const at = avif.indexOf('av1C')
  const [profile, form] = [avif[at + 5] >> 5, avif[at + 6] & 0b1111100]
  return at > 0 && profile === 0 && form === 0b0001100
}

/** The kinds of files deploy/nginx.conf has a type for. */
async function served() {
  const config = await readFile(new URL('../deploy/nginx.conf', import.meta.url), 'utf8')
  const lines = /\btypes \{([^}]*)\}/.exec(config)?.[1] ?? ''
  return new Set([...lines.matchAll(/^\s*\S+\s+([^;]+);/gm)].flatMap((line) => line[1].trim().split(/\s+/)))
}

/** Reads the whole build. `problems` holds each thing that is wrong with the files it was found in. */
export async function verify(build) {
  const problems = new Map()
  const tell = (where, what) => problems.set(what, (problems.get(what) ?? new Set()).add(where))
  const files = list(build).filter((file) => !/\.(br|gz)$/.test(file))
  const texts = new Map()
  const read = async (file) => {
    if (!texts.has(file)) texts.set(file, await readFile(join(build, file), 'utf8'))
    return texts.get(file)
  }

  const places = new Map(files.map((file) => [`/${file.replace(/(^|\/)index\.html$/, '$1')}`, file]))
  if (!places.has('/404.html')) tell('404.html', 'the page for wrong addresses is missing')
  const pages = new Map()
  for (const file of files.filter((name) => name.endsWith('.html'))) {
    const parts = elements(await read(file))
    const anchors = new Set(parts.flatMap(({ name, attributes }) => [attributes.id, name === 'a' && attributes.name]).filter(Boolean))
    pages.set(file, { address: `/${file.replace(/(^|\/)index\.html$/, '$1')}`, parts, anchors })
  }

  /** The file behind an address, or undefined after saying what is wrong with it. `load` is for what the browser fetches by itself. */
  function follow(where, address, base, load) {
    if (/^(data|blob):/i.test(address)) return void tell(where, `${address.slice(0, 40)}… is forbidden by the security policy, use a file`)
    if (/^javascript:/i.test(address)) return void tell(where, 'a javascript: address is forbidden by the security policy')
    if (!URL.canParse(address, site + base)) return void tell(where, `“${address}” is no address`)
    const url = new URL(address, site + base)
    if (url.origin !== site) return load ? void tell(where, `loads ${url.href} from another server`) : undefined
    const path = decodeURIComponent(url.pathname)
    const file = places.get(path)
    if (!file) {
      if (answered.has(path)) return undefined
      return void tell(where, places.has(`${path}/`) ? `${address} works only by a detour, write ${path}/` : `${address} leads nowhere`)
    }
    const anchor = decodeURIComponent(url.hash.slice(1))
    if (anchor && anchor !== 'top' && pages.has(file) && !pages.get(file).anchors.has(anchor)) tell(where, `${address}: there is no “${anchor}” on that page`)
    return file
  }

  for (const [file, { address, parts }] of pages) {
    const head = {
      title: parts.find(({ name }) => name === 'title')?.text ?? '',
      description: parts.find(({ name, attributes }) => name === 'meta' && attributes.name === 'description')?.attributes.content ?? '',
    }
    for (const [part, most] of Object.entries(shown)) {
      if (!head[part]) tell(file, `has no ${part}`)
      else if (head[part].length > most && !/^\/(docs|releases)\//.test(address)) tell(file, `its ${part} is ${head[part].length} characters long, a search result shows about ${most}`)
    }
    for (const { name, attributes, text } of parts) {
      for (const attribute of loading[name] ?? []) for (const target of attributes[attribute] ? addresses(attribute, attributes[attribute]) : []) follow(file, target, address, true)
      if ((name === 'a' || name === 'area') && attributes.href !== undefined) follow(file, attributes.href, address)
      if (name === 'link' && attributes.href) follow(file, attributes.href, address, !(attributes.rel ?? '').split(/\s+/).every((rel) => plainLink.test(rel)))
      if (name === 'form' && attributes.action) follow(file, attributes.action, address, true)
      if (name === 'meta' && /^(og|twitter):(image|url)$/.test(attributes.property ?? attributes.name ?? '')) follow(file, attributes.content, address, true)
      if (name === 'style') for (const target of inStyles(text)) follow(file, target, address, true)
      if (name === 'base') tell(file, '<base> is forbidden by the security policy')
      if (name === 'animate' || name === 'set') tell(file, `<${name}> is an inline style to Firefox, and those are forbidden by the security policy; use a CSS animation`)
      if ('style' in attributes) tell(file, `style="${attributes.style.slice(0, 40)}" on <${name}> is forbidden by the security policy, use a class`)
      for (const attribute of Object.keys(attributes)) if (/^on[a-z]+$/.test(attribute)) tell(file, `${attribute}="…" on <${name}> is forbidden by the security policy`)
    }
  }

  const kinds = await served()
  const listed = new Set()
  for (const file of files) {
    const kind = extname(file).slice(1)
    const base = `/${file}`
    if (/^(html|js|json|md|svg|txt|webmanifest|xml)$/.test(kind)) {
      for (const { what, value } of findPrivate(await read(file))) {
        if (what !== 'e-mail address') tell(file, `shows a ${what}, ${value.slice(0, 2)}…; if it is made up, add it to the list in src/docs/private.ts`)
      }
    }
    if (!kinds.has(kind)) tell(file, `the web server has no type for .${kind}, add one to deploy/nginx.conf`)
    if (kind === 'avif' && !plain(await readFile(join(build, file)))) tell(file, 'some iPhones leave this kind of AVIF blank; save it with 8 bits and 4:2:0')
    if (kind === 'css') for (const target of inStyles(await read(file))) follow(file, target, base, true)
    if (kind === 'js' || kind === 'mjs') {
      const code = await read(file)
      for (const target of [...imports(code).filter((name) => /^[./]/.test(name)), ...lateImports(code)]) follow(file, target, base, true)
      for (const host of new Set([...code.matchAll(/(?:https?:|['"`])\/\/([\w-]+(?:\.[\w-]+)+)/g)].map((m) => m[1]))) {
        if (!named.has(host)) tell(file, `names ${host}; if it is only a plain link, add it to “named” in tools/verify.mjs`)
      }
    }
    if (kind === 'webmanifest') for (const icon of JSON.parse(await read(file)).icons ?? []) follow(file, icon.src, base, true)
    if (kind === 'svg') {
      const picture = await read(file)
      for (const [, target] of picture.matchAll(/(?:href|src)\s*=\s*"([^"#][^"]*)"/g)) follow(file, target, base, true)
      if (elements(picture).some(({ attributes }) => 'style' in attributes)) tell(file, 'style="…" in a picture is forbidden by the security policy as soon as somebody opens the picture by itself; use attributes like fill="…"')
    }
    if (/^sitemap.*\.xml$/.test(file)) {
      for (const [, target] of (await read(file)).matchAll(/<loc>([^<]+)<\/loc>/g)) {
        follow(file, target, base)
        listed.add(target)
      }
    }
  }
  if (listed.size) {
    for (const [file, { address, parts }] of pages) {
      const hidden = parts.some(({ name, attributes }) => name === 'meta' && attributes.name === 'robots' && /noindex/.test(attributes.content))
      if (hidden === listed.has(site + address)) tell(file, `${hidden ? 'is in the sitemap and says noindex' : 'is missing in the sitemap'}; “unlisted” in astro.config.mjs decides that`)
    }
  }

  const packed = new Map()
  /** How many bytes travel for a file. */
  async function weight(file) {
    if (!packed.has(file)) {
      const path = join(build, file)
      if (file.endsWith('.woff2')) packed.set(file, (await readFile(path)).length)
      else if (existsSync(`${path}.br`)) packed.set(file, (await readFile(`${path}.br`)).length)
      else packed.set(file, (await promisify(brotliCompress)(await readFile(path))).length)
    }
    return packed.get(file)
  }
  const at = (address, base) => {
    const url = new URL(address, site + base)
    return url.origin === site ? places.get(decodeURIComponent(url.pathname)) : undefined
  }
  const weights = []
  for (const [file, { address, parts }] of pages) {
    const needed = new Set([file])
    const need = async (found) => {
      if (!found || needed.has(found)) return
      needed.add(found)
      const base = `/${found}`
      if (found.endsWith('.css')) for (const target of inStyles(await read(found))) if (/\.(css|woff2)$/.test(target)) await need(at(target, base))
      if (/\.m?js$/.test(found)) for (const target of imports(await read(found)).filter((name) => /^[./]/.test(name))) await need(at(target, base))
    }
    for (const { name, attributes } of parts) {
      if (name === 'link' && /^(stylesheet|modulepreload)$/.test(attributes.rel ?? '')) await need(at(attributes.href, address))
      if (name === 'script' && attributes.src) await need(at(attributes.src, address))
    }
    let bytes = 0
    for (const each of needed) bytes += await weight(each)
    weights.push({ address, bytes })
    if (bytes > budget) tell(file, `${Math.round(bytes / 1000)} KB of HTML, styles, fonts and scripts, the budget is ${budget / 1000} KB`)
  }
  weights.sort((a, b) => b.bytes - a.bytes)
  return { problems, weights, files }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { problems, weights, files } = await verify(process.argv[2] ?? fileURLToPath(new URL('../dist', import.meta.url)))
  console.log(`${files.length} files, ${weights.length} pages. Heaviest: ${weights.slice(0, 5).map(({ address, bytes }) => `${address} ${Math.round(bytes / 1000)} KB`).join(', ')}`)
  for (const [what, where] of problems) {
    const [first, ...others] = where
    console.error(`${what} (${first}${others.length ? ` and ${others.length} more` : ''})`)
  }
  if (problems.size) process.exitCode = 1
}
