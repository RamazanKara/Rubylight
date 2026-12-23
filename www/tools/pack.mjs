/** Gets a finished build ready for the web server: node tools/pack.mjs <build> <folder for policy.conf>
 *  - every text file also in brotli and gzip, so that nothing has to be compressed while visitors wait,
 *  - each file's time made from its content. nginx makes ETags from time and size: a page that didn't change keeps its ETag from
 *    one build to the next, and one that changed without changing its size gets a new one,
 *  - the content security policy with the fingerprints of the pages' own small scripts and styles. */

import { createHash } from 'node:crypto'
import { cp, readFile, utimes, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'
import { brotliCompress, constants, gzip } from 'node:zlib'
import { elements, list, policy } from './site.mjs'

const text = /\.(html|css|js|json|xml|txt|md|svg|webmanifest|bin)$/

const forms = {
  br: (data) => promisify(brotliCompress)(data, { params: { [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_LGWIN]: 24, [constants.BROTLI_PARAM_SIZE_HINT]: data.length } }),
  gz: (data) => promisify(gzip)(data, { level: 9 }),
}

/** Seconds since 1970 out of a file's content; always below 2^31, so that every file system can hold it. */
const time = (data) => createHash('sha256').update(data).digest().readUInt32BE() >>> 1

export async function pack(build, server) {
  await cp(fileURLToPath(new URL('../src/data/releases.json', import.meta.url)), join(build, 'data/releases.json'))
  const files = list(build)
  // An SVG opened by itself is a page too, and its styles need a fingerprint as well.
  const pages = await Promise.all(files.filter((file) => /\.(html|svg)$/.test(file)).map(async (file) => elements(await readFile(join(build, file), 'utf8'))))
  const rule = policy(pages, files)
  if (rule.length > 3000) throw new Error(`The security policy has grown to ${rule.length} characters: too many different inline scripts or styles.`)
  await writeFile(join(server, 'policy.conf'), `# Made by tools/pack.mjs from the finished pages.\nadd_header Content-Security-Policy "${rule}" always;\n`)

  const store = async (path, data) => {
    await writeFile(path, data)
    await utimes(path, time(data), time(data))
  }
  let before = 0
  let after = 0
  await Promise.all(
    files.map(async (file) => {
      const path = join(build, file)
      const data = await readFile(path)
      await utimes(path, time(data), time(data))
      if (!text.test(file)) return
      before += data.length
      for (const [ending, squeeze] of Object.entries(forms)) {
        const small = await squeeze(data)
        if (small.length < data.length) await store(`${path}.${ending}`, small)
        if (ending === 'br') after += Math.min(small.length, data.length)
      }
    }),
  )
  return { files: files.length, before, after, rule }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [build, server] = process.argv.slice(2)
  if (!build || !server) throw new Error('usage: node tools/pack.mjs <build> <folder for policy.conf>')
  const { files, before, after, rule } = await pack(build, server)
  console.log(`${files} files, text ${Math.round(before / 1000)} KB, with brotli ${Math.round(after / 1000)} KB\n${rule}`)
}
