/** The guides as Markdown for AI assistants: the document's words, with links that lead to this site. */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { library, markdownOf } from '../src/docs/index.ts'
import type { Guide } from '../src/docs/library.ts'
import type { Resolve } from '../src/docs/links.ts'
import { plain, plainAddress } from '../src/docs/plain.ts'

const guide = { file: 'docs/a.md', product: 'rubylight', label: 'A', address: '/docs/a/' } satisfies Guide
const resolve: Resolve = (_, href) =>
  href.startsWith('#')
    ? { kind: 'site', href }
    : href === 'b.md'
      ? { kind: 'site', href: '/docs/b/' }
      : href === 'gone.txt'
        ? { kind: 'text', why: 'gone' }
        : { kind: 'out', href }

test('links lead to this site, and pictures and HTML go', () => {
  const text = plain(
    guide,
    '# A\n\n<!-- hidden -->\n![A picture](a.png)\n<p align="center"><a href="b.md">B</a></p>\n\nSee [`b`](b.md), [below](#c), [there](https://example.com/x_(y)) and [gone](gone.txt). Press <kbd>F1</kbd>.\n',
    resolve,
  )
  assert.equal(
    text,
    '# A\n\n[B](https://rubylight.de/docs/b/)\n\nSee [`b`](https://rubylight.de/docs/b/), [below](https://rubylight.de/docs/a/#c), [there](https://example.com/x_(y)) and gone. Press F1.\n\nSource: https://rubylight.de/docs/a/\n',
  )
  assert.equal(plainAddress(guide), '/docs/a.md')
})

test('code stays as it is', () => {
  const code = '```md\n[B](b.md) <br>\n```'
  assert.ok(plain(guide, `# A\n\n${code}\n\nWrite \`<br>\` for a new line.<br>\n`, resolve).includes(`${code}\n\nWrite \`<br>\` for a new line.`))
})

test('no guide keeps a link that only works on GitHub, or a picture', () => {
  for (const guide of library().guides) {
    const text = markdownOf(guide)
      .replaceAll(/^\s*```[\s\S]*?^\s*```/gm, '')
      .replaceAll(/`[^`]+`/g, '')
    assert.doesNotMatch(text, /\]\((?!https?:|mailto:|nightjar:)[^)]*\)|<img|<picture/, guide.file)
  }
})
