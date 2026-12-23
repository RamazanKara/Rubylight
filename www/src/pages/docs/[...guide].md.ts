/** One guide as Markdown, for AI assistants. */
import type { APIRoute } from 'astro'
import { check, library, markdownOf } from '@/docs/index.ts'
import type { Guide } from '@/docs/library.ts'

export async function getStaticPaths() {
  await check()
  return library().guides.map((guide) => ({ params: { guide: guide.address.replace(/^\/docs\/|\/$/g, '') }, props: { guide } }))
}

export const GET: APIRoute<{ guide: Guide }> = ({ props }) => new Response(markdownOf(props.guide), { headers: { 'content-type': 'text/markdown; charset=utf-8' } })
