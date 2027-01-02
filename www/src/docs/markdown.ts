/** Turns a document into the text of a page. The documents are written for GitHub, so headings get the ids GitHub
 *  gives them, raw HTML works, and quotes and dots stay as they were typed: people search for them. */

import GithubSlugger from 'github-slugger'
import type { Element, ElementContent, Root } from 'hast'
import { toString } from 'hast-util-to-string'
import type { Root as Markdown } from 'mdast'
import rehypeRaw from 'rehype-raw'
import rehypeStringify from 'rehype-stringify'
import remarkGfm from 'remark-gfm'
import remarkParse from 'remark-parse'
import remarkRehype from 'remark-rehype'
import { unified } from 'unified'
import { SKIP, visit } from 'unist-util-visit'
import { highlight } from './code.ts'
import type { Resolve } from './links.ts'
import type { Picture } from './pictures.ts'

export interface Heading {
  depth: number
  id: string
  text: string
}

/** A document that has been read: its content without the title and the lines that only served as navigation. */
export interface Document {
  title: string
  tree: Root
  headings: Heading[]
  /** Ids of headings and anchors: what a link may lead to. */
  ids: Set<string>
}

export interface Surroundings {
  file: string
  resolve: Resolve
  picture(file: string): Promise<Picture>
  /** The path of a picture in the repository, or undefined when it doesn't exist. */
  find(from: string, address: string): string | undefined
}

export interface Rendered {
  html: string
  problems: string[]
  /** For each link that became plain text, why it had nowhere to lead. */
  dropped: string[]
}

/** HTML the documents may use. Anything else in angle brackets is a placeholder such as <device>, and stays text. */
const tags = new Set('a b blockquote br code dd del details div dl dt em h1 h2 h3 h4 h5 h6 hr i img kbd li ol p picture pre s source span strong sub summary sup table tbody td tfoot th thead tr ul'.split(' '))

function onlyKnownTags() {
  return (tree: Markdown) => {
    visit(tree, 'html', (node) => {
      node.value = node.value
        .replaceAll(/<!--[\s\S]*?-->/g, '')
        .replaceAll(/<\/?([a-z][\w-]*)[^<>]*>?/gi, (whole, name: string) => (tags.has(name.toLowerCase()) ? whole : whole.replaceAll('<', '&lt;').replaceAll('>', '&gt;')))
    })
  }
}

const reader = unified().use(remarkParse).use(remarkGfm).use(onlyKnownTags).use(remarkRehype, { allowDangerousHtml: true }).use(rehypeRaw)
const writer = unified().use(rehypeStringify)

