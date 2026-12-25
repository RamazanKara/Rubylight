# Rubylight's design

One look for everything Rubylight draws: the console, the browser players (`/play`, `/guest`, `/work`), the couch menu, the tray badge and the website. Nightjar follows the same direction with its own numbers ([client/design/README.md](../../client/design/README.md)).

- Tokens: [src/styles/tokens.css](src/styles/tokens.css), the only file with raw values. [Tokens.test.mjs](Tokens.test.mjs) checks contrast, [RawCssValues.test.mjs](RawCssValues.test.mjs) rejects raw values elsewhere and tokens that do not exist.
- Components: [src/components/](src/components/), checked by [Components.test.mjs](Components.test.mjs) and, with Playwright, [Design.browser.cjs](Design.browser.cjs). `npm run dev`, then `/design.html`, shows them.
- Mirrors: the couch menu's [theme.rs](../core/session/src/couch_menu_model/theme.rs) and the tray's [status.rs](../core/session/src/tray/status.rs) repeat the values, each with a test against `tokens.css`. The [website](../../www/README.md) reads `tokens.css` itself.

## Direction

The game's own art and the live data are the interface. Everything else is quiet.

1. **One ruby per view.** Ruby marks the one thing to press and what is live or switched on. Selection, links, the current page and focus are neutral.
2. **Space before lines, lines before boxes.** A page is headings on the page and content on surfaces. No surface inside a surface: a titled part of a surface is a heading and its content, items are rows with a line between them.
3. **Words before chips.** A state is a dot and a word. A tinted pill is for a state that asks for a look. Facts are one muted line ("3840 × 2160 · 144 Hz · HDR on"), never a row of badges. Parts that are elements of their own go in `.dots`, which never leaves a dot at the end of a line.
4. **Only what can be done.** A button that can do nothing is not drawn. Save appears when something changed, Repair when something is broken. The one exception is a control whose place people learn (Save clip), which says why it is off.
5. **Say it once.** No subtitle that repeats the title, no label that repeats the value, no sentence about what the button beside it says.
6. **Plain words.** What happens and what to do ("No audio output. Turn on a speaker..."). Internal names only where people look them up. Never "Experimental", mod names or hardware generations.

## Tokens

| Group | Values | Use |
|---|---|---|
| Type | Figtree. `--text-xs` 13, `--text-sm` 15, `--text` 16, `--text-md` 17, `--text-lg` 20, `--text-xl` 26, `--text-2xl` 32, `--text-hero` 48 | Captions and table meta 13, everything people read and press 15, section titles 20, page titles 32, the live game 48. `--mono` for paths, addresses and code. `.num` for figures that change or line up. |
| Weight | 400, 550, 620, 700 | Text, labels, names and buttons, headings. |
| Space | `--space-1` 4, `1-5` 6, `2` 8, `3` 12, `4` 16, `5` 24, `6` 32, `7` 48, `8` 64 | `--inset` (24, 16 on a phone) from a surface's edge to its content, on every surface. 24 between panels. |
| Shape | `--radius-xs` 6, `-sm` 8, `--radius` 12, `-lg` 18, `-xl` 24, `-pill` | Key caps, chips, controls and covers, surfaces and dialogs, the stage, switches and dots. |
| Surfaces | `--bg`, `--panel`, `--panel-raised`, `--sunken`, `--control`, `--field` | The page, surfaces, what floats, quiet fills and wells, secondary buttons and the selected item, text fields. |
| Text | `--ink`, `--ink-2`, `--muted` | Names and values, sentences, labels and hints. |
| Lines | `--line`, `--line-strong` | Between rows, around fields. |
| Accent | `--accent`, `-strong`, `-ink`, `-soft`, `-line`, `-text` | See rule 1. Words in ruby use `-text`. |
| Status | `--ok`, `--warn`, `--danger`, each with `-soft`, `-line`; `--live` | Danger leans to vermilion so it never reads as the primary ruby. |
| Media | `--media-*` | Text and controls over art and video, dark in both themes. |
| Depth | `--edge`, `--shadow`, `--shadow-raised`, `--shadow-pop` | A surface is a step of tone with a hairline edge. Only menus, dialogs and toasts cast a shadow. |
| Rings | `--ring-selected`, `--ring-hollow`, `--ring-art`, `--ring-media` | A chosen card, an empty state dot, the hairline around art. |
| Motion | 120, 200, 320 ms, and two springs | Hover, reveals, page changes. `--ease-spring` for switch knobs and marks, `--ease-settle` over `--duration-settle` for what opens: Nightjar's own springs. Opacity and transform, except that a list and a disclosure open and close by height (`lib/design/reveal.ts`, `console.css`). A control under the finger dims at once (`--press-opacity`) and never shrinks. What closes fades in 120 ms and is out of reach at once; `Dialog instant` for what somebody may lose the right to see. Zero under reduced motion. |

Text reaches 4.5:1 on everything it is drawn on, focus rings and outlines 3:1. When you draw text on a new background, add the pair to `Tokens.test.mjs`. Every hit target is at least 44 × 44 (`--control-height`).

## Layout

- The rail holds Home, Games, Workstations, Devices, Settings and Help, then Advanced. The PC, its address, version, theme and Sign out are behind the PC button at its foot. On a phone Home, Games, Devices and Settings are a tab bar, and everything else is under its fifth button, Menu.
- One column (`--page-width`) on every page, so nothing jumps. `PageHeader`: title, at most one line under it, at most two actions.
- A row is: art or mark, name with a muted line under it, facts, actions at the end. On a phone the actions move under the text.
- Tables become blocks with their labels when they no longer fit (`Table stack`). No page scrolls sideways at 360 px.
- Use logical properties (`padding-inline`, `text-align: start`). Prose keeps to about 70 characters.

