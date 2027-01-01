// The Vite side of the translations: wraps the texts of every source (transform.mjs) and writes
// one file per language with the texts this page uses. How it works: rust/web/i18n/README.md.
import { posix } from 'node:path';
import { SRC, tableTexts, translated } from './catalogue.mjs';
import { hostTexts } from './host.mjs';
import { LANGUAGES, readLocale, textId } from './locale.mjs';
import { everything } from './texts.mjs';
import { transform } from './transform.mjs';

const VIRTUAL = 'virtual:languages';
const DEV = '/@languages/';
const ROOT = SRC.replaceAll('\\', '/');

/** What a stream in the browser hears from the host, with why a launch was refused. */
const STREAM = /^host\/(webrtc\/|gamestream\/src\/nvhttp\/launch(_steps)?\.rs$|stream\/src\/(launch|launch\/(bitrate|steps)|process|process\/launch)\.rs$)/;

/** Why a game stayed closed, for who starts one in the browser. */
const LAUNCH = /^core\/session\/src\/(nucleus\/mode|steam\/accounts\/switch|workstation\/game\/refusal)\.rs$/;

/** The host's messages a page can get, by where they are written. */
const HOST = {
  console: () => true,
  guest: (file) => STREAM.test(file),
  play: (file) => STREAM.test(file) || LAUNCH.test(file),
  work: (file) => file.includes('workstation') || file.startsWith('host/webrtc/'),
};

const LETTERS = { a: 'á', e: 'é', i: 'í', o: 'ó', u: 'ú', A: 'Á', E: 'É', I: 'Í', O: 'Ó', U: 'Ú' };

/** Every text marked and 40 % longer: what stays unmarked on a page does not go through the lookup, what is cut has no room. */
export function pseudoLocale() {
  const stretch = (text) => {
    const words = text.split(/(\{\w+\}|<\/?\w+\/?>)/).map((part, index) => (index % 2 ? part : part.replace(/[aeiouAEIOU]/g, (letter) => LETTERS[letter]))).join('');
    const more = Math.ceil(text.replace(/\{\w+\}|<\/?\w+\/?>/g, '').length * 0.4);
    return `⟦${words}${' ẋẋẋẋẋẋẋ'.repeat(Math.ceil(more / 8)).slice(0, more)}⟧`;
  };
  return Object.fromEntries([...everything().all.keys()].map((key) => {
    const [english] = key.split('##');
    const [one, many] = english.split(' || ');
    return [key, many === undefined ? stretch(one) : { one: stretch(one), other: stretch(many) }];
  }));
}

/** One language for the texts in `used`; `used` null takes them all. */
export function languageFile(language, used, page = 'console', locale = readLocale(language)) {
  const texts = {};
  const host = [];
  const take = (key) => {
    if (Object.hasOwn(locale, key)) texts[textId(key)] = locale[key];
  };
  for (const key of used ?? Object.keys(locale)) take(key);
  const patterns = new Set();
  for (const { key, file } of hostTexts()) {
    if (!HOST[page](file)) continue;
    if (/\{\w+\}/.test(key)) patterns.add(key);
    else take(key);
  }
  // The most definite sentence first, so a general one does not take its message.
  const fixed = (key) => key.replace(/\{\w+\}/g, '').length;
  for (const key of [...patterns].sort((a, b) => fixed(b) - fixed(a))) if (Object.hasOwn(locale, key)) host.push([key, locale[key]]);
  return { texts, host };
}

export function texts({ page = 'console', pseudo = false } = {}) {
  const used = new Set();
  const refs = new Map();
  let building = false;
  return {
    name: 'rubylight-texts',
    enforce: 'pre',
    configResolved(config) {
      building = config.command === 'build' && !config.build.ssr;
    },
    buildStart() {
      if (!building) return;
      for (const language of LANGUAGES) refs.set(language, this.emitFile({ type: 'asset', name: `${language}.json` }));
    },
    resolveId: (id) => (id === VIRTUAL ? `\0${VIRTUAL}` : undefined),
    load(id) {
      if (id !== `\0${VIRTUAL}`) return undefined;
      const rows = LANGUAGES.map((language) => `${JSON.stringify(language)}: ${building ? `import.meta.ROLLUP_FILE_URL_${refs.get(language)}` : JSON.stringify(`${DEV}${language}.json`)}`);
      return `export default { ${rows.join(', ')} };`;
    },
    transform(code, id) {
      const path = id.replaceAll('\\', '/');
      if (!path.startsWith(ROOT)) return undefined;
      const file = path.slice(ROOT.length);
      for (const { key } of tableTexts(file)) used.add(key);
      if (!/\.(svelte|ts)$/.test(file)) return undefined;
      if (!translated(file)) return undefined;
      const relative = posix.relative(posix.dirname(file), 'lib/i18n');
      const result = transform(code, { file, runtime: relative.startsWith('.') ? relative : `./${relative}` });
      for (const { key } of result.messages) used.add(key);
      return result.map ? { code: result.code, map: result.map } : undefined;
    },
    renderStart() {
      for (const [language, ref] of refs) this.setAssetSource(ref, JSON.stringify(languageFile(language, used, page)));
    },
    configureServer(server) {
      const marked = pseudo ? pseudoLocale() : undefined;
      server.middlewares.use((request, response, next) => {
        const language = request.url?.startsWith(DEV) ? request.url.slice(DEV.length).replace(/\.json.*$/, '') : '';
        if (!LANGUAGES.includes(language)) return next();
        response.setHeader('content-type', 'application/json');
        response.end(JSON.stringify(languageFile(language, null, 'console', marked)));
      });
    },
    // The page's own chunk is loaded after its language: tell the browser about it at once.
    transformIndexHtml: {
      order: 'post',
      handler(html, { bundle }) {
        const chunks = Object.values(bundle ?? {}).filter((chunk) => chunk.type === 'chunk');
        const entry = `${ROOT}${page === 'console' ? '' : `${page}/`}main.ts`;
        const main = chunks.find((chunk) => chunk.isDynamicEntry && chunk.moduleIds.some((id) => id.replaceAll('\\', '/') === entry));
        if (!main) return undefined;
        const base = page === 'console' ? '/' : `/${page}/`;
        const scripts = [main.fileName, ...main.imports].filter((name) => !html.includes(name));
        const styles = [...(main.viteMetadata?.importedCss ?? [])].filter((name) => !html.includes(name));
        return [
          ...scripts.map((name) => ({ tag: 'link', attrs: { rel: 'modulepreload', crossorigin: '', href: base + name }, injectTo: 'head' })),
          ...styles.map((name) => ({ tag: 'link', attrs: { rel: 'stylesheet', crossorigin: '', href: base + name }, injectTo: 'head' })),
        ];
      },
    },
  };
}
