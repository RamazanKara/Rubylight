// The console's texts and their translations. How it works: rust/web/i18n/README.md.
//   node i18n/texts.mjs check [--cut]     placeholders, plural forms; with --cut (or RUBYLIGHT_I18N_CUT=1) also fails on untranslated or stale texts
//   node i18n/texts.mjs prune             drop translations of texts that no longer exist
//   node i18n/texts.mjs export <dir>      the catalogue for translators, in parts; texts a part there has already are left out
//   node i18n/texts.mjs import <dir>      take <dir>/<language>/*.json back
//   node i18n/texts.mjs missing [lang]    what still shows in English
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { catalogue } from './catalogue.mjs';
import { hostTexts } from './host.mjs';
import { LANGUAGES, flaws, marks, readLocale, textId, writeLocale } from './locale.mjs';

/** Texts per file for a translator. */
const PART = 250;

/** key -> places, the console's own texts first, then the host's. */
export function everything() {
  const { texts } = catalogue();
  const all = new Map([...texts].map(([key, places]) => [key, places]));
  for (const { key, ...place } of hostTexts()) {
    if (!all.has(key)) all.set(key, []);
    all.get(key).push(place);
  }
  const ids = new Map();
  for (const key of all.keys()) {
    const id = textId(key);
    if (ids.has(id)) throw new Error(`Two texts share the name ${id}: change the words of one.\n  ${ids.get(id)}\n  ${key}`);
    ids.set(id, key);
  }
  return { all, ids };
}

const values = (key) => [...new Set(marks(key))];

/** Short texts sit on buttons, tabs and chips: how long a translation may get without help from the layout. */
const room = (key, places) => key.length <= 24 && places.some((place) => place.kind !== 'host') ? Math.max(10, Math.ceil(key.length * 1.5)) : undefined;

function where(place) {
  return [place.file.replace(/^(components|pages|lib)\//, ''), place.place, place.kind === 'markup' || place.kind === 'script' ? '' : place.kind].filter(Boolean).join(' · ');
}

function exportAll(dir) {
  const { all } = everything();
  const english = join(dir, 'en');
  mkdirSync(english, { recursive: true });
  const names = readdirSync(english).filter((name) => name.endsWith('.jsonl'));
  const known = new Set(names.flatMap((name) => readFileSync(join(english, name), 'utf8').split('\n').filter(Boolean).map((line) => JSON.parse(line).id)));
  const rows = [...all].filter(([key]) => !known.has(textId(key))).map(([key, places]) => {
    const max = room(key, places);
    const shown = values(key);
    const [text, means] = key.split('##');
    return { id: textId(key), text, ...(means && { means }), where: where(places[0]), ...(places.length > 1 && { also: places.length - 1 }), ...(max && { max }), ...(shown.length && { keep: shown }) };
  });
  let parts = names.length;
  for (let at = 0; at < rows.length; at += PART) {
    parts++;
    const name = `${String(parts).padStart(2, '0')}.jsonl`;
    writeFileSync(join(english, name), `${rows.slice(at, at + PART).map((row) => JSON.stringify(row)).join('\n')}\n`);
  }
  console.log(`${rows.length} new texts, ${rows.reduce((sum, row) => sum + row.text.length, 0)} characters; ${parts} parts in ${english}`);
}

function importAll(dir) {
  const { all, ids } = everything();
  for (const language of LANGUAGES) {
    const from = join(dir, language);
    if (!existsSync(from)) continue;
    const locale = readLocale(language);
    let taken = 0;
    const refused = [];
    for (const name of readdirSync(from).filter((file) => file.endsWith('.json')).sort()) {
      let rows;
      try {
        rows = JSON.parse(readFileSync(join(from, name), 'utf8'));
      } catch (error) {
        refused.push(`${name}: ${error.message}`);
        continue;
      }
      for (const [id, value] of Object.entries(rows)) {
        const key = ids.get(id);
        if (!key || !all.has(key)) continue;
        const wrong = flaws(language, key, value);
        if (wrong.length) refused.push(`${name} ${id}: ${wrong.join('; ')}\n    ${key}\n    ${JSON.stringify(value)}`);
        else {
          locale[key] = value;
          taken++;
        }
      }
    }
    writeLocale(language, locale);
    console.log(`${language}: ${taken} taken, ${refused.length} refused, ${Object.keys(locale).length} of ${all.size}`);
    for (const line of refused.slice(0, 40)) console.log(`  ${line}`);
  }
}

/** Texts that no language has yet. tools/i18n_changed.py reads the English from the language files, so it cannot see them. */
export const untranslated = (keys, locales = LANGUAGES.map(readLocale)) => [...keys].filter((key) => !locales.some((locale) => Object.hasOwn(locale, key)));

function check(cut = false) {
  const { all } = everything();
  const nowhere = untranslated(all.keys());
  let faults = cut ? nowhere.length : 0;
  if (cut) {
    for (const key of nowhere) console.log(`in no language yet: ${key} (${all.get(key)[0].file})`);
  } else if (nowhere.length) {
    console.log(`pending translation (allowed until --cut): ${nowhere.length} text(s)`);
  }
  for (const language of LANGUAGES) {
    const locale = readLocale(language);
    const wrong = [];
    let staleCount = 0;
    for (const [key, value] of Object.entries(locale)) {
      if (!all.has(key)) {
        if (cut) wrong.push(`no such text any more (npm run texts:prune drops it): ${key}`);
        else staleCount++;
      } else {
        for (const flaw of flaws(language, key, value)) wrong.push(`${flaw}: ${key}`);
      }
    }
    faults += wrong.length;
    const done = Object.keys(locale).length;
    const staleNote = staleCount ? `, ${staleCount} stale` : '';
    console.log(`${language}: ${done} of ${all.size} texts${wrong.length ? `, ${wrong.length} faults` : ''}${staleNote}`);
    for (const line of wrong.slice(0, 30)) console.log(`  ${line}`);
  }
  return faults;
}

function prune() {
  const { all } = everything();
  for (const language of LANGUAGES) {
    const locale = readLocale(language);
    const kept = Object.fromEntries(Object.entries(locale).filter(([key]) => all.has(key)));
    const dropped = Object.keys(locale).length - Object.keys(kept).length;
    if (dropped) {
      writeLocale(language, kept);
      console.log(`${language}: dropped ${dropped}`);
    }
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const cut = args.includes('--cut') || process.env.RUBYLIGHT_I18N_CUT === '1';
  const positional = args.filter((arg) => arg !== '--cut');
  const [command, argument] = positional;
  if (command === 'export' && argument) exportAll(argument);
  else if (command === 'import' && argument) importAll(argument);
  else if (command === 'prune') prune();
  else if (command === 'missing') {
    const { all } = everything();
    for (const language of argument ? [argument] : LANGUAGES) {
      const locale = readLocale(language);
      const missing = [...all.keys()].filter((key) => !Object.hasOwn(locale, key));
      console.log(`${language}: ${missing.length} in English`);
      if (argument) for (const key of missing) console.log(`  ${key}`);
    }
  } else if (command === 'check') process.exitCode = check(cut) ? 1 : 0;
  else {
    console.error('Usage: node i18n/texts.mjs check [--cut] | prune | export <dir> | import <dir> | missing [language]');
    process.exitCode = 2;
  }
}
