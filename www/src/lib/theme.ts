/** Night and day: the switch in the header, the browser's own bar, and everyone who wants to know. */

type Theme = 'dark' | 'light'

const root = document.documentElement
const system = matchMedia('(prefers-color-scheme: dark)')

/** What is on screen now. */
export function theme(): Theme {
  const set = root.dataset['theme']
  return set === 'light' || set === 'dark' ? set : system.matches ? 'dark' : 'light'
}

function tell() {
  const bar = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]')
  if (bar) bar.content = getComputedStyle(root).getPropertyValue('--bg').trim()
  for (const button of document.querySelectorAll<HTMLButtonElement>('[data-theme-switch]')) button.setAttribute('aria-checked', String(theme() === 'light'))
  document.dispatchEvent(new Event('themechange'))
}

function choose(next: Theme) {
  root.dataset['theme'] = next
  try {
    localStorage.setItem('theme', next)
  } catch {
    // a browser that keeps nothing still switches this page
  }
  tell()
}

let latest: ViewTransition | undefined

/** Words and picture change together: the page as it was fades out while the light on the stage comes up. */
function turn(next: Theme) {
  if (!('startViewTransition' in document) || matchMedia('(prefers-reduced-motion: reduce)').matches) return choose(next)
  root.classList.add('turning')
  const mine = (latest = document.startViewTransition(() => choose(next)))
  // a second press ends the first turn, which must not end the second
  const done = () => {
    if (mine === latest) root.classList.remove('turning')
  }
  mine.finished.then(done, done)
  // a page that is left at once skips it
  mine.ready.catch(() => undefined)
}

/** Day instead of night, or night instead of day. */
export const flip = () => turn(theme() === 'dark' ? 'light' : 'dark')

/** Takes over what was chosen on another page. */
function again() {
  try {
    const kept = localStorage.getItem('theme')
    if ((kept === 'light' || kept === 'dark') && kept !== theme()) choose(kept)
  } catch {
    // nothing was kept
  }
}

/** On paper it is always day, and everything that is folded up is open: a closed answer can't be opened there. */
function wirePrint() {
  let was: string | undefined
  let opened: HTMLDetailsElement[] = []
  addEventListener('beforeprint', () => {
    was = root.dataset['theme']
    root.dataset['theme'] = 'light'
    opened = [...document.querySelectorAll<HTMLDetailsElement>('main details:not([open])')]
    for (const part of opened) part.open = true
  })
  addEventListener('afterprint', () => {
    if (was) root.dataset['theme'] = was
    for (const part of opened) part.open = false
  })
}

export function onTheme(call: () => void) {
  document.addEventListener('themechange', call)
}

export function wireThemeSwitch() {
  for (const button of document.querySelectorAll<HTMLButtonElement>('[data-theme-switch]')) {
    button.addEventListener('click', flip)
  }
  system.addEventListener('change', tell)
  // the Back button brings a page as it was left, and a second tab may be open
  addEventListener('pageshow', (event) => {
    if (event.persisted) again()
  })
  addEventListener('storage', (event) => {
    if (event.key === 'theme') again()
  })
  wirePrint()
  tell()
}
