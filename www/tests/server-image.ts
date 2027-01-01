/** Tries the finished container with real requests: SITE_IMAGE=<name:tag> node --test tests/server-image.ts
 *  The containers run the way deploy/compose.yaml runs them. Another one plays GitHub, on a network that only they share, so
 *  the real one is never asked. Everything made here is removed at the end. */

import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { type IncomingHttpHeaders, request } from 'node:http'
import { connect } from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, extname, join } from 'node:path'
import { after, before, test } from 'node:test'
import { setTimeout as sleep } from 'node:timers/promises'
import { brotliDecompressSync, gunzipSync } from 'node:zlib'
import { lists, read } from '../deploy/releases.js'
import type { Product } from '../src/data/releases.ts'

const image = process.env['SITE_IMAGE'] ?? ''
assert.ok(image, 'SITE_IMAGE has to name the image')

const all = `rl-www-test-${process.pid}`
const folder = mkdtempSync(join(tmpdir(), 'site-'))
const sample = JSON.parse(readFileSync(new URL('./releases-sample.json', import.meta.url), 'utf8')) as Record<Product, unknown[]>

/** What GitHub answers to each of the containers. "busy" gets a 403 instead, "gone" a 404. */
const answers: Record<string, (product: Product) => string> = {
  good: (product) => JSON.stringify(sample[product]),
  page: () => '<!doctype html><title>Unicorn!</title>',
  empty: () => '[]',
  half: (product) => JSON.stringify(sample[product]).slice(0, 700),
}
const bad = ['page', 'empty', 'half', 'gone', 'busy']

const github = `
daemon off;
events {}
http {
  log_format asked '$uri $status "$http_user_agent" "$http_if_none_match"';
  access_log /dev/stdout asked;
  default_type application/json;
  server {
    listen 8080;
    root /github;
    location /busy/ {
      add_header X-RateLimit-Remaining 0 always;
      add_header X-RateLimit-Reset ${Math.round(Date.now() / 1000) + 3600} always;
      return 403 '{"message":"API rate limit exceeded"}';
    }
  }
}
`

const docker = (...args: string[]) => execFileSync('docker', args, { encoding: 'utf8' }).trim()
const inside = (container: string, ...command: string[]) => docker('exec', `${all}-${container}`, ...command)
const logs = (container: string) => {
  const { stdout, stderr } = spawnSync('docker', ['logs', `${all}-${container}`], { encoding: 'utf8' })
  return stdout + stderr
}

async function until(what: string, check: () => boolean | Promise<boolean>) {
  for (const end = Date.now() + 30_000; !(await check()); await sleep(200)) if (Date.now() > end) throw new Error(`waited in vain: ${what}`)
}

function store(name: string, content: string) {
  mkdirSync(dirname(join(folder, name)), { recursive: true })
  writeFileSync(join(folder, name), content)
}

/** One of the image's own files with these values changed. */
function altered(file: string, changes: Record<string, string>) {
  let text = docker('run', '--rm', image, 'cat', `/etc/site/${file}`)
  for (const [from, to] of Object.entries(changes)) {
    assert.ok(text.includes(from), `${file} has no “${from}” any more`)
    text = text.replace(from, to)
  }
  store(file, text)
  return ['-v', `${join(folder, file)}:/etc/site/${file}:ro`]
}

const start = (container: string, ...args: string[]) =>
  docker('run', '-d', '--name', `${all}-${container}`, '--read-only', '--cap-drop', 'ALL', '--security-opt', 'no-new-privileges', '--memory', '256m', '--pids-limit', '32', ...args, image)

interface Answer {
  status: number
  headers: IncomingHttpHeaders
  body: Buffer
}

const ports = new Map<string, number>()
const port = (container: string) => ports.get(container) ?? Number(ports.set(container, Number(docker('port', `${all}-${container}`, '8080').split(':').pop())).get(container))

