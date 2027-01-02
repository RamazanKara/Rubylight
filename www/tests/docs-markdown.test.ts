/** From a document to the text of a page. */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { Target } from '../src/docs/links.ts'
import { read, summary, write } from '../src/docs/markdown.ts'

const ids = (markdown: string) => read(markdown).headings.map(({ id }) => id)

async function page(markdown: string, links: Record<string, Target> = {}) {
  const { html, problems, dropped } = await write(read(markdown), {
    file: 'docs/test.md',
    resolve: (_from, href) => links[href] ?? { kind: 'out', href },
    find: (_from, address) => (address.includes('gone') ? undefined : address),
    picture: async (file) => ({ src: `/docs/media/${file}`, width: 1200, height: 600 }),
  })
  return { html: html.trim(), problems, dropped }
}

test('headings get the ids GitHub gives them', () => {
  assert.deepEqual(ids('# T\n\n## October 26: 3.0.0-rc.2 against the published numbers\n\n## What\'s new\n\n## App × device overrides\n\n### `code` and [a link](x.md)\n\n## Ü ä — and _this_'), [
    'october-26-300-rc2-against-the-published-numbers',
    'whats-new',
    'app--device-overrides',
    'code-and-a-link',
    'ü-ä--and-this',
  ])
  assert.deepEqual(ids('# Same\n\n## Same\n\n## Same\n\n```md\n## not a heading\n```\n'), ['same-1', 'same-2'], 'the title counts, code doesn’t')
})

test('former names of a heading stay reachable and move into it', async () => {
  const document = read('# T\n\n<a id="kept"></a>\n<a name="older"></a>\n\n## Now\n\ntext')
  assert.ok(document.ids.has('kept') && document.ids.has('older') && document.ids.has('now'))
  const { html } = await page('# T\n\n<a id="kept"></a>\n\n## Now\n\ntext')
  assert.match(html, /^<h2 id="now"><span id="kept"><\/span>Now/)
})

test('the title, the breadcrumb and the lists of links around a document go', () => {
  const { title, tree, headings } = read('# The `real` title\n\n[Docs](README.md) › [Guides](README.md#guides) · [Next](next.md)\n\nOn this page: [One](#one) · [Two](#two)\n\nFirst words, with [a link](#one) in them.\n\n## One\n\n## Two\n\nEnd.\n\n[Back](README.md) · [Next](next.md)\n')
  assert.equal(title, 'The real title')
  assert.deepEqual(headings.map(({ text }) => text), ['One', 'Two'])
  assert.equal(summary(tree), 'First words, with a link in them.')
  const text = JSON.stringify(tree)
  for (const gone of ['Docs', 'Guides', 'Next', 'Back', 'On this page']) assert.equal(text.includes(gone), false, gone)
  assert.ok(text.includes('End.'))
})

