/** The guides as plain Markdown for AI assistants (llmstxt.org): each one under its own address with .md at the end, and those
 *  for players together in /llms-full.txt. The words are the document's. Its links lead to this site, as on the page, and what only
 *  serves the eye (pictures, comments, HTML around a text) is left out. */

import type { Guide } from './library.ts'
import type { Resolve } from './links.ts'

const site = 'https://rubylight.de'

/** Changes a text but leaves its blocks of code as they are. */
function besidesBlocks(text: string, change: (part: string) => string): string {
  let fence = ''
  const parts: { code: boolean; lines: string[] }[] = []
  for (const line of text.split('\n')) {
    const mark = /^\s*(`{3,}|~{3,})/.exec(line)?.[1] ?? ''
    const code = Boolean(fence || mark)
    if (!fence) fence = mark
    else if (mark.startsWith(fence) && line.trim() === mark) fence = ''
    if (parts.at(-1)?.code === code) parts.at(-1)?.lines.push(line)
    else parts.push({ code, lines: [line] })
  }
  return parts.map(({ code, lines }) => (code ? lines.join('\n') : change(lines.join('\n')))).join('\n')
}

/** The same for `code` in a line. */
const besidesCode = (text: string, change: (part: string) => string) =>
  text
    .split(/(`+[^`]+`+)/)
    .map((part, i) => (i % 2 ? part : change(part)))
    .join('')

/** The address of a guide's Markdown. */
export const plainAddress = (guide: Guide) => guide.address.replace(/\/$/, '.md')

export function plain(guide: Guide, markdown: string, resolve: Resolve): string {
  const lead = (href: string, words: string) => {
    const target = resolve(guide.file, href, words)
    if (target.kind === 'out') return target.href
    return target.kind === 'site' ? site + (target.href.startsWith('#') ? guide.address + target.href : target.href) : undefined
  }
  const text = besidesBlocks(markdown.replaceAll('\r\n', '\n').replaceAll(/<!--[\s\S]*?-->/g, ''), (part) =>
    besidesCode(
      part,
      (words) =>
        words
          .replaceAll(/\[?!\[[^\]]*\]\([^)]*\)(?:\]\([^)]*\))?/g, '')
          .replaceAll(/<(picture|video)[\s\S]*?<\/\1>|<img[^>]*>/g, '')
          .replaceAll(/<a\s[^>]*?href="([^"]+)"[^>]*>([\s\S]*?)<\/a>/g, '[$2]($1)')
          .replaceAll(/<\/?(?:a|p|div|sub|sup|details|summary|br|b|strong|em|i|span|kbd)(?:\s[^>]*)?\/?>/g, ''),
      // a link's own words may hold code
    ).replaceAll(/\[((?:[^\][]|\\.)+)\]\(([^()\s]+(?:\([^()\s]*\)[^()\s]*)?)(?:\s+"[^"]*")?\)/g, (_, words: string, href: string) => {
      const address = lead(href, words)
      return address ? `[${words}](${address})` : words
    }),
  )
  return `${text.replaceAll(/\n{3,}/g, '\n\n').trim()}\n\nSource: ${site}${guide.address}\n`
}
