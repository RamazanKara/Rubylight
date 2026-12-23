/** /llms-full.txt: what llms.txt says, and then the guides for players in reading order. The lists of every setting and what is
 *  written for developers would make it three times as long; llms.txt names them. */
import { check, library, markdownOf } from '@/docs/index.ts'
import { llms } from '@/docs/llms.ts'
import text from '@/docs/llms.txt?raw'
import { sections } from '@/docs/places.ts'

const inner = new Set<string | undefined>(sections.filter((section) => 'inner' in section || section.id === 'reference').map(({ id }) => id))

export const GET = async () => {
  await check()
  return new Response(
    [
      llms(text),
      ...library()
        .guides.filter(({ section }) => !inner.has(section))
        .map(markdownOf),
    ].join('\n\n---\n\n'),
    { headers: { 'content-type': 'text/plain; charset=utf-8' } },
  )
}
