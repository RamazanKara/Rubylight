/** The answers outside the guides that the help search knows too: every card and device on /works/, and the steps on the
 *  PC. Each one is a record of its own and leads straight to its place. */

import { pcText } from '../components/downloads/pc-text.ts'
import { plain, topics } from '../data/works.ts'
import { to } from '../i18n/routes.ts'
import { shared } from '../i18n/shared.ts'

export interface Answer {
  address: string
  title: string
  /** The page it stands on. */
  place: string
  html: string
  /** Other words for its title. */
  label?: string
}

/** Names people type that the answers themselves don't use. */
const also: Readonly<Record<string, string>> = {
  'android-tv': 'A Chromecast with Google TV and an NVIDIA Shield TV count as well.',
  'fire-tv': 'This is for the Fire TV Stick (Firestick), the Cube and TVs with Fire TV.',
  'hdr-greyed-out': 'This is for games in which HDR is greyed out.',
}

const lines = (tag: 'p' | 'li', texts: readonly (string | undefined)[]) => texts.map((text) => (text ? `<${tag}>${text}</${tag}>` : '')).join('')

const works = topics.map(({ id, name, verdict, short, steps, notes = [] }): Answer => {
  const todo = [...steps, ...notes].map(({ en, code, copy }) => [en, code?.en, copy].filter(Boolean).join(' '))
  return { address: to('works', 'en', id), title: name.en, place: shared.en.nav.works, html: plain(lines('p', [verdict?.en, short.en, also[id]]) + lines('li', todo)) }
})

/** What a step on /pc/ says, whatever its parts are called there: everything but the words of its pictures. */
const beside = new Set(['title', 'picture', 'window', 'form', 'screen', 'note', 'tag', 'code', 'app', 'publisher', 'run', 'dont', 'label'])
function sentences(step: unknown): string[] {
  if (typeof step === 'string') return [step]
  return step && typeof step === 'object' ? Object.entries(step).flatMap(([key, inner]) => (beside.has(key) ? [] : sentences(inner))) : []
}

const { title: place, open, setup, change, account, device, pair, play, dark } = pcText.en
const pc = [
  // the question people type is the headline of the window they see
  { id: 'open', step: open, label: open.dialog.title },
  { id: 'setup', step: setup },
  { id: 'switching', step: change },
  { id: 'account', step: account },
  { id: 'device', step: device },
  { id: 'pair', step: pair },
  { id: 'play', step: play },
  { id: 'monitors', step: dark },
].map(({ id, step, label = '' }): Answer => ({ address: to('pc', 'en', id), title: step.title, place, html: lines('p', [label, ...sentences(step)]), label }))

export const answers: readonly Answer[] = [...works, ...pc]
