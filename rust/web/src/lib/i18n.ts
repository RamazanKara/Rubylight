// The console in the reader's language. The English text is the key: a build step
// (i18n/transform.mjs) wraps the texts written in the sources in the lookups below, so the
// sources stay plain English and a text without a translation shows in English.
import { macHost } from './host-platform';
import { textId } from './text-id';

/** A translation, or its plural forms for a text with a count. */
type Entry = string | Partial<Record<Intl.LDMLPluralRule, string>>;
/** What the build writes for one language: texts by `textId`, and the host's messages that hold values. */
export interface LanguageFile {
  texts: Record<string, Entry>;
  /** English pattern and translation, both with `{name}` where a value stands. */
  host: [string, string][];
}
type Args = Record<string, unknown>;

export interface Language {
  /** BCP 47, as in `<html lang>`. */
  id: string;
  /** Its own name. */
  name: string;
}

export const LANGUAGES: readonly Language[] = [
  { id: 'en', name: 'English' },
  { id: 'de', name: 'Deutsch' },
  { id: 'es', name: 'Español' },
  { id: 'fr', name: 'Français' },
  { id: 'it', name: 'Italiano' },
  { id: 'pl', name: 'Polski' },
  { id: 'pt-BR', name: 'Português (Brasil)' },
  { id: 'tr', name: 'Türkçe' },
  { id: 'vi', name: 'Tiếng Việt' },
  { id: 'ru', name: 'Русский' },
  { id: 'uk', name: 'Українська' },
  { id: 'ja', name: '日本語' },
  { id: 'ko', name: '한국어' },
  { id: 'zh-Hans', name: '简体中文' },
  { id: 'zh-Hant', name: '繁體中文' },
];

const KEY = 'rubylight.language';
/** A console that cannot get its language file soon starts in English. */
const FILE_TIMEOUT_MS = 4000;

let current = 'en';
let file: LanguageFile | null = null;
let plurals: Intl.PluralRules | null = null;
let dates: string | undefined;
let decimal = '.';
/** Shown text to its English, for what the code derives from a name, such as a link's anchor. */
let origins = new Map<string, string>();
/** The host's messages seen lately, by their English, and back. Values make them endless, so both are emptied now and then. */
let hostSeen = new Map<string, string>();
let hostSaid = new Map<string, string>();
let patterns: { test: RegExp; start: string; to: string; names: string[] }[] | null = null;

/** The language of a browser's preference, when the console speaks it. */
export function supported(tag: string): string | null {
  const lower = tag.toLowerCase();
  const [primary, scriptOrRegion = ''] = lower.split('-');
  if (primary === 'zh') {
    // An explicit script takes precedence over the region, as in Nightjar.
    return ['hant', 'tw', 'hk', 'mo'].includes(scriptOrRegion) ? 'zh-Hant' : 'zh-Hans';
  }
  if (primary === 'pt') return 'pt-BR';
  return LANGUAGES.find((language) => language.id === primary)?.id ?? null;
}

/** The language chosen in Settings, or null while the browser's decides. */
export function chosenLanguage(): string | null {
  try {
    const value = localStorage.getItem(KEY);
    return LANGUAGES.some((language) => language.id === value) ? value : null;
  } catch {
    return null;
  }
}

/** The browser's first language the console speaks, otherwise English. */
export function browserLanguage(preferred: readonly string[] = typeof navigator === 'undefined' ? [] : (navigator.languages ?? [navigator.language])): string {
  for (const tag of preferred) {
    const found = supported(tag);
    if (found) return found;
  }
  return 'en';
}

/** Keep a choice (null follows the browser) and load the page again in it. */
export function chooseLanguage(id: string | null): void {
  try {
    if (id === null) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, id);
  } catch {
    // A browser that blocks site data stays with its own language.
    return;
  }
  location.reload();
}

/** The language the page shows. */
export const language = (): string => current;

/** Load the language before the page's modules run, so texts in constants are translated too. */
export async function loadLanguage(files: Readonly<Record<string, string>>): Promise<void> {
  const wanted = chosenLanguage() ?? browserLanguage();
  const address = files[wanted];
  if (wanted === 'en' || !address) return;
  const late = new AbortController();
  const timer = setTimeout(() => late.abort(), FILE_TIMEOUT_MS);
  try {
    const response = await fetch(address, { signal: late.signal });
    if (response.ok) useLanguage(wanted, (await response.json()) as LanguageFile);
  } catch {
    // English, then.
  } finally {
    clearTimeout(timer);
  }
}