export const element = (tagName: string, className: string | undefined, children: ElementContent[], properties: Element['properties'] = {}): Element => ({
  type: 'element',
  tagName,
  properties: { ...(className ? { className: className.split(' ') } : {}), ...properties },
  children,
})
export const words = (value: string): ElementContent => ({ type: 'text', value })
const is = (node: unknown, ...names: string[]): node is Element => (node as Element | undefined)?.type === 'element' && (names.length === 0 || names.includes((node as Element).tagName))
const blank = (node: ElementContent | Root['children'][number]) => (node.type === 'text' && !node.value.trim()) || node.type === 'comment'
const level = (node: unknown) => (is(node, 'h1', 'h2', 'h3', 'h4', 'h5', 'h6') ? Number(node.tagName[1]) : 0)
export const plain = (node: Element | Root) => toString(node).replaceAll(/\s+/g, ' ').trim()
/** For headlines and lists the site makes itself. The documents' own text keeps its straight quotes. */
export const apostrophes = (text: string) => text.replaceAll(/(?<=\w)'(?=\w)/g, '’')

const anchor = (node: ElementContent | Root['children'][number]) => is(node, 'span') && node.properties['id'] !== undefined && node.children.length === 0
/** Links with nothing but separators between them. */
const onlyLinks = (node: Element) => {
  const content = node.children.filter((child) => !blank(child))
  return content.some((child) => is(child, 'a')) && content.every((child) => is(child, 'a') || (child.type === 'text' && /^[\s·›>|]*$/.test(child.value)))
}
const crumb = (node: Element) => onlyLinks(node) || (is(node.children[0], 'a') && /^\s*›/.test(node.children[1]?.type === 'text' ? node.children[1].value : '') && plain(node).length < 120)
const links = (node: Element): string[] => {
  const found: string[] = []
  visit(node, 'element', (child) => void (child.tagName === 'a' && found.push(String(child.properties['href'] ?? ''))))
  return found
}

/** Reads a document, or a part of one. A part has no title of its own and nothing to tidy. */
export function read(markdown: string, part = false): Document {
  const tree = reader.runSync(reader.parse(markdown)) as Root
  const slugger = new GithubSlugger()
  const headings: Heading[] = []
  const ids = new Set<string>()

  visit(tree, 'element', (node) => {
    const { id, name } = node.properties
    const own = id ?? (is(node, 'a') ? name : undefined)
    if (own !== undefined) {
      ids.add(String(own))
      // <a id="old-name"></a> keeps links alive that lead to a heading's former name
      if (is(node, 'a') && node.properties['href'] === undefined) Object.assign(node, element('span', undefined, node.children, { id: String(own) }))
    }
    const depth = level(node)
    if (!depth) return
    const text = plain(node)
    const slug = slugger.slug(text)
    ids.add(slug)
    node.properties['id'] = slug
    if (depth > 1) headings.push({ depth, id: slug, text })
  })

  // A paragraph of nothing but anchors belongs to the heading after it, so that jumping there shows the heading.
  for (let i = 0; i < tree.children.length; i++) {
    const node = tree.children[i]
    if (!is(node, 'p') || !node.children.some(anchor) || !node.children.every((child) => blank(child) || anchor(child))) continue
    const next = tree.children.find((other, at) => at > i && !blank(other))
    if (!is(next) || !(level(next) || is(next, 'p'))) continue
    next.children.unshift(...node.children.filter(anchor))
    tree.children.splice(i--, 1)
  }

  if (part) return { title: '', tree, headings, ids }

  const at = tree.children.findIndex((node) => level(node) === 1)
  const title = is(tree.children[at]) ? plain(tree.children[at]) : ''
  if (at >= 0) tree.children.splice(at, 1)

  // The page has a breadcrumb and a list of contents of its own.
  const firstSection = tree.children.findIndex((node) => level(node) > 0)
  const top = tree.children.slice(0, firstSection < 0 ? undefined : firstSection).filter((node) => is(node, 'p'))
  const listed = new Set(headings.map(({ id }) => `#${id}`))
  const drop = new Set<unknown>()
  if (top[0] && crumb(top[0])) drop.add(top[0])
  for (const node of top) {
    const inPage = links(node)
    if ((/^on this page\b/i.test(plain(node)) || onlyLinks(node)) && inPage.length > 0 && inPage.every((href) => listed.has(href))) drop.add(node)
  }
  const last = tree.children.findLast((node) => !blank(node))
  if (is(last, 'p') && onlyLinks(last)) drop.add(last)
  tree.children = tree.children.filter((node) => !drop.has(node))

  return { title, tree, headings, ids }
}

/** One or two sentences for search engines and previews. */
export function summary(tree: Root, longest = 155): string {
  const start = tree.children.find((node) => is(node, 'p', 'ul', 'ol') && plain(node).length > 30)
  const text = plain(is(start, 'ul', 'ol') ? (start.children.find((child) => is(child)) as Element) : ((start as Element | undefined) ?? tree))
  if (text.length <= longest) return text
  const sentences = text.slice(0, longest + 1).split(/(?<=[.!?]) (?=[A-Z0-9])/)
  if (sentences.length > 1) return sentences.slice(0, -1).join(' ')
  return `${text.slice(0, longest).replace(/[\s,;:(]+\S*$/, '')} …`
}

const alerts: Record<string, string> = { NOTE: 'Note', TIP: 'Tip', IMPORTANT: 'Important', WARNING: 'Warning', CAUTION: 'Careful' }

/** "> [!NOTE]" at the start of a quotation, GitHub's way of setting something apart. */
function alert(quote: Element): void {
  const first = quote.children.find((node) => is(node, 'p')) as Element | undefined
  const start = first?.children[0]
  const kind = start?.type === 'text' ? /^\[!(\w+)\]\s*/.exec(start.value) : null
  const label = alerts[kind?.[1] ?? '']
  if (!first || start?.type !== 'text' || !kind || !label) return
  start.value = start.value.slice(kind[0].length)
  if (is(first.children[1], 'br')) first.children.splice(1, 1)
  quote.tagName = 'div'
  quote.properties = { className: ['alert', label.toLowerCase()], role: 'note' }
  quote.children.unshift(element('p', 'kind', [words(label)]))
  if (!plain(first)) quote.children.splice(quote.children.indexOf(first), 1)
}

const rowsOf = (table: Element) => {
  const rows: Element[] = []
  visit(table, 'element', (node) => {
    if (node.tagName === 'tr') rows.push(node)
    return node.tagName === 'td' || node.tagName === 'th' ? SKIP : undefined
  })
  return rows
}
const cellsOf = (row: Element | undefined) => (row?.children ?? []).filter((node): node is Element => is(node, 'td', 'th'))

/** A table used to put pictures side by side becomes a row of figures. */
function gallery(table: Element): Element | undefined {
  const cells = rowsOf(table).flatMap(cellsOf)
  const isPicture = (node: Element) => node.tagName === 'td' && node.children.some((child) => is(child, 'img'))
  if (cells.length === 0 || !cells.every(isPicture)) return undefined
  const figures = cells.map((cell) => {
    const picture = cell.children.find((child) => is(child, 'img')) as Element
    const caption = cell.children.filter((child) => child !== picture && !is(child, 'br') && !blank(child)).flatMap((child) => (is(child, 'sub') ? child.children : [child]))
    return element('figure', undefined, [picture, ...(caption.length > 0 ? [element('figcaption', undefined, caption)] : [])])
  })
  return element('div', 'gallery', figures)
}

/** How a table is set depends on what is in it. Where every cell needs a few lines at most, it stays a grid ("wraps").
 *  A wide one of short values scrolls sideways. One with more sentences than fit side by side is set as a list of names
 *  with their details ("spread"). On narrow screens every table of sentences is a list of its rows ("stacks"). */
function table(node: Element): Element {
  const rows = rowsOf(node)
  const head = rows.find((row) => cellsOf(row).every((cell) => cell.tagName === 'th'))
  const names = cellsOf(head).map(plain)
  const body = rows.filter((row) => row !== head)
  const texts = body.map((row) => names.map((_, column) => plain(cellsOf(row)[column] ?? element('td', '', []))))
  const longest = names.map((_, column) => Math.max(0, ...texts.map((row) => (row[column] ?? '').length)))
  const word = names.map((name, column) => Math.max(...[name, ...texts.map((row) => row[column] ?? '')].flatMap((text) => text.split(/[\s/]+/)).map((one) => one.length)))
  const values = texts.flatMap((row) => row.slice(1))
  const numbers = values.filter((text) => /^\W*\d|^\W*$|^(yes|no|n\/a)$/i.test(text)).length > values.length * 0.6

  // In letters. About 84 fit beside each other on the sheet, gaps included.
  const wraps = names.reduce((sum, _, column) => sum + Math.max(word[column] ?? 0, (longest[column] ?? 0) / 3) + 2, 0) <= 84
  const onOneLine = names.reduce((sum, name, column) => sum + Math.min(Math.max(longest[column] ?? 0, Math.min(name.length, 14)), 34) + 2, 0)
  const short = names.length > 4 && Math.max(...longest) <= 110 && longest.filter((length) => length <= 12).length * 2 >= names.length
  const spread = body.length > 0 && names.length > 2 && onOneLine > 100 && !wraps && !short && !(numbers && names.length > 5)
  const stacks = spread || (body.length > 0 && names.length > 1 && !(numbers && names.length > 3) && (longest.some((length) => length > 44) || (wraps && names.length > 3)))

  for (const row of rows) {
    for (const [column, cell] of cellsOf(row).entries()) {
      const { align } = cell.properties
      const long = longest[column] ?? 0
      const className = [align === 'right' || align === 'center' ? align : '', long > 160 ? 'long' : long > 44 ? 'text' : long <= 24 ? 'short' : ''].filter(Boolean)
      cell.properties = { ...(cell.properties['colSpan'] ? { colSpan: cell.properties['colSpan'] } : {}), ...(className.length > 0 ? { className } : {}) }
      if (row === head) cell.properties['scope'] = 'col'
      // Set out as a list, a row loses its place in the grid: roles and the column's name keep the meaning.
      if (stacks) cell.properties['role'] = row === head ? 'columnheader' : column === 0 ? 'rowheader' : 'cell'
      if (stacks && row !== head && column > 0 && names.length > 2 && names[column]) cell.properties['dataLabel'] = names[column]
    }
    if (stacks) row.properties = { role: 'row' }
  }
  node.properties = stacks ? { role: 'table' } : {}
  if (names.length > 0 && names.every((name) => !name)) node.children = node.children.filter((child) => !is(child, 'thead'))
  if (stacks) for (const child of node.children) if (is(child, 'thead', 'tbody')) child.properties['role'] = 'rowgroup'
  return element('div', ['table', stacks && 'stacks', spread && 'spread', wraps && 'wraps'].filter(Boolean).join(' '), [node])
}

/** The language of a fenced block: ```json */
const languageOf = (code: Element) => /language-(\S+)/.exec(String(code.properties['className'] ?? ''))?.[1]

async function show(img: Element, around: Surroundings, problems: string[]): Promise<void> {
  const src = String(img.properties['src'] ?? '')
  // A badge that another site draws: this site loads nothing from elsewhere, so its words stand in its place.
  if (src.startsWith('https://img.shields.io/')) {
    Object.assign(img, element('span', '', [{ type: 'text', value: String(img.properties['alt'] ?? '') }]))
    return
  }
  const file = around.find(around.file, src)
  if (!file) {
    problems.push(`${around.file}: the picture ${src} doesn’t exist`)
    return
  }
  const picture = await around.picture(file)
  // A width in the document is a wish for a small picture. The page never shows one wider than its text.
  const wish = Number(img.properties['width'])
  const width = wish > 0 && wish < 600 && wish < picture.width ? wish : picture.width
  img.properties = {
    src: picture.src,
    ...(picture.srcset ? { srcSet: picture.srcset, sizes: width < 600 ? `min(${width}px, 90vw)` : '(min-width: 800px) 680px, 90vw' } : {}),
    alt: String(img.properties['alt'] ?? ''),
    width,
    height: Math.round((picture.height * width) / picture.width),
    loading: 'lazy',
    decoding: 'async',
  }
  if (!img.properties['alt']) problems.push(`${around.file}: the picture ${src} has no description`)
}

/** A picture leads to its large version, so that small print can be read. */
const zoom = (img: Element) => element('a', 'zoom', [img], { href: String(img.properties['src']) })

/** Long paths and names may go on in the next line after a slash, an underscore or a dot, not in the middle of a word. */
function breaks(tree: Root): void {
  visit(tree, (node, index, parent) => {
    if (is(node, 'pre')) return SKIP
    if (node.type !== 'text' || !parent || index === undefined) return undefined
    // Every second piece is a long word.
    const pieces = node.value.split(/(\S{20,})/).map((piece, at) => (at % 2 ? piece.split(/(?<=\w[/\\_])(?=\w)|(?<=[\w)\]]\.)(?=[a-z]{6})/i) : [piece]))
    if (pieces.every(({ length }) => length === 1)) return undefined
    const parts = pieces.flatMap((piece) => piece.flatMap((text, at) => (at ? [element('wbr', undefined, []), words(text)] : [words(text)])))
    parent.children.splice(index, 1, ...parts)
    return index + parts.length
  })
}

