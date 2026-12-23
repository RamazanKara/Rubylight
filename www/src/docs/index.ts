/** The help pages: one place that reads the documents, renders each once, and stops the build when one is broken.
 *
 *  Other pages link to a guide with
 *    guide('docs/play-anywhere.md', 'tailscale-or-another-vpn')
 *  so that a renamed document or heading is noticed when the site is built, not by a visitor. */

import path from 'node:path'
import { type Guide, type Library, openLibrary } from './library.ts'
import { openLinks, type Resolve } from './links.ts'
import { type Document, type Heading, read, summary, write } from './markdown.ts'
import { highlights, linkPeople, type Notes, openNotes, type Release, undated } from './notes.ts'
import { outdated, prose, type Topic, topics } from './overview.ts'
import { openPictures, type Pictures } from './pictures.ts'
import { descriptions, type Product, products, sections } from './places.ts'
import { plain } from './plain.ts'
import { describe } from './private.ts'
import { openRepository } from './repository.ts'

export interface Text {
  title: string
  /** One or two sentences for search engines and previews. */
  description: string
  headings: readonly Heading[]
  html: string
  problems: readonly string[]
  /** For each link that became plain text, why it had nowhere to lead. */
  dropped: readonly string[]
}

export interface ReleaseText extends Text {
  /** Its first paragraph, or the start of it. */
  lead: string
  /** The names of the most important changes, with their places on the page. */
  highlights: readonly { text: string; id: string }[]
}

const developing = process.env['NODE_ENV'] === 'development'

const repository = openRepository()
export const pictures: Pictures = openPictures(repository)

interface Shelf {
  library: Library
  notes: Notes
  resolve: Resolve
  made: number
}
let shelf: Shelf | undefined

const documents = new Map<string, { text: string; document: Document }>()
function documentOf(file: string): Document {
  const text = repository.text(file)
  const known = documents.get(file)
  if (known?.text === text) return known.document
  const document = read(text)
  documents.set(file, { text, document })
  return document
}

/** A build reads the folder once. The development server looks again now and then, so that new files turn up. */
function open(): Shelf {
  if (shelf && (!developing || Date.now() - shelf.made < 2000)) return shelf
  const library = openLibrary(repository)
  const notes = openNotes(library)
  shelf = { library, notes, resolve: openLinks(library, (file) => documentOf(file).ids, notes.place), made: Date.now() }
  return shelf
}

export const library = (): Library => open().library
export const releases = (product: Product): readonly Release[] => open().notes.list(product)

function find(from: string, address: string): string | undefined {
  const file = path.posix.join(path.posix.dirname(from), decodeURI(address))
  return !file.startsWith('..') && repository.kind(file) === 'file' ? file : undefined
}

async function finish(document: Document, file: string, picture: Pictures['get'] = pictures.get): Promise<Text> {
  const description = descriptions[file] ?? summary(document.tree)
  const { html, problems, dropped } = await write(document, { file, resolve: open().resolve, find, picture })
  for (const finding of library().findings(file)) problems.push(`${file}, ${describe(finding)}`)
  if (developing) for (const problem of [...problems, ...dropped]) console.warn(`[docs] ${problem}`)
  return { title: document.title, description, headings: document.headings, html, problems, dropped }
}

const pages = new Map<string, { from: string; text: Promise<Text> }>()

/** The text of a guide. */
export function textOf(guide: Guide): Promise<Text> {
  const from = repository.text(guide.file)
  const known = pages.get(guide.file)
  if (known?.from === from) return known.text
  const text = finish(structuredClone(documentOf(guide.file)), guide.file)
  pages.set(guide.file, { from, text })
  return text
}

/** The same text as Markdown. */
export const markdownOf = (guide: Guide): string => plain(guide, repository.text(guide.file), open().resolve)

const versions = new Map<string, { from: string; text: Promise<ReleaseText> }>()

