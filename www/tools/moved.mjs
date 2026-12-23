/** Makes the small pages that stay at the project's addresses from before rubylight.de: node tools/moved.mjs [build] [folder],
 *  normally as npm run moved. They lead to the new pages. The installer, the app stores, old release notes and other people's
 *  sites link to the old ones for good, so GitHub Pages goes on answering there:
 *  - moved/rubylight is ramazankara.github.io/Rubylight/, put online by .github/workflows/www.yml,
 *  - moved/nightjar is ramazankara.github.io/nightjar/, put online by hand (README.md).
 *  Every page is checked against the finished build, so a page that is renamed later stops here instead of ending in a 404. */

import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { links } from '../src/data/links.ts'
import { elements } from './site.mjs'

const home = 'https://rubylight.de'
const github = links.host

/** The guides the old site had, all under the names they still have. */
const guides =
  'ai-troubleshooting api architecture beam-racing-pyrowave browser-guests building butterpollo-cpp code-map code-signing-policy configuration ' +
  'control-messages controllers dualsense-haptics everyday-use features frame-warp getting-started hardware-matrix hardware-metrics ' +
  'internet-play mcp-computer-use microphone multiclient native-api network-path nucleus-coop nvenc performance performance-post-800 ' +
  'picture-and-smoothness play-anywhere play-together privacy quick-sync troubleshooting usb-forwarding virtual-mouse webhooks webrtc ' +
  'workstation-mode'

/** Documents the old site showed too. They are for the people who build the programs, and stay on GitHub now. */
const kept = ['docs/b2-slice-delivery', 'docs/code-signing', 'docs/timing-record', 'rust/PERFORMANCE', 'rust/PERFORMANCE_WORK', 'rust/RELEASE_NOTES_OLD', 'rust/performance/2026-10']

/** Others rely on finding these texts at the old address: Google Play, the code signing service, installers that are out there. */
const whole = new Set(['docs/privacy.html', 'docs/code-signing-policy.html', 'privacy.html'])

const downloads = { install: '#nightjar', ios: '#iphone', macos: '#mac', verify: '#check' }
const privacy = { stream: '#network-connections', device: '#what-stays-on-your-device', network: '#network-connections', reports: '#sharing-a-problem-or-crash-report', deletion: '#backups-and-deletion', website: '/privacy/' }

/** For each old page the new address, and where its sections went if they aren't there under the same name.
 * @type {Record<string, Record<string, [string, Record<string, string>?]>>} */
export const moved = {
  rubylight: {
    'index.html': ['/', { film: '/#apps', install: '/download/', nightjar: '/nightjar/', performance: '/#one-picture', tour: '/#apps', users: '/#voices', workstation: '/#kitchen-table' }],
    'docs/index.html': ['/docs/'],
    ...Object.fromEntries(guides.split(' ').map((name) => [`docs/${name}.html`, [`/docs/${name}/`]])),
    'rust/index.html': ['/docs/developer-guide/'],
    'rust/RELEASE_NOTES.html': ['/releases/'],
    'rust/THIRD_PARTY.html': ['/docs/third-party/'],
    ...Object.fromEntries(kept.map((name) => [`${name}.html`, [`${github}/blob/main/${name}.md`]])),
  },
  nightjar: {
    'index.html': ['/nightjar/', { demo: '#center', features: '/features/', setup: '#get' }],
    'de/index.html': ['/de/nightjar/', { demo: '#center', features: '/de/features/', setup: '#get' }],
    'download.html': ['/download/', downloads],
    'de/download.html': ['/de/download/', downloads],
    'docs.html': ['/docs/nightjar/', { contribute: '#contributing', help: '#troubleshooting', play: '#everyday-use', start: '#get-started' }],
    'devices.html': ['/docs/nightjar/devices/'],
    'privacy.html': ['/docs/nightjar/privacy/', privacy],
  },
}

const words = {
  en: { gone: 'This page has moved', now: 'It is now at', away: 'rubylight.de doesn’t answer at the moment. Try it again in a few minutes, or go to' },
  de: { gone: 'Diese Seite ist umgezogen', now: 'Du findest sie jetzt unter', away: 'rubylight.de antwortet gerade nicht. Versuch es in ein paar Minuten noch einmal, oder geh zu' },
}

const style =
  ':root{color-scheme:light dark}body{max-width:42rem;margin:0 auto;padding:clamp(2rem,9vh,6rem) 1.25rem;font:1.0625rem/1.6 system-ui,sans-serif;overflow-wrap:anywhere}h1{line-height:1.2}main{margin-top:3rem;border-top:1px solid;padding-top:1rem}table{display:block;overflow-x:auto}.away{display:none}.off .away{display:block}'

/** Asks whether the new address answers before it sends anybody there, because rubylight.de runs on one small server. */
const script = (to, sections) =>
  `const to=${JSON.stringify(to)},moved=${JSON.stringify(sections)};fetch('${home}/health',{cache:'no-store',signal:AbortSignal.timeout?.(6000)}).then(a=>a.ok?location.replace(moved[location.hash.slice(1)]??to+location.hash):Promise.reject()).catch(()=>document.documentElement.classList.add('off'))`