/** Show `id` with `data`; without data everything is English. */
export function useLanguage(id: string, data: LanguageFile | null): void {
  current = data ? id : 'en';
  file = data;
  plurals = data ? new Intl.PluralRules(id) : null;
  // The browser's own regional format when it speaks the language (de-AT, fr-CA).
  const own = typeof navigator === 'undefined' ? undefined : (navigator.languages ?? []).find((tag) => supported(tag) === id);
  dates = data ? (own ?? id) : undefined;
  decimal = data ? (new Intl.NumberFormat(dates).formatToParts(1.5).find((part) => part.type === 'decimal')?.value ?? '.') : '.';
  origins = new Map();
  hostSeen = new Map();
  hostSaid = new Map();
  patterns = null;
  if (typeof document !== 'undefined') document.documentElement.lang = current;
}

const PLACEHOLDER = /\{(\w+)\}/g;

const shown = (value: unknown): string => (file && typeof value === 'number' && !Number.isInteger(value) ? dec(String(value)) : String(value));

const fill = (text: string, args?: Args): string =>
  args ? text.replace(PLACEHOLDER, (mark, name: string) => (name in args ? shown(args[name]) : mark)) : text;

/** The key without the sense a text with several meanings carries ("Open##verb"). */
const english = (key: string): string => key.replace(/##\w+$/, '');

// Use the English key to identify the host, even when the translation puts the
// noun first or drops the article. Leave mixed references and client PCs alone.
const HOST_PC = /\b(?:[Tt]his|[Tt]he|[Yy]our|local|[Ll]ock|[Kk]eep|on|at|for|Re-check) PC\b|\bPC (?=name|details|audio|checks|commands|monitors|status|folders|playback|primary|surround)/g;

function hostWording(key: string, text: string): string {
  if (!macHost || !/\bPC\b/.test(key)) return text;
  if (/\b(?:client|another|other|different|remote) PC\b/i.test(key) || /\bPCs?\b/.test(key.replace(HOST_PC, ''))) return text;
  if (current === 'ko') {
    // Korean particles depend on the final sound of the preceding word.
    const particle: Record<string, string> = { 가: '이', 를: '을', 와: '과', 는: '은', 로: '으로', 나: '이나' };
    return text.replace(/\bPC([가를와는로나]?)/g, (_, suffix) => 'Mac' + (particle[suffix] ?? suffix));
  }
  if (current === 'pl') {
    if (key === 'Quick PC commands') return text.replace(/\bPC\b/g, 'Maca');
    const noun: Record<string, string> = { komputer: 'Mac', komputerze: 'Macu', komputera: 'Maca', komputerem: 'Makiem', komputerowi: 'Macowi' };
    return text.replace(/\bkomputer(?:ze|a|em|owi)?\b/gi, word => noun[word.toLowerCase()]!);
  }
  if (current === 'tr') {
    const suffix: Record<string, string> = {
      da: 'te', de: 'te', daki: 'teki', deki: 'teki', ın: 'in', nin: 'in', ı: 'i', yi: 'i', a: 'e', dan: 'ten', la: 'le',
    };
    return text.replace(/\b(?:[Bb]ilgisayar|PC[’']?)(\p{L}*)/gu,
      (word, ending) => !ending ? 'Mac' : suffix[ending] ? 'Mac’' + suffix[ending] : word);
  }
  if (current.startsWith('zh')) return text.replace(/电脑|電腦/g, 'Mac').replace(/(\p{Script=Han})Mac/gu, '$1 Mac').replace(/Mac(?=\p{Script=Han})/gu, 'Mac ');
  return text.replace(/\bPC\b|\bPCs\b|ПК/g, word => word === 'PCs' ? 'Macs' : 'Mac');
}

/** A text in the reader's language. */
export function t(key: string, args?: Args): string {
  const found = file?.texts[textId(key)];
  const template = typeof found === 'string' ? found : english(key);
  const text = hostWording(key, template);
  if (!args && (typeof found === 'string' || text !== template)) origins.set(text, english(key));
  return fill(text, args);
}

/** A text with a count: `one` says whether English takes the singular; the key holds both forms. */
export function tn(one: boolean, count: unknown, key: string, args?: Args): string {
  const forms = file?.texts[textId(key)];
  if (forms && typeof forms === 'object') {
    const form = forms[plurals!.select(Number(count) || 0)] ?? forms.other;
    if (form) return fill(hostWording(key, form), args);
  }
  const [single, many] = english(key).split(' || ');
  return fill(hostWording(key, (one ? single : many) ?? key), args);
}

/** A number written with `toFixed`, with the language's decimal sign. */
export function dec(value: string): string {
  return decimal !== '.' && /^-?\d+\.\d+$/.test(value) ? value.replace('.', decimal) : value;
}

/** A percentage as the language writes it: 5%, 5 %, %5. The space does not break. */
export function percent(value: number | string): string {
  const number = dec(String(value));
  if (current === 'tr') return `%${number}`;
  return ['de', 'es', 'fr'].includes(current) ? `${number}\u00a0%` : `${number}%`;
}

/** Names in one sentence, joined as the language does: "A, B, and C", „A, B und C“. */
export const joinNames = (names: readonly string[]): string =>
  new Intl.ListFormat(current, { style: 'long', type: 'conjunction' }).format(names);

/** For dates and `Intl`: undefined is the browser's own, as before. */
export const locale = (): string | undefined => dates;

/** A value inside a text with tags: its `<` must not start one. */
export const raw = (value: unknown): string => (value === null || value === undefined ? '' : shown(value).replaceAll('<', '\u0002'));

export interface Part {
  /** The element around the words, or empty for plain words. */
  tag: string;
  text: string;
}

/** Cut a text with `<a>words</a>` and `<value/>` into parts, in the order the language wants. */
export function rich(text: string): Part[] {
  const parts: Part[] = [];
  let at = 0;
  const add = (tag: string, words: string) => {
    if (tag || words) parts.push({ tag, text: words.replaceAll('\u0002', '<') });
  };
  for (const match of text.matchAll(/<(\w+)>([^<]*)<\/\1>|<(\w+)\/>/g)) {
    add('', text.slice(at, match.index));
    add(match[1] ?? match[3] ?? '', match[2] ?? '');
    at = match.index + match[0].length;
  }
  add('', text.slice(at));
  return parts;
}

/** A label inside a sentence: English writes it small, other languages keep it as it is (German nouns, names). */
export const lower = (text: string): string => (file ? text : text.toLowerCase());

/** The English of a text `t` or `hostText` gave out: a name that also makes an address keeps the English one. */
export const sourceText = (text: string): string => origins.get(text) ?? hostSaid.get(text) ?? text;

/** The rows of a table with their labels and descriptions in the reader's language. */
export const translated = <T extends { label: string; description: string }>(rows: readonly T[]): T[] =>
  rows.map((row) => ({ ...row, label: t(row.label), description: t(row.description) }));

const escaped = (text: string): string => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** A message the host wrote in English, in the reader's language when its sentence is known. */
export function hostText(message: string): string {
  if (!file || !message) return message;
  const known = hostSeen.get(message);
  if (known !== undefined) return known;
  const said = message.trim();
  const exact = file.texts[textId(said)];
  let words = typeof exact === 'string' ? hostWording(said, exact) : message;
  if (words === message) {
    patterns ??= file.host.map(([from, to]) => {
      const names: string[] = [];
      const parts = from.trimStart().split(/\{(\w+)\}/);
      const body = parts.map((part, index) => {
        if (index % 2 === 0) return escaped(part);
        // The same value again has to read the same.
        if (names.includes(part)) return `(?:\\${names.indexOf(part) + 1})`;
        names.push(part);
        // A value right behind another one is left out or goes on with the sentence: ", or choose stereo".
        return index > 1 && !parts[index - 1] ? '((?:(?:[,:;]| \\()[\\s\\S]*?)?)' : '([\\s\\S]*?)';
      }).join('');
      return { test: new RegExp(`^${body}$`), start: parts[0]!, to: hostWording(from, to), names };
    });
    for (const pattern of patterns) {
      const match = said.startsWith(pattern.start) ? said.match(pattern.test) : null;
      if (!match) continue;
      // A value may be a sentence of the host too.
      words = fill(pattern.to, Object.fromEntries(pattern.names.map((name, index) => [name, hostText(match[index + 1]!)])));
      break;
    }
  }
  if (hostSeen.size > 2000) {
    hostSeen.clear();
    hostSaid.clear();
  }
  hostSeen.set(message, words);
  if (words !== message) hostSaid.set(words, message);
  return words;
}

/**
 * The fields of the host's answers that hold sentences. Names, ids and codes are never looked up, and
 * neither is what the console sends back: the host compares a wake fix's `changes` word for word, so
 * their rows call `hostText` themselves.
 */
const SAID = new Set([
  'error', 'message', 'title', 'detail', 'summary', 'explanation', 'fix', 'reason', 'warnings', 'hint', 'note', 'steps', 'skipped',
  'next_step', 'unavailable_reason', 'repair_blocked_reason', 'current_mismatch_reason', 'throttle_reason', 'gpu_limit_reason',
  'block_reason', 'gpu_error', 'audio_error', 'check_error', 'catalog_error', 'last_error', 'setup_message', 'errors', 'label', 'end_detail', 'restart',
]);

/** Translate the sentences in an answer from the host, in place, and return it. */
export function hostWords<T>(reply: T): T {
  if (file) translateIn(reply, false);
  return reply;
}

function translateIn(value: unknown, said: boolean): void {
  if (!value || typeof value !== 'object') return;
  for (const [key, inner] of Object.entries(value)) {
    const speaks = Array.isArray(value) ? said : SAID.has(key);
    if (typeof inner === 'string') {
      if (speaks && inner.includes(' ')) (value as Record<string, unknown>)[key] = hostText(inner);
    } else translateIn(inner, speaks);
  }
}