/** The notes of one version. */
export function notesOf(release: Release): Promise<ReleaseText> {
  const known = versions.get(release.address)
  if (known?.from === release.markdown) return known.text
  const document = read(release.markdown, true)
  linkPeople(document.tree, release.product)
  const more = { lead: summary(document.tree, 340), highlights: highlights(document) }
  const text = finish(document, release.file).then((text) => ({ ...text, ...more }))
  versions.set(release.address, { from: release.markdown, text })
  return text
}

/** What an app's documentation index offers, by topic, and the text at its end (credits) as HTML. */
export async function overview(product: Product): Promise<{ topics: Topic[]; rest: Text }> {
  const { index } = products[product]
  const document = documentOf(index)
  const found = topics(document, index, open().resolve)
  const known: ReadonlySet<string> = new Set(sections.map(({ id }) => id))
  const rest = prose(
    structuredClone(document),
    found.filter(({ id }) => !known.has(id)),
  )
  return { topics: found.filter(({ id }) => known.has(id)), rest: await finish(rest, index) }
}

/** The address of a guide, or of a heading in it. For links from other pages. */
export function guide(file: string, heading = ''): string {
  const target = open().resolve('README.md', heading ? `${file}#${heading}` : file)
  if (target.kind === 'site' || target.kind === 'out') return target.href
  throw new Error(`A page links to ${file}${heading && `#${heading}`}: ${target.why}`)
}

/** Texts that are shown on GitHub only, but whose links have to work as well. */
const elsewhere = ['README.md', 'client/README.md']

let checked: Promise<void> | undefined

/** Renders everything and throws when a link, a picture or a page is broken. Called by every page list, runs once. */
export function check(): Promise<void> {
  if (developing) return Promise.resolve()
  checked ??= (async () => {
    const { warnings, missing, byFile } = library()
    const warn = (text: string) => console.warn(`[docs] ${text}`)
    const problems: string[] = []
    const take = (file: string, text: Pick<Text, 'problems' | 'dropped'>) => {
      problems.push(...text.problems)
      for (const [why, { length }] of Map.groupBy(text.dropped, (why) => why)) warn(`${file} lost ${length === 1 ? 'a link' : `${length} links`}, the words stay: ${why}`)
    }

    for (const warning of warnings) warn(warning)
    for (const file of missing) warn(`${file} has a place in src/docs/places.ts and doesn’t exist.`)
    for (const line of outdated(Object.values(products).map(({ index }) => documentOf(index))))
      warn(`No documentation index has the line “${line}” any more, so its clearer words in src/docs/overview.ts are shown nowhere.`)
    for (const page of byFile.values()) {
      const text = await textOf(page)
      if (!text.title) problems.push(`${page.file} has no title`)
      if (page.section && (text.description.length < 50 || text.description.startsWith('Status:')))
        warn(`${page.file} begins with too little for a search result. Say what it is about in “descriptions” in src/docs/places.ts.`)
      take(page.file, text)
    }
    for (const product of ['rubylight', 'nightjar'] as const) {
      const all = releases(product)
      for (const { version } of undated(all)) {
        const what = `${products[product].name} ${version} has no date. As soon as it is on GitHub, run “npm run releases” in www/ and commit what it changes. If it never came out, add it to notOnGitHub in src/docs/release-dates.json.`
        // Notes are written before a version comes out. Only the image for the server has to wait for it.
        if (process.env['SITE_RELEASE'] === '1') problems.push(what)
        else warn(what)
      }
      for (const release of all) take(`${release.file}, ${release.version},`, await notesOf(release))
    }
    const nowhere = async () => ({ src: '', width: 1, height: 1 })
    for (const file of elsewhere) take(file, await write(structuredClone(documentOf(file)), { file, resolve: open().resolve, find, picture: nowhere }))
    if (problems.length > 0) throw new Error(`The help pages can’t be built:\n${[...new Set(problems)].map((problem) => `  - ${problem}`).join('\n')}`)
  })()
  return checked
}