## Components

| Component | Use it for |
|---|---|
| `Button` | `primary` (one per view), `secondary`, `ghost`, `danger`. `busy`, `href`. The label is the outcome ("Unpair", not "OK"). |
| `Panel` | A titled part of a page: heading on the page, content on a surface. `flush` for rows and tables. Inside another surface it is only heading and content. |
| `Disclosure` | What most people never need. `card` folds a panel, `inline` a detail. Every `<summary>` gets the shared chevron from `base.css`. |
| `PlaceList` | Rows that lead somewhere. |
| `Choices` | A choice worth explaining: radio cards with a name and a sentence. |
| `Table` | Data with columns. `library/GameLabel` is the first cell when a row is about a game. |
| `maintenance/Topic` | One thing to check or put right: name, state, sentence, buttons beside it. |
| `StatusPill` | The state of one thing. Always a word. |
| `Badge` | A tag that is not a state ("New"). Rare. |
| `Banner`, `.notice` | A problem on a page with its fix. `notify()` is for passing confirmations. |
| `Dialog`, `confirm()` | Short focused tasks and yes or no. Destructive or stream-ending actions ask first. |
| `EmptyState` | Nothing here yet, and the next step. |
| `Field`, `Input`, `Select`, `Toggle`, `settings/Switch` | Labelled controls. A setting saves itself where the page says so. |
| `ArtStage` | Art as a page's lit background with its words on top: Home's live game, a game's page. |
| `library/AppCover` | A game's cover. Games without art get a drawn one (`cover-generator.ts`), never a grey tile. |
| `overview/LiveCommandStage` | The live game, who plays, how well it runs. Charts under Stream details. |
| `devices/PairingCinema` | Pairing: QR code, PIN and steps that follow the host. |
| `devices/DisplayTopologyCanvas` | The displays drawn to scale where Windows puts them, movable where the page allows it, with a list that says the same in words. |
| `settings/Essentials` | What people come to Settings for. The other tabs hold the rest. |
| `QuickSwitcher` | Ctrl+K: pages, actions, games, devices, settings. What it lists is `lib/quick-switch-70.ts`. |
| `styles/media-plane.css` | On a page's `<main>`, points the theme tokens at the media palette (`/play`, `/guest`). No blur over a playing video: it costs frames on the device that decodes. [Players.browser.cjs](Players.browser.cjs) checks both pages in a browser. |

## Behaviour

- Everything that loads has a loading line or skeleton, an error with Retry (`LoadState`) and an empty state.
- Everything works with the keyboard, with a visible ring. A button that goes away with what it did hands the focus on: `use:returnFocus` from `lib/design/focus.ts`. Icon-only buttons carry their words for screen readers and as a tooltip.
- A disabled control says why.
- A setting that belongs to another one shows only while that one lets it act, right under it (`visible_when` in `rust/core/config/settings.toml`). What this PC can never use is not shown. Only what is blocked for the moment stays, disabled, with its reason. A value changed by hand stays in sight and is always kept, search finds every setting, and where it is not certain that a setting does nothing it stays.
- A busy button keeps its width: the spinner takes the icon's place or stands over the words, and only after 120 ms.
- Deleting a row keeps the keyboard in its list: `{@attach keepRowFocus}` from `lib/design/focus.ts`.
- What only a fill or a shadow shows needs a line in forced colours (`styles/console.css`).

## Screenshots

`PLAYWRIGHT_MODULE=<playwright> CHROMIUM_EXECUTABLE=<chrome> node scripts/screenshots.cjs <dir> <label>` draws every page in light and dark, 1440 and 390 px, against fixtures. It never contacts a host. Narrow it with `SHOT_PAGES=/,/devices`, `SHOT_THEMES=dark`, `SHOT_FORMS=360,1440`, `SHOT_FULL=1`. States: `SHOT_HOME` (`fresh`, `fresh-off`, `ready`, `paired-now`, `streaming`, `warning`), `SHOT_AUTH` (`signed-out`, `setup`), `SHOT_SESSIONS` (`live`, `empty`), `SHOT_CLIPS` (`empty`, `near-full`, `recording`, `off`, `pyrowave`), `SHOT_WORK` (`setup`, `ready`, `live`), `SHOT_DESKTOP=live,files` for the browser desktop (states in [scripts/fake-work.cjs](scripts/fake-work.cjs)), `SHOT_COOP` (`missing`, `failed`, `blocked`, `notice`), `SHOT_USB=repair`, `SHOT_CONFIG='{...}'`. `SHOT_LOGS=1`, `SHOT_TOKENS` (`1`, `many`), `SHOT_BROWSERS=many`, `SHOT_UPDATE=1`, `SHOT_NVIDIA` (`missing`, `download`, `ready`, `failed`). Trouble: `SHOT_HANG` and `SHOT_FAIL` name API paths that never answer or answer with an error, `SHOT_DOWN` (`start`, `1`) is a host that is not there or goes away. `SHOT_MEDIA` (`contrast`, `forced`, `still`) emulates more contrast, forced colours and reduced motion. `SHOT_CHECK=1` prints sideways scrolling, cut text, small targets and controls without a name. `SHOT_SET="PC name=Den;Stream audio=off"` edits controls first, `SHOT_CLICK` and `SHOT_OPEN` (`all`) then press buttons and open folds, `SHOT_LOCALE=de-DE` draws the page in German, `SHOT_TEXT=1` writes its texts instead of a picture, `SHOT_STRESS=de` or `cjk` stretches the texts, `SHOT_ART=1` uses the original demo covers.
