# The console in 15 languages

Write English in components and TypeScript, as if there were no translations. A build step finds the texts and looks them up; the English text is the key, so a new or changed text shows in English until it is translated.

| File | Does |
|---|---|
| [transform.mjs](transform.mjs) | The build step: wraps text nodes, spoken and visible attributes and written strings in the lookups of [i18n.ts](../src/lib/i18n.ts) |
| [plugin.mjs](plugin.mjs) | Runs it in Vite and writes one language file per page bundle with only the texts that page uses |
| [host.mjs](host.mjs) | Reads the sentences the host sends (refusals, warnings, advice) from the Rust sources. `hostWords` translates them where an answer arrives |
| [words.mjs](words.mjs) | What the code cannot tell: strings that look like words but are identifiers, and texts with two meanings |
| [locale/](locale/) | The translations: English to translation, one text per line |
| [texts.mjs](texts.mjs) | `check`, `prune`, `missing <language>`, `export <dir>` and `import <dir>` for translators |

## What helps a translation

- Keep a sentence in one piece. `${n} ${n === 1 ? 'game' : 'games'} added` becomes one text with plural forms, and `Ends in <b>{left}</b>.` one text with a tag. A sentence put together from variables stays in pieces.
- Leave room: German, French and Russian are up to 40 % longer.
- Names of games, devices and people are values. They are never looked up, so a game called "Control" keeps its name.
- A new warning is read from the files in `WARNINGS` ([host.mjs](host.mjs)); `PARTS` names the halves a warning is put together from, `DRIVER_TALK` what stays English on purpose.
- A written string that is compared, sent to the host or used as a key and also looks like a label belongs in `NOT_TEXT` ([words.mjs](words.mjs)).
- A percentage that stands alone goes through `percent` ([i18n.ts](../src/lib/i18n.ts)): 5%, 5 %, %5.
- A word with two meanings gets its senses in `AMBIGUOUS`, by file; its key is then `Open##verb`.

## Checks

`I18n.test.mjs` refuses a translation that would show wrong: a missing placeholder, a lost tag, a missing plural form. Feature branches carry English only — missing or stale entries do not block a branch. At beta/release cut (`RUBYLIGHT_I18N_CUT=1` or `npm run texts -- check --cut`, enforced by `tools/release_prep.py`), `I18n.test.mjs` and `texts.mjs check --cut` enforce that every text has translations and no stale entries remain (`npm run texts prune` drops them; names that stay English go in `NOT_TEXT` in [words.mjs](words.mjs)).

English must not change through the build step: `SHOT_TEXT=1 SHOT_LOCALE=en-US node scripts/screenshots.cjs <dir> a` with and without `SHOT_PLAIN=1` writes the same files.

## At run time

[start.ts](../src/lib/start.ts) loads the language before the page's modules, so texts in constants are translated too; a language file that does not arrive within four seconds means English. The language is the browser's, or the one chosen in Settings, This PC, kept in that browser. English loads nothing.
