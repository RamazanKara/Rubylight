/** Asks the search index and shows what it finds. Pagefind loads only the parts of the index a word needs, all from
 *  this site, and nothing that is typed leaves the browser. */

import { english } from './german.ts'
import { meaning, near, rank, share } from './rank.ts'

interface Part {
  title: string
  url: string
  weighted_locations: { balanced_score: number }[]
}

interface Page {
  url: string
  excerpt: string
  content: string
  meta: Record<string, string>
  anchors: { element: string; text: string }[]
  sub_results: Part[]
}

interface Index {
  init(): Promise<void>
  search(words: string): Promise<{ results: { score: number; data(): Promise<Page> }[] } | null>
}

const folder = '/docs/search/'
/** So many pages are looked at, and so many are shown. */
const considered = 22
const shown = 8

/** Starts the script that comes with the index. */
export async function begin({ createInstance }: { createInstance(options: object): Index }): Promise<Index> {
  const made = createInstance({ basePath: folder, noWorker: true, excerptLength: 26, ranking: { termSimilarity: 1.2, pageLength: 0.6, termFrequency: 0.8, metaWeights: { title: 6, label: 4 } } })
  await made.init()
  return made
}

let index: Promise<Index> | undefined
function load(): Promise<Index> {
  index ??= import(/* @vite-ignore */ `${folder}pagefind.js`).then(begin).catch((error: unknown) => {
    index = undefined
    throw error
  })
  return index
}

function make<K extends keyof HTMLElementTagNameMap>(name: K, className: string, ...inside: (Node | string)[]): HTMLElementTagNameMap[K] {
  const element = document.createElement(name)
  if (className) element.className = className
  element.append(...inside)
  return element
}

/** The index marks what it found with <mark> in otherwise escaped text. Only that tag becomes an element. */
function excerpt(html: string): HTMLElement {
  const line = make('span', 'excerpt')
  const read = document.createElement('textarea')
  for (const [i, piece] of html.split(/<\/?mark>/).entries()) {
    read.innerHTML = piece
    line.append(i % 2 ? make('mark', '', read.value) : read.value)
  }
  return line
}

function link(href: string, title: string, ...more: HTMLElement[]): HTMLElement {
  const element = make('a', '', make('strong', '', title), ...more)
  element.href = href
  return make('li', '', element)
}

/** The parts of a page that say most about the question, by their headings first. */
function partsOf(page: Page, asked: readonly string[]): Part[] {
  const weight = (part: Part) => part.weighted_locations.reduce((sum, { balanced_score }) => sum + balanced_score, 0)
  const parts = page.sub_results.filter(({ url, title }) => url.includes('#') && title !== page.meta['title'])
  const most = Math.max(...parts.map(weight), Number.MIN_VALUE)
  return parts
    .map((part) => ({ part, value: 2 * share(part.title, asked) + weight(part) / most }))
    .filter(({ value }) => value > 0.4)
    .sort((a, b) => b.value - a.value)
    .slice(0, 3)
    .map(({ part }) => part)
}

function result(page: Page, asked: readonly string[]): HTMLElement {
  const { title = '', place = '' } = page.meta
  const parts = partsOf(page, asked)
  const item = link(page.url, title, make('span', 'place', place), excerpt(page.excerpt))
  if (parts.length > 0) {
    const list = make('ul', 'parts', ...parts.map((part) => link(part.url, part.title)))
    list.setAttribute('role', 'list')
    item.append(list)
  }
  return item
}

/** The best pages for a question, and how many there are in all. */
export async function answer(typed: string, index = load()): Promise<{ pages: Page[]; all: number }> {
  const question = english(typed) ?? typed
  const asked = meaning(question)
  const { results } = (await (await index).search(asked.join(' '))) ?? { results: [] }
  const looked = await Promise.all(results.slice(0, considered).map(async ({ score, data }) => ({ score, page: await data() })))
  const candidates = looked.filter(({ page }) => [...page.excerpt.matchAll(/<mark>(.*?)<\/mark>/g)].some(([, word = '']) => asked.some((one) => near(word, one))))
  const order = rank(
    question,
    candidates.map(({ score, page }) => ({
      score,
      title: `${page.meta['title']} ${page.meta['label'] ?? ''}`,
      place: page.meta['place'] ?? '',
      headings: page.anchors.filter(({ element }) => /^h\d$/.test(element)).map(({ text }) => text),
      text: page.content,
    })),
  )
  return { pages: order.slice(0, shown).flatMap((at) => candidates[at]?.page ?? []), all: results.length }
}

/** What the box says to a question in German: the guides are in English, and these are their words for it. */
function told(words: string): HTMLElement | undefined {
  const question = english(words)
  if (!question) return undefined
  const line = make('p', 'hint', 'Die Anleitungen sind auf Englisch. Gesucht wird nach: ', make('strong', '', meaning(question).join(', ')))
  line.lang = 'de'
  return line
}

