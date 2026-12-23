/** The still pictures of the home page: which part of the world each one shows, and where it lies in the window.
 *
 *  The camera never turns, it only moves its lens (src/engine/lens.ts). So one large picture per place, taken from the
 *  same spot, fits every window: the stylesheet moves and scales it to where the live picture has the same things, and
 *  the live picture can take over without a jump. stills.mjs takes the pictures and writes the stylesheet;
 *  tests/stills.test.ts notices when a view has changed since. */

import { readFileSync } from 'node:fs'
import { beside, fit, hung } from '../src/engine/lens.ts'
import { last, plans, seen as viewed, usual } from '../src/engine/places.ts'

const { views } = JSON.parse(readFileSync(new URL('../public/world/stage.json', import.meta.url), 'utf8'))

/** Windows of all shapes. On tall ones the journey's picture has the part of the height that Journey.astro says (--show),
 *  the morning's has all of it. */
const show = ([w, h]) => (w < 700 ? h * 0.56 : Math.min(h * 0.68, h - 320))
const windows = {
  wide: [[1440, 900], [1280, 720], [1920, 1080], [1024, 768], [1366, 650], [2560, 1080], [3440, 1440], [900, 880], [844, 390]],
  tall: [[390, 664], [390, 844], [360, 640], [412, 915], [320, 568], [700, 700], [768, 954], [820, 1180], [744, 1133], [1000, 1300]],
}

/** left, right, bottom, top of what a window shows, one metre in front of the eye */
function seen(view, area, [w, h]) {
  const { span, x, y } = fit(view, area, h / w)
  return [x - span / 2, x + span / 2, y - (span * h) / w / 2, y + (span * h) / w / 2]
}
const join = (all) => [0, 1, 2, 3].map((side) => (side % 2 ? Math.max : Math.min)(...all.map((box) => box[side])))

const place = (name) => plans.findIndex((plan) => plan.place === name)
const journey = (name, stop, shapes, width) => {
  const { wide, tall, moon, tallMoon } = plans[stop]
  return { name, stop, view: viewed(views, plans[stop], !shapes.includes('wide')), area: { wide, tall }, usual, hook: { wide: moon, tall: tallMoon ?? moon }, shapes, width, lights: ['night', 'day'] }
}

/** Every still picture. `width` is how many pixels wide it gets; the first look of the page has a smaller one, too. */
export const frames = [
  { ...journey('hero-wide', 0, ['wide'], 2600), less: 1720, veil: true },
  { ...journey('hero-tall', 0, ['tall'], 1500), less: 1000 },
  journey('house', place('house'), ['wide', 'tall'], 2000),
  journey('living', place('living'), ['wide', 'tall'], 2000),
  journey('bed', place('bed'), ['wide', 'tall'], 2000),
  journey('kitchen', place('kitchen'), ['wide', 'tall'], 2000),
  journey('cabin-wide', place('cabin'), ['wide'], 2000),
  journey('cabin-tall', place('cabin'), ['tall'], 1500),
  journey('train', place('train'), ['wide', 'tall'], 2000),
  { name: 'morning', view: views.house, area: { wide: last.wide.area, tall: last.tall.area }, usual: { wide: last.wide.usual, tall: last.tall.usual }, hook: { wide: last.wide.moon, tall: last.tall.moon }, shapes: ['wide', 'tall'], width: 2000, lights: ['day'] },
].map((frame) => {
  const { view, area, shapes, hook } = frame
  const region = join(shapes.flatMap((shape) => windows[shape].map(([w, h]) => seen(view, area[shape], [w, shape === 'tall' && frame.stop !== undefined ? show([w, h]) : h]))))
  const [left, right] = region
  // the moon and the shade beside the words are where a usual window has them
  const [shape] = shapes
  const aspect = frame.usual[shape]
  const lens = fit(view, area[shape], aspect)
  const x = (share) => (lens.x + (share - 0.5) * lens.span - left) / (right - left)
  return { ...frame, region, moon: hung(lens, aspect, beside(view, area[shape], aspect, hook[shape], aspect)), shade: [x(0.2), x(0.72)] }
})

const round = (value) => String(Number(value.toFixed(5)))

/** How one picture lies in a window of one shape: `a` and `b` say how large a metre is there, as shares of the window's
 *  width and height, whichever is smaller; the rest is the picture's size and place in metres. */
function lies({ view, area, region: [left, right, bottom, top] }, shape) {
  const { span, x, y } = fit(view, [0, 1, 0, 1], 1e6)
  const flat = fit(view, [0, 1, 0, 1], 1e-6)
  const wide = span
  const tall = flat.span * 1e-6
  const [x0, x1, y0, y1] = area[shape]
  return {
    '--a': ((x1 - x0) * 100) / wide,
    '--b': ((y1 - y0) * 100) / tall,
    '--w': right - left,
    '--h': top - bottom,
    '--x': ((x0 + x1) / 2) * 100,
    '--y': ((y0 + y1) / 2) * 100,
    '--l': x - left,
    '--d': y - bottom,
  }
}
const rule = (frame, shape) => `.still.${frame.name} { ${Object.entries(lies(frame, shape)).map(([name, value]) => `${name}: ${round(value)};`).join(' ')} }`

/** src/components/home/stills.css */
export function stylesheet() {
  const of = (shape) => frames.filter(({ shapes }) => shapes.includes(shape)).map((frame) => rule(frame, shape))
  return `/* Written by scene/stills.mjs: where each still picture of the paper house lies in the window. Don't change it by hand. */

/* --s: how large a metre is in this window, as in engine/lens.ts */
img.still {
  --s: min(var(--a) * 1cqw, var(--b) * 1cqh);
  position: absolute;
  left: calc(var(--x) * 1cqw - var(--l) * var(--s));
  bottom: calc(var(--y) * 1cqh - var(--d) * var(--s));
  display: none;
  inline-size: calc(var(--w) * var(--s));
  max-inline-size: none;
  block-size: calc(var(--h) * var(--s));
}

${of('wide').join('\n')}

@media (max-width: 559px), (max-aspect-ratio: 1/1) {
${of('tall').map((line) => `  ${line}`).join('\n')}
}
`
}
