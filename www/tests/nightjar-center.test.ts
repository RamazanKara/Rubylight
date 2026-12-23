/** The Control Center on /nightjar/ is the app's: its words, its icons, and what stands on which page are read from the
 *  app's own files here. When the app changes, this test says what the picture has to learn. */
import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import { test } from 'node:test'
import { areas, icons, say, type Word } from '../src/components/nightjar/center/app.ts'
import { words } from '../src/components/nightjar/text.ts'

const app = (path: string) => readFileSync(new URL(`../../client/${path}`, import.meta.url), 'utf8')
const res = 'app/src/main/res'

/** <string name="native_on">On</string>, as people read it */
const strings = (folder: string) => {
  const found = new Map<string, string>()
  const place = new URL(`../../client/${res}/${folder}/`, import.meta.url)
  for (const file of readdirSync(place)) {
    for (const [, name = '', value = ''] of readFileSync(new URL(file, place), 'utf8').matchAll(/<string name="([^"]+)"[^>]*>([\s\S]*?)<\/string>/g)) {
      found.set(
        name,
        value
          .replace(/\\(['"])/g, '$1')
          .replaceAll('&amp;', '&')
          .replace(/\s+/g, ' ')
          .trim(),
      )
    }
  }
  return found
}
const said = { en: strings('values'), de: strings('values-de') }
const policy = app('protocol/policy/src/control_center.rs')

const every: Word[] = [
  ...Object.values(say),
  ...areas.flatMap(({ name, tiles, slider, note, rows = [] }) => [
    name,
    ...tiles.map((tile) => tile.name),
    ...(slider ? [slider.name] : []),
    ...(note ? [note.title, note.text] : []),
    ...rows.map((row) => row.name),
  ]),
]

test('every word in the menu is the app’s own, in both languages', () => {
  for (const [id, en, de] of every) {
    const filled = (text: string | undefined) => text?.replace(/%1\$d/, '60')
    assert.equal(en, filled(said.en.get(id)), `${id} in English`)
    assert.equal(de, filled(said.de.get(id)), `${id} in German`)
  }
})

test('every icon is the app’s own', () => {
  for (const [name, path] of Object.entries(icons)) {
    const own = [...app(`${res}/drawable/ic_${name}.xml`).matchAll(/android:pathData="([^"]+)"/g)].map(([, d = '']) => d).join(' ')
    assert.equal(path.replace(/\s+/g, ' ').trim(), own.replace(/\s+/g, ' ').trim(), name)
  }
})

test('the eight areas are the app’s, in its order', () => {
  const order = /ALL[^=]*=\s*\[([^\]]+)\]/
    .exec(policy)?.[1]
    ?.split(',')
    .map((name) => name.replace(/.*::/, '').trim().toLowerCase())
    .filter(Boolean)
  assert.deepEqual(
    areas.map(({ id }) => id),
    order,
  )
  for (const lang of ['en', 'de'] as const) assert.equal(words[lang].center.sections.length, areas.length)
})

test('every tile and row stands on the page the app puts it on', () => {
  // "keyboard" | "overlay" => { Module::Quick }, and the extras: id: "record", module: Module::Clips
  const body = policy.slice(policy.indexOf('pub fn module_of'))
  const extras = policy.slice(policy.indexOf('pub const EXTRAS'))
  const page = (action: string) =>
    [body.slice(0, body.indexOf('\n}')), extras.slice(0, extras.indexOf('];'))]
      .map((part) => part.split(`"${action}"`)[1])
      .map((after) => after && /Module::(\w+)/.exec(after)?.[1]?.toLowerCase())
      .find(Boolean)
  for (const { id, tiles, rows = [] } of areas) for (const entry of [...tiles, ...rows]) assert.equal(page(entry.id), id, entry.id)
})
