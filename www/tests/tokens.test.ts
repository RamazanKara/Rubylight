/** Some parts of a page keep their own light, whatever theme it is in. src/styles/base.css has to repeat the shared
 *  tokens for them, and those values must not drift apart. Neither must the sky: the engine paints it over the house, and
 *  src/styles/site.css repeats it for all other pages. */
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { heaven } from '../src/engine/mood.ts'

const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
const [tokens, base, site] = [read('../../rust/web/src/styles/tokens.css'), read('../src/styles/base.css'), read('../src/styles/site.css')]

/** What the first rule with this selector sets. */
function values(css: string, selector: string): Map<string, string> {
  const start = css.indexOf(`${selector} {`)
  assert.notEqual(start, -1, `there is no ${selector}`)
  return new Map([...css.slice(start, css.indexOf('}', start)).matchAll(/(--[\w-]+):\s*([^;]+);/g)].map(([, name = '', value = '']) => [name, value]))
}

for (const [part, theme] of [['.in-the-dark', ":root[data-theme='dark']"], ['.in-the-light', ':root']] as const) {
  test(`${part} has the values of its theme`, () => {
    const [own, shared] = [values(base, part), values(tokens, theme)]
    assert.ok(own.size > 10)
    for (const [name, value] of own) assert.equal(value, shared.get(name), `${name} of ${part} in src/styles/base.css`)
  })
}

for (const [theme, day] of [[':root', 1], [":root[data-theme='dark']", 0], [":root[data-theme='system']", 0]] as const) {
  test(`${theme} has the paper sky of the ${day ? 'day' : 'night'}`, () => {
    const own = values(site, theme)
    const { sheets } = heaven({ day, screens: {}, ruby: 1, moon: [0, 0, 1] })
    const painted = Array.from({ length: 4 }, (_, i) => `#${[...sheets.slice(3 * i, 3 * i + 3)].map((part) => Math.round(255 * part).toString(16).padStart(2, '0')).join('')}`)
    assert.deepEqual(['--sky-top', '--sky-high', '--sky-mid', '--sky-low'].map((name) => own.get(name)), painted)
  })
}

test('the small type sizes are the shared ones, for whoever has not chosen larger letters', () => {
  const [own, shared] = [values(site, ':root'), values(tokens, ':root')]
  for (const [name, value] of shared) {
    if (name.startsWith('--text')) assert.equal(`${Number(own.get(name)?.replace('rem', '')) * 16}px`, value, `${name} in src/styles/site.css`)
  }
})