const escaped = (text) => text.replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;')

/** The page for one old address. `source` is the new page, `text` its guide if that has to be readable here too. */
function page({ lang, to, sections, source, text }) {
  const say = words[lang]
  const own = to.startsWith(home)
  const tags = elements(source ?? '').filter(({ name, attributes: a }) => name === 'meta' && (a.property?.startsWith('og:') || /^(description|twitter:.+)$/.test(a.name ?? '')))
  const title = elements(source ?? '').find(({ name }) => name === 'title')?.text ?? say.gone
  const instead = elements(source ?? '').find(({ name, text }) => name === 'a' && text.trim() === 'This guide on GitHub')?.attributes.href ?? (to.includes('/download/') ? `${github}/releases/latest` : github)
  return `<!doctype html>
<html lang="${lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escaped(title)}</title>
${tags.map(({ attributes }) => `<meta ${Object.entries(attributes).map(([name, value]) => `${name}="${escaped(value)}"`).join(' ')}>\n`).join('')}<link rel="canonical" href="${to}">
<noscript><meta http-equiv="refresh" content="0; url=${to}"></noscript>
<script>${own ? script(to, sections) : `location.replace(${JSON.stringify(to)})`}</script>
<style>${style}</style>
</head>
<body>
<h1>${say.gone}</h1>
<p>${say.now} <a href="${to}">${to.replace('https://', '')}</a>.</p>
<p class="away">${say.away} <a href="${instead}">GitHub</a>.</p>
${text ? `<main>\n${text}\n</main>\n` : ''}</body>
</html>
`
}

const missing = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>This page doesn’t exist</title>
<style>${style}</style>
</head>
<body>
<h1>This page doesn’t exist</h1>
<p>Start at <a href="${home}/">rubylight.de</a>, or look through the guides: <a href="${home}/docs/">Rubylight</a>, <a href="${home}/docs/nightjar/">Nightjar</a>.</p>
</body>
</html>
`

/** A guide's text, to be read without the site around it. */
function guide(html) {
  const heading = elements(html).find(({ name }) => name === 'h1')?.text.trim()
  const text = /<article class="guide-text"[^>]*>([\s\S]*?)<\/article>/.exec(html)?.[1]
  if (!heading || !text) throw new Error('This page has no guide in it')
  return `<h1>${escaped(heading)}</h1>\n${text.trim().replaceAll(/<a class="here"[\s\S]*?<\/a>/g, '').replaceAll(/ data-astro-cid-\w+(="")?/g, '').replaceAll(/(href|src)="\/(?!\/)/g, `$1="${home}/`)}`
}

export function makeMoved(build, folder) {
  rmSync(folder, { recursive: true, force: true })
  const read = (address) => {
    try {
      return readFileSync(join(build, address, 'index.html'), 'utf8')
    } catch {
      throw new Error(`An old address leads to ${address}, which isn't there. Correct it in tools/moved.mjs.`)
    }
  }
  const write = (file, content) => {
    mkdirSync(dirname(join(folder, file)), { recursive: true })
    writeFileSync(join(folder, file), content)
  }
  /** Each version had a section in the long document and has a page of its own now. */
  const versions = join(build, 'releases/rubylight')
  const notes = existsSync(versions) ? Object.fromEntries(readdirSync(versions).map((version) => [`new-in-${version.replaceAll('.', '')}`, `/releases/rubylight/${version}/`])) : {}
  let pages = 0
  for (const [site, list] of Object.entries(moved)) {
    for (const [file, [address, sections = {}]] of Object.entries(list)) {
      const own = address.startsWith('/')
      const source = own ? read(address) : undefined
      const targets = Object.fromEntries(Object.entries(file === 'rust/RELEASE_NOTES.html' ? notes : sections).map(([old, now]) => [old, now.startsWith('#') ? address + now : now]))
      for (const target of Object.values(targets)) {
        const [path, id] = target.split('#')
        if (id && !elements(read(path)).some(({ attributes }) => attributes.id === id)) throw new Error(`An old address leads to ${target}, and there is no “${id}” on that page. Correct it in tools/moved.mjs.`)
        read(path)
      }
      write(`${site}/${file}`, page({
        lang: file.startsWith('de/') ? 'de' : 'en',
        to: own ? home + address : address,
        sections: Object.fromEntries(Object.entries(targets).map(([old, now]) => [old, home + now])),
        source,
        text: whole.has(file) ? guide(source) : undefined,
      }))
      pages++
    }
    write(`${site}/404.html`, missing)
  }
  // Nightjar's branch also holds the Flatpak and webOS repositories. This is the Flatpak one's icon, and GitHub must publish
  // everything there as it is.
  write('nightjar/.nojekyll', '')
  cpSync(fileURLToPath(new URL('../../client/site/assets/launcher.png', import.meta.url)), join(folder, 'nightjar/assets/launcher.png'))
  return pages
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [build = 'dist', folder = 'moved'] = process.argv.slice(2)
  console.log(`${makeMoved(build, folder)} old addresses lead to the new site`)
}