/** Finishes a document that has been read. The tree is used up. */
export async function write(document: Document, around: Surroundings): Promise<Rendered> {
  const { tree } = document
  const problems: string[] = []
  const dropped: string[] = []
  const later: (() => Promise<void>)[] = []

  // Pictures first: they decide what their paragraph or table becomes.
  visit(tree, 'element', (node, index, parent) => {
    if (!parent || index === undefined) return
    if (node.tagName === 'table') {
      parent.children[index] = gallery(node) ?? table(node)
    } else if (node.tagName === 'picture') {
      const dark = node.children.find((child) => is(child, 'source') && /dark/.test(String(child.properties['media']))) as Element | undefined
      const img = node.children.find((child) => is(child, 'img')) as Element | undefined
      if (!img) return
      const night = dark && element('img', undefined, [], { ...img.properties, src: String(dark.properties['srcSet']) })
      parent.children.splice(index, 1, ...(night ? [element('span', 'by-day', [img]), element('span', 'by-night', [night])] : [img]))
      return index
    } else if (node.tagName === 'p' && node.children.length > 0 && !plain(node)) {
      const pictures: Element[] = []
      visit(node, 'element', (child) => void (child.tagName === 'img' && pictures.push(child)))
      if (pictures.length > 0) node.tagName = 'figure'
    }
    return undefined
  })

  visit(tree, 'element', (node, index, parent) => {
    if (!parent || index === undefined) return
    for (const name of Object.keys(node.properties)) if (/^(style|align|valign|on[A-Z].*)$/i.test(name)) delete node.properties[name]

    if (node.tagName === 'blockquote') alert(node)
    if (node.tagName === 'img') {
      later.push(async () => {
        await show(node, around, problems)
        if (!is(parent as Element, 'a')) parent.children[parent.children.indexOf(node)] = zoom(node)
      })
    }

    // The links this function adds itself are finished.
    if (node.tagName === 'a' && node.properties['href'] !== undefined && !node.properties['className']) {
      const href = String(node.properties['href'])
      const target = around.resolve(around.file, href, plain(node))
      if (target.kind === 'broken') problems.push(`${around.file}: the link ${href} is broken: ${target.why}`)
      if (target.kind === 'text') {
        dropped.push(target.why)
        parent.children.splice(index, 1, ...node.children)
        return index
      }
      if (target.kind === 'site' || target.kind === 'out') {
        // A full address in the text has to be the one the link leads to. The name of a file stays.
        if (target.kind === 'site' && /^https?:/i.test(href) && plain(node) === href) node.children = [words(`rubylight.de${target.href}`)]
        node.properties = { href: target.href, ...(target.kind === 'out' ? { rel: ['noopener'] } : {}) }
      }
    }

    const depth = level(node)
    if (depth > 1) node.children.push(element('a', 'here', [words('#')], { href: `#${String(node.properties['id'])}`, ariaHidden: 'true', tabIndex: -1 }))

    const code = node.tagName === 'pre' ? node.children.find((child) => is(child, 'code')) : undefined
    if (is(code)) {
      const text = toString(code).replace(/\n$/, '')
      const language = languageOf(code)
      code.properties = {}
      parent.children[index] = element('div', 'code', [node, element('button', 'take', [words('Copy')], { type: 'button', dataDone: 'Copied' })])
      later.push(async () => void (code.children = await highlight(text, language)))
      return SKIP
    }
    return undefined
  })

  await Promise.all(later.map((work) => work()))
  breaks(tree)
  return { html: String(writer.stringify(tree)), problems, dropped }
}