/** Called each time the box opens; wires it once. */
export function start(box: HTMLDialogElement): void {
  if (box.dataset['ready']) return
  box.dataset['ready'] = 'yes'
  const input = box.querySelector('input')
  const found = box.querySelector<HTMLElement>('[data-found]')
  const status = box.querySelector<HTMLElement>('[data-search-status]')
  if (!input || !found || !status) return
  const atFirst = [...found.childNodes]
  if (navigator.languages.some((one) => one.startsWith('de'))) {
    const line = make('p', 'hint', 'Du kannst auch auf Deutsch suchen: „ruckelt“, „kein Ton“, „unterwegs“.')
    line.lang = 'de'
    atFirst.push(line)
  }
  let latest = 0
  /** What the lines in the box are the answer to. */
  let answered: string | undefined
  /** The line that opens with Enter. The arrow keys move this mark and nothing else: the cursor stays in the field, so every
   *  other key goes on writing there. */
  let marked: HTMLAnchorElement | undefined

  const say = (text: string) => {
    status.textContent = text
  }
  const lines = () => [...found.querySelectorAll<HTMLAnchorElement>('a')]

  function mark(line: HTMLAnchorElement | undefined): void {
    marked?.setAttribute('aria-selected', 'false')
    marked = line
    marked?.setAttribute('aria-selected', 'true')
    if (marked) input?.setAttribute('aria-activedescendant', marked.id)
    else input?.removeAttribute('aria-activedescendant')
  }

  /** Puts something into the box. A screen reader hears its links as the lines of one list that belongs to the field. */
  function show(...content: Node[]): void {
    found?.replaceChildren(...content)
    if (found) found.scrollTop = 0
    const list = found?.querySelector('ul')
    for (const plain of found?.querySelectorAll('ul, li') ?? []) plain.setAttribute('role', 'none')
    list?.setAttribute('role', 'listbox')
    list?.setAttribute('aria-label', 'Guides')
    if (list) list.id = 'search-list'
    input?.setAttribute('aria-expanded', String(Boolean(list)))
    for (const [i, line] of lines().entries()) {
      line.id = `search-line-${i}`
      line.tabIndex = -1
      line.setAttribute('role', 'option')
      line.setAttribute('aria-selected', 'false')
    }
    mark(undefined)
  }

  async function ask(): Promise<void> {
    const words = input?.value.trim() ?? ''
    const mine = ++latest
    if (words.length < 2) {
      show(...atFirst)
      answered = words
      say('')
      return
    }
    try {
      const { pages, all } = await answer(words)
      if (mine !== latest) return
      answered = words
      const note = told(words)
      if (pages.length === 0) {
        show(...(note ? [note] : []), make('p', 'hint', `Nothing found for “${words}”. Fewer or other words may help.`))
        say('Nothing found')
        return
      }
      const asked = meaning(english(words) ?? words)
      show(...(note ? [note] : []), make('ul', 'results', ...pages.map((page) => result(page, asked))))
      mark(lines()[0])
      say(`${all} ${all === 1 ? 'page' : 'pages'} found${all > pages.length ? `, the best ${pages.length} are listed` : ''}`)
    } catch {
      if (mine !== latest) return
      show(make('p', 'hint', 'The search can’t start in this browser. The list of all guides is on the page behind this box.'))
      say('The search can’t start in this browser')
    }
  }

  let pause = 0
  input.addEventListener('input', () => {
    clearTimeout(pause)
    pause = window.setTimeout(ask, 120)
  })

  /** Moves the mark, round and round, and keeps it in sight. */
  function move(by: 1 | -1): void {
    const all = lines()
    const at = marked ? all.indexOf(marked) + by : by === 1 ? 0 : all.length - 1
    mark(all[(at + all.length) % all.length])
    if (!marked || !found) return
    const [line, view] = [marked.getBoundingClientRect(), found.getBoundingClientRect()]
    if (marked === all[0]) found.scrollTop = 0
    else if (line.top < view.top + 12) found.scrollTop += line.top - view.top - 12
    else if (line.bottom > view.bottom - 12) found.scrollTop += line.bottom - view.bottom + 12
  }

  box.addEventListener('keydown', (event) => {
    if (event.isComposing) return
    const { key, ctrlKey, metaKey, shiftKey, altKey } = event
    if ((key === 'ArrowDown' || key === 'ArrowUp') && !altKey) {
      event.preventDefault()
      input.focus()
      move(key === 'ArrowDown' ? 1 : -1)
    } else if (key === 'Enter' && document.activeElement === input) {
      event.preventDefault()
      clearTimeout(pause)
      // the answer to the last letters may still be on its way
      const ready = answered === input.value.trim() ? Promise.resolve() : ask()
      void ready.then(() => marked?.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, ctrlKey, metaKey, shiftKey })))
    } else if (key.length === 1 && key !== ' ' && !ctrlKey && !metaKey && !altKey) input.focus()
  })

  // with the mouse, the line below it is the one that is marked; a list that moves under a resting mouse changes nothing
  found.addEventListener('pointermove', ({ pointerType, movementX, movementY, target }) => {
    const line = (target as HTMLElement).closest('a')
    if (pointerType === 'mouse' && (movementX || movementY) && line && line !== marked) mark(line)
  })
  // a click between the lines leaves the cursor where it is
  box.addEventListener('mousedown', (event) => {
    if (!(event.target as HTMLElement).closest('a, button, input')) event.preventDefault()
  })
  // A result on the page that is already open only scrolls; the box has to go then.
  found.addEventListener('click', (event) => {
    const target = (event.target as HTMLElement).closest('a')
    if (!target) return
    if (event.ctrlKey || event.metaKey || event.shiftKey) input.focus()
    else box.close()
  })

  show(...atFirst)
  if (input.value.trim()) void ask()
  else {
    answered = ''
    void load().catch(() => undefined)
  }
}