test('placeholders in angle brackets stay, comments and scripts go', async () => {
  const { html } = await page('# T\n\nRun adb -s <device> shell, or <your-pc>/x.\n\n<!-- a note -->\n\nA <b>bold</b><br>word <script>alert(1)</script>')
  assert.match(html, /adb -s &#x3C;device> shell, or &#x3C;your-pc>\/x\./)
  assert.match(html, /<b>bold<\/b><br>word/)
  assert.doesNotMatch(html, /a note|<script/)
})

test('nothing in the documents can bring its own look or behaviour', async () => {
  const { html } = await page('# T\n\n<p align="center" style="color:red" onclick="x()">Hi</p>')
  assert.equal(html, '<p>Hi</p>')
})

test('quotes, dots and dashes stay as they were typed', async () => {
  const { html } = await page('# T\n\nSay "yes" -- or \'no\'... (c)')
  assert.equal(html, '<p>Say "yes" -- or \'no\'... (c)</p>')
})

test('links are led on, closed or reported', async () => {
  const { html, problems, dropped } = await page('# T\n\nSee [a](a.md), [b](https://example.com), [c](x.rs) and [d](gone.md).', {
    'a.md': { kind: 'site', href: '/docs/a/' },
    'x.rs': { kind: 'text', why: 'there is no docs/x.rs' },
    'gone.md': { kind: 'broken', why: 'there is no docs/gone.md' },
  })
  assert.match(html, /See <a href="\/docs\/a\/">a<\/a>, <a href="https:\/\/example\.com" rel="noopener">b<\/a>, c and /)
  assert.deepEqual(problems, ['docs/test.md: the link gone.md is broken: there is no docs/gone.md'])
  assert.deepEqual(dropped, ['there is no docs/x.rs'])
})

test('an address in the text is the one its link leads to; the name of a file stays', async () => {
  const old = 'https://github.com/RamazanKara/Rubylight/blob/main/docs/a.md'
  const { html } = await page(`# T\n\n${old} and [a.md](a.md)`, { [old]: { kind: 'site', href: '/docs/a/' }, 'a.md': { kind: 'site', href: '/docs/a/' } })
  assert.equal(html.replaceAll('<wbr>', ''), '<p><a href="/docs/a/">rubylight.de/docs/a/</a> and <a href="/docs/a/">a.md</a></p>')
})

test('notes, tips and warnings', async () => {
  const { html } = await page('# T\n\n> [!CAUTION]\n> Take care.\n\n> just a quotation\n')
  assert.match(html, /<div class="alert careful" role="note"><p class="kind">Careful<\/p>\s*<p>Take care\.<\/p>\s*<\/div>/)
  assert.match(html, /<blockquote>\s*<p>just a quotation<\/p>/)
})

test('a badge another site draws stands there in words', async () => {
  const { html, problems } = await page('# T\n\nText <a href="https://example.com/"><img src="https://img.shields.io/github/v/release/a/b?label=x" alt="Newest beta"></a> here')
  assert.match(html, /<a href="https:\/\/example\.com\/"[^>]*>.*Newest beta.*<\/a>/)
  assert.doesNotMatch(html, /img\.shields\.io/)
  assert.deepEqual(problems, [])
})

test('pictures from Markdown and HTML get their size and lead to the large version', async () => {
  const { html, problems } = await page('# T\n\n![A menu](a.webp)\n\nText <img src="b.webp" width="300" alt="Small"> here\n\n![](c.webp)\n\n![x](gone.webp)')
  assert.match(html, /<figure><a class="zoom" href="\/docs\/media\/a\.webp"><img src="\/docs\/media\/a\.webp" alt="A menu" width="1200" height="600" loading="lazy" decoding="async"><\/a><\/figure>/)
  assert.match(html, /alt="Small" width="300" height="150"/)
  assert.deepEqual(problems.sort(), ['docs/test.md: the picture c.webp has no description', 'docs/test.md: the picture gone.webp doesn’t exist'])
})

test('a picture with a dark twin shows the one that fits the theme', async () => {
  const { html } = await page('# T\n\n<picture><source media="(prefers-color-scheme: dark)" srcset="night.webp"><img src="day.webp" alt="The page"></picture>')
  assert.match(html, /<span class="by-day">.*day\.webp.*<\/span><span class="by-night">.*night\.webp.*<\/span>/)
})

test('code keeps its text, gets colours for both themes and a button', async () => {
  const { html } = await page('# T\n\n```json\n{"a": 1}\n```\n\n```\n<device> "x"...\n```')
  assert.match(html, /<div class="code"><pre><code>.*<\/code><\/pre><button class="take" type="button" data-done="Copied">Copy<\/button><\/div>/s)
  assert.doesNotMatch(html, /style=/)
  assert.match(html, /&#x3C;device> "x"\.\.\./)
})

test('a long path may go on in the next line after a slash, short words and code blocks stay whole', async () => {
  const { html } = await page('# T\n\nSee `rust/host/stream/src/internet_play.rs`, `PowerManager.isPowerSaveMode()`, https://localhost:47990/api/work and and/or.\n\n```\nrust/host/stream/src/internet_play.rs\n```')
  assert.match(html, /<code>rust\/<wbr>host\/<wbr>stream\/<wbr>src\/<wbr>internet_<wbr>play\.rs<\/code>, <code>PowerManager\.<wbr>isPowerSaveMode\(\)<\/code>, <a[^>]*>https:\/\/localhost:47990\/<wbr>api\/<wbr>work<\/a> and and\/or\./)
  assert.match(html, /<pre><code>rust\/host\/stream\/src\/internet_play\.rs<\/code>/)
})

const grid = (rows: readonly string[][]) => rows.map((row, at) => `| ${row.join(' | ')} |${at === 0 ? `\n|${' --- |'.repeat(row.length)}` : ''}`).join('\n')

test('tables scroll in themselves; one with sentences can be read as a list', async () => {
  const numbers = await page(`# T\n\n${grid([['Mode', 'p50', 'p95', 'p99'], ['1080p', '1.2', '1.5', '1.9'], ['4K', '3.1', '3.5', '4.4']])}`)
  assert.match(numbers.html, /<div class="table[^"]*"><table>/)
  assert.doesNotMatch(numbers.html, /stacks/)
  const sentence = 'A longer explanation of what this does and when you would want to use it. '.repeat(3)
  const { html } = await page(`# T\n\n${grid([['Name', 'Kind', 'What it does', 'When to use it', 'Cost'], ['one', 'a', sentence, sentence, sentence], ['two', 'b', sentence, sentence, sentence]])}`)
  assert.match(html, /<div class="table stacks spread"><table role="table">/)
  assert.match(html, /<td [^>]*role="cell" data-label="Kind"/)
  assert.match(html, /<th[^>]*scope="col"[^>]*role="columnheader"/)
})

test('pictures set side by side with a table become figures', async () => {
  const { html } = await page('# T\n\n<table><tr><td><img src="a.webp" alt="A"><br><sub>First</sub></td><td><img src="b.webp" alt="B"><br><sub>Second</sub></td></tr></table>')
  assert.match(html, /<div class="gallery"><figure>.*a\.webp.*<figcaption>First<\/figcaption><\/figure><figure>.*<figcaption>Second<\/figcaption><\/figure><\/div>/)
})

test('a summary ends with a sentence, or says that it goes on', () => {
  const first = 'This is a first sentence that is long enough to count.'
  assert.equal(summary(read(`# T\n\n${first} ${'And here follows a second one that is far too long to fit into the space there is, '.repeat(3)}`).tree), first)
  assert.match(summary(read(`# T\n\n${'word '.repeat(60)}`).tree), /^(word )+…$/)
  assert.equal(summary(read('- **A list comes first.**\n- Then more of it\n\nWords at the end that are long enough too.', true).tree), 'A list comes first.')
})
