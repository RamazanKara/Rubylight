/** The device chooser on /nightjar/: turns the list of links into tabs and shows one device at a time. The address says
 *  which one, as in /nightjar/#fire-tv; without it, the device this browser runs on comes first. */

import type { Visitor } from '@/components/downloads/here.ts'

const likely: Partial<Record<Visitor, string>> = {
  windows: 'windows',
  'windows-arm': 'windows',
  mac: 'mac',
  linux: 'linux',
  'steam-deck': 'steam-deck',
  iphone: 'iphone',
  ipad: 'iphone',
  androidtv: 'android-tv',
  firetv: 'fire-tv',
  lgtv: 'lg',
}
const guess = () => likely[document.documentElement.dataset['visitor'] as Visitor] ?? 'android'

for (const chooser of document.querySelectorAll<HTMLElement>('[data-chooser]')) {
  const list = chooser.querySelector<HTMLElement>('ul')
  const tabs = [...chooser.querySelectorAll<HTMLAnchorElement>('[data-device]')]
  const panels = [...chooser.querySelectorAll<HTMLElement>('[data-panel]')]
  if (!list) continue

  const choose = (id: string) => {
    for (const tab of tabs) {
      const here = tab.dataset['device'] === id
      tab.setAttribute('aria-selected', String(here))
      tab.tabIndex = here ? 0 : -1
    }
    for (const panel of panels) {
      if (panel.id === id) panel.removeAttribute('hidden')
      else panel.setAttribute('hidden', 'until-found')
    }
  }
  const known = (id: string) => panels.some((panel) => panel.id === id)
  const go = (id: string) => {
    choose(id)
    history.replaceState(history.state, '', `#${id}`)
  }

  list.setAttribute('role', 'tablist')
  const upright = matchMedia('(min-width: 1000px)')
  const turn = () => list.setAttribute('aria-orientation', upright.matches ? 'vertical' : 'horizontal')
  upright.addEventListener('change', turn)
  turn()
  for (const tab of tabs) {
    const id = tab.dataset['device'] ?? ''
    tab.parentElement?.setAttribute('role', 'presentation')
    tab.setAttribute('role', 'tab')
    tab.setAttribute('aria-controls', id)
    tab.id = `${id}-tab`
    tab.addEventListener('click', (event) => {
      if (event.ctrlKey || event.metaKey || event.shiftKey) return
      event.preventDefault()
      go(id)
      // Beside the list the device is in view already. Below it, on a phone, the page goes there.
      const panel = panels.find((one) => one.id === id)
      if (panel && panel.getBoundingClientRect().top > innerHeight * 0.6) panel.scrollIntoView()
    })
  }
  for (const panel of panels) {
    panel.setAttribute('role', 'tabpanel')
    panel.addEventListener('beforematch', () => choose(panel.id))
  }
  list.addEventListener('keydown', (event) => {
    const at = tabs.findIndex((tab) => tab === document.activeElement)
    const next = { ' ': at, ArrowDown: at + 1, ArrowRight: at + 1, ArrowUp: at - 1, ArrowLeft: at - 1, Home: 0, End: tabs.length - 1 }[event.key]
    if (at < 0 || next === undefined) return
    event.preventDefault()
    const tab = tabs[(next + tabs.length) % tabs.length]
    // The space bar is a click. The arrows only walk, so the list stays in view with the focus.
    if (event.key === ' ') return tab?.click()
    tab?.focus()
    if (tab?.dataset['device']) go(tab.dataset['device'])
  })

  const asked = () => location.hash.slice(1)
  choose(known(asked()) ? asked() : guess())
  // Hidden until now, so the browser couldn't go there by itself.
  if (known(asked())) panels.find((panel) => panel.id === asked())?.scrollIntoView({ behavior: 'instant' })
  window.addEventListener('hashchange', () => known(asked()) && choose(asked()))
}