/** One request, sent as it is and with the answer as it came: no redirect followed, nothing unpacked. */
function ask(path: string, headers: Record<string, string> = {}, method = 'GET', container = 'good'): Promise<Answer> {
  return new Promise((resolve, reject) => {
    request({ host: '127.0.0.1', port: port(container), path, method, headers }, (answer) => {
      const parts: Buffer[] = []
      answer.on('data', (part: Buffer) => parts.push(part))
      answer.on('end', () => resolve({ status: answer.statusCode ?? 0, headers: answer.headers, body: Buffer.concat(parts) }))
    })
      .on('error', reject)
      .end()
  })
}

/** Every file of the site, as its address. */
let files: string[] = []
const first = (end: string) => files.find((file) => file.endsWith(end)) ?? assert.fail(`the site has no ${end}`)
const built = () => docker('run', '--rm', image, 'cat', '/srv/data/releases.json')

before(async () => {
  files = docker('run', '--rm', image, 'find', '/srv', '-type', 'f')
    .split('\n')
    .map((file) => file.replace('/srv', ''))
    .filter((file) => !/\.(br|gz)$/.test(file))
    .sort()
  for (const [name, answer] of Object.entries(answers)) for (const [product, list] of Object.entries(lists)) store(`${name}${list.split('?')[0]}`, answer(product as Product))
  store('github.conf', github)
  // Half an hour takes 1.8 seconds in these containers. The hour GitHub asks "busy" to wait is a real one, so the longest wait
  // stays six real hours: at that speed it would be over in the middle of a slow run.
  const fast = [
    ...altered('nginx.conf', { 'interval=30s': 'interval=1s' }),
    ...altered('refresh.js', { 'const minute = 60_000': 'const minute = 60', '6 * hour)': '6 * 3_600_000)' }),
  ]
  chmodSync(folder, 0o755)
  docker('network', 'create', all)
  docker('run', '-d', '--name', `${all}-github`, '--network', all, '--user', '0', '-v', `${folder}:/github:ro`, image, 'nginx', '-e', 'stderr', '-c', '/github/github.conf')
  for (const name of ['good', ...bad]) start(name, '--network', all, '-p', '127.0.0.1::8080', '-e', `RELEASES_API=http://${all}-github:8080/${name}`, ...fast)
  start('alone', '--network', 'none')
  for (const name of ['good', ...bad, 'alone']) {
    await until(`${name} is healthy\n${logs(name)}`, () => docker('inspect', '-f', '{{.State.Health.Status}}', `${all}-${name}`) === 'healthy')
  }
})

after(() => {
  const made = docker('ps', '-aq', '--filter', `name=^${all}-`).split('\n').filter(Boolean)
  if (made.length) docker('rm', '-f', '-v', ...made)
  spawnSync('docker', ['network', 'rm', all])
  rmSync(folder, { recursive: true })
})

test('every answer carries the rules for browsers, wrong addresses included', async () => {
  for (const path of ['/', '/pc', '/gone/', '/health', '/apk', first('.css'), '/data/releases.json']) {
    const { headers } = await ask(path)
    const policy = String(headers['content-security-policy'])
    assert.match(policy, /^default-src 'none'; script-src 'self' [^;]+; style-src 'self'[^;]*; img-src 'self'; /, path)
    assert.match(policy, /; base-uri 'none'; frame-ancestors 'none'$/, path)
    assert.doesNotMatch(policy, /unsafe-inline|unsafe-eval'(?<!'wasm-unsafe-eval')|\*|https?:|data:/, path)
    assert.equal(headers['x-content-type-options'], 'nosniff', path)
    assert.equal(headers['referrer-policy'], 'same-origin', path)
    assert.equal(headers['cross-origin-opener-policy'], 'same-origin', path)
    assert.match(String(headers['permissions-policy']), /^gamepad=\(self\), fullscreen=\(self\), camera=\(\), /, path)
    assert.equal(headers['last-modified'], undefined, path)
    assert.equal(headers['set-cookie'], undefined, path)
    assert.equal(headers.server, 'nginx', path)
  }
})

/** What a browser says about the compression it understands. */
const accept = (encoding: string): Record<string, string> => (encoding ? { 'accept-encoding': encoding } : {})

test('text travels compressed and stays the same', async () => {
  for (const path of ['/', first('.css'), first('.js'), first('.svg'), first('.webmanifest')]) {
    const [plain, br, gz, both] = await Promise.all(['', 'br', 'gzip', 'gzip, deflate, br, zstd'].map((encoding) => ask(path, accept(encoding))))
    assert.ok(plain && br && gz && both)
    assert.equal(plain.headers['content-encoding'], undefined, path)
    assert.equal(br.headers['content-encoding'], 'br', path)
    assert.equal(gz.headers['content-encoding'], 'gzip', path)
    assert.deepEqual(both.body, br.body, path)
    assert.deepEqual(brotliDecompressSync(br.body), plain.body, path)
    assert.deepEqual(gunzipSync(gz.body), plain.body, path)
    assert.ok(br.body.length < gz.body.length && gz.body.length < plain.body.length, path)
    assert.match(String(plain.headers.vary), /accept-encoding/i, path)
  }
})

test('a browser keeps files with a hash in their name, and asks whether anything else has changed', async () => {
  const kept = await ask(files.find((file) => file.startsWith('/a/')) ?? '')
  assert.equal(kept.headers['cache-control'], 'public, max-age=31536000, immutable')
  for (const path of ['/', '/pc/', '/data/releases.json', first('.ico'), '/gone/', '/a/gone.js']) assert.equal((await ask(path)).headers['cache-control'], 'no-cache', path)
  for (const headers of ['', 'br', 'gzip'].map(accept)) {
    const { etag = '' } = (await ask('/pc/', headers)).headers
    assert.match(etag, /^"[^"]+"$/)
    const again = await ask('/pc/', { ...headers, 'if-none-match': etag })
    assert.equal(again.status, 304)
    assert.equal(again.body.length, 0)
    assert.equal((await ask('/pc/', { ...headers, 'if-none-match': '"other"' })).status, 200)
  }
})

test('every kind of file has its type', async () => {
  const types: Record<string, string> = {
    avif: 'image/avif',
    bin: 'application/octet-stream',
    css: 'text/css; charset=utf-8',
    html: 'text/html; charset=utf-8',
    ico: 'image/x-icon',
    js: 'text/javascript; charset=utf-8',
    json: 'application/json; charset=utf-8',
    md: 'text/markdown; charset=utf-8',
    mp4: 'video/mp4',
    png: 'image/png',
    svg: 'image/svg+xml; charset=utf-8',
    txt: 'text/plain; charset=utf-8',
    webmanifest: 'application/manifest+json; charset=utf-8',
    webp: 'image/webp',
    woff2: 'font/woff2',
    xml: 'application/xml; charset=utf-8',
  }
  for (const [kind, type] of Object.entries(types)) assert.equal((await ask(first(`.${kind}`))).headers['content-type'], type, kind)
  for (const kind of new Set(files.map((file) => extname(file).slice(1)))) assert.ok(kind in types || /^(pagefind|pf_\w+|jpg)$/.test(kind), `.${kind} is new here`)
})

test('HEAD and parts of files work', async () => {
  const path = first('.woff2')
  const whole = await ask(path)
  const head = await ask(path, {}, 'HEAD')
  assert.equal(head.status, 200)
  assert.equal(head.body.length, 0)
  assert.equal(head.headers['content-length'], String(whole.body.length))
  assert.equal(whole.headers['accept-ranges'], 'bytes')
  const part = await ask(path, { range: 'bytes=4-19' })
  assert.equal(part.status, 206)
  assert.equal(part.headers['content-range'], `bytes 4-19/${whole.body.length}`)
  assert.deepEqual(part.body, whole.body.subarray(4, 20))
  assert.deepEqual((await ask(path, { range: 'bytes=-8' })).body, whole.body.subarray(-8))
  // Safari only plays a film that it can load in parts.
  const film = await ask(first('.mp4'), { range: 'bytes=0-1' })
  assert.equal(film.status, 206)
  assert.equal(film.body.length, 2)
  assert.equal((await ask(path, { range: `bytes=${whole.body.length}-` })).status, 416)
  assert.equal((await ask('/', {}, 'POST')).status, 405)
})

test('typed addresses lead where they should, and keep what stands behind the question mark', async () => {
  const leads = async (path: string, status: number, to: string) => {
    const answer = await ask(path)
    assert.deepEqual([answer.status, answer.headers.location], [status, to], path)
  }
  await leads('/pc', 301, '/pc/')
  await leads('/pc?a=b&c=d', 301, '/pc/?a=b&c=d')
  await leads('/PC', 301, '/pc/')
  await leads('/Pc/?a=b', 301, '/pc/?a=b')
  await leads('/Nightjar', 301, '/nightjar/')
  await leads('/github', 302, 'https://github.com/RamazanKara/Rubylight')
  await leads('/GitHub/', 302, 'https://github.com/RamazanKara/Rubylight')
  for (const path of ['/apk', '/apk/', '/APK']) await leads(path, 302, 'https://github.com/RamazanKara/nightjar/releases/latest/download/nightjar.apk')
  await leads('/install.sh', 302, 'https://raw.githubusercontent.com/RamazanKara/Rubylight/main/packaging/linux/install.sh')
  assert.equal((await ask('/pc/?a=b')).status, 200)
  const health = await ask('/health')
  assert.equal(health.body.toString(), 'ok\n')
  assert.equal(health.headers['access-control-allow-origin'], '*')
  const markdown = await ask('/docs/getting-started.md')
  assert.match(String(markdown.headers['content-type']), /^text\/markdown; charset=utf-8/)
  assert.equal(markdown.headers['link'], '<https://rubylight.de/docs/getting-started/>; rel="canonical"')
})

test('a wrong address is a real 404 with the page for it, and nothing outside the site can be read', async () => {
  const page = await ask('/404.html')
  assert.equal(page.status, 200)
  for (const path of ['/gone/', '/a/gone.js', '/data/', '/.env', '/404.html/x']) {
    const answer = await ask(path)
    assert.equal(answer.status, 404, path)
    assert.deepEqual(answer.body, page.body, path)
  }
  for (const path of ['/%2e%2e/%2e%2e/etc/passwd', '/a/%2e%2e%2f%2e%2e%2f%2e%2e%2fetc/passwd']) assert.equal((await ask(path)).status, 400, path)
})

test('new releases from GitHub replace the copy from the build; no broken answer does, and neither does silence', async () => {
  const old = built()
  const now = async (container: string) => (await ask('/data/releases.json', {}, 'GET', container)).body.toString().trim()
  const asked = (container: string) => logs('github').split('\n').filter((line) => line.startsWith(`/${container}/`))

  await until('the new releases', async () => {
    const data = JSON.parse(await now('good')) as Record<Product, unknown>
    return (['rubylight', 'nightjar'] as const).every((product) => JSON.stringify(data[product]) === JSON.stringify(read(JSON.stringify(sample[product]))))
  })
  assert.notEqual(await now('good'), old)

  await until('a second round', () => asked('good').filter((line) => line.includes(' 304 ')).length >= 2)
  const [one = '', two = '', ...later] = asked('good')
  for (const line of [one, two]) assert.match(line, / 200 "nginx-js" "-"$/)
  for (const line of later) assert.match(line, / 304 "nginx-js" "[^-]/)

  for (const container of ['page', 'empty', 'half', 'gone']) await until(`${container} was asked again`, () => asked(container).length >= 4)
  assert.equal(asked('busy').length, 2, 'GitHub said to wait an hour')
  for (const container of bad) assert.equal(await now(container), old, container)
  assert.equal(inside('alone', 'wget', '-qO-', 'http://127.0.0.1:8080/data/releases.json'), old)
  for (const container of bad) assert.match(logs(container), /releases: asking GitHub about rubylight failed \([^)]+\), next try in \d+ minutes/, container)

  // Each round writes the time of the check into the file, so the three requests have to meet the same copy.
  await until('the packed copy, the same as the plain one and unchanged when asked again', async () => {
    const packed = { 'accept-encoding': 'gzip, br' }
    const fresh = await ask('/data/releases.json', packed)
    const plain = await now('good')
    const again = await ask('/data/releases.json', { ...packed, 'if-none-match': String(fresh.headers.etag) })
    return again.status === 304 && gunzipSync(fresh.body).toString().trim() === plain
  })
})

test('it runs without rights and with little memory', () => {
  assert.equal(inside('good', 'id', '-u'), '10001')
  for (const file of ['/srv/x', '/etc/site/x', '/tmp/x']) assert.throws(() => inside('good', 'touch', file), /Read-only file system/, file)
  const most = Number(inside('good', 'cat', '/sys/fs/cgroup/memory.peak'))
  assert.ok(most < 40e6, `${Math.round(most / 1e6)} MB`)
})

// Straight to the container: on the way through a published port Docker itself would take the pictures.
test('people who ask for pictures and don’t take them can’t fill the memory', { skip: process.platform !== 'linux' && 'only Linux reaches containers directly' }, async () => {
  const address = docker('inspect', '-f', `{{(index .NetworkSettings.Networks "${all}").IPAddress}}`, `${all}-page`)
  const slow = Array.from({ length: 1000 }, () => connect(8080, address).on('error', () => {}).pause())
  for (const line of slow) line.write(`GET ${first('/light-moon.avif')} HTTP/1.1\r\nHost: x\r\n\r\n`)
  await sleep(3000)
  const used = Number(inside('page', 'cat', '/sys/fs/cgroup/memory.current'))
  assert.equal((await ask('/', {}, 'GET', 'page')).status, 200)
  for (const line of slow) line.destroy()
  assert.ok(used < 160e6, `${Math.round(used / 1e6)} MB`)
})

test('no visitor’s address is written down, not even when the server fails', async () => {
  const { gateway } = JSON.parse(docker('network', 'inspect', '-f', '{"gateway":"{{(index .IPAM.Config 0).Gateway}}"}', all)) as { gateway: string }
  assert.match(gateway, /^\d+\.\d+\.\d+\.\d+$/)
  // Addresses a browser would never send: nginx has something to say about each of them.
  const raw = (text: string) =>
    new Promise<string>((resolve, reject) => {
      const line = connect(port('good'), '127.0.0.1', () => line.write(text))
      let answer = ''
      line.setEncoding('utf8').on('data', (part: string) => (answer += part)).on('end', () => resolve(answer)).on('error', reject)
    })
  assert.match(await raw('GET /%zz HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n'), /^HTTP\/1\.1 400 /)
  assert.match(await raw(`GET /${'x'.repeat(40_000)} HTTP/1.1\r\nHost: x\r\n\r\n`), /^HTTP\/1\.1 414 /)
  assert.match(await raw('GET /pc/ HTTP/7.0\r\nHost: x\r\n\r\n'), /^HTTP\/1\.1 505 /)
  await ask('/gone/')
  await until('the line about the failure', () => logs('good').includes(' 505 '))
  assert.match(logs('good'), /^\S+T\S+ 505 \S+ \S+\n$/)
  for (const container of ['good', ...bad, 'alone']) assert.ok(!logs(container).includes(gateway), container)
})

test('it stops within seconds, even while others hold a connection open', async () => {
  const [used, silent] = [connect(port('good'), '127.0.0.1'), connect(port('good'), '127.0.0.1')]
  for (const line of [used, silent]) line.on('error', () => {})
  used.write('GET / HTTP/1.1\r\nHost: x\r\n\r\n')
  await new Promise((resolve) => used.once('data', resolve))
  const began = Date.now()
  docker('stop', `${all}-good`)
  const took = Date.now() - began
  for (const line of [used, silent]) line.destroy()
  assert.ok(took < 6000, `${took} ms, and Docker kills it after 10 seconds`)
  assert.equal(docker('inspect', '-f', '{{.State.ExitCode}}', `${all}-good`), '0')
})
