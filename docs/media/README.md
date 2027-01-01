# The README's pictures and films

[For developers](../README.md#for-developers) › The README's pictures and films

Every picture shows the product itself: the console, Nightjar's own screens, the couch menu, the installer and the
racing game from the website. The answers behind them are made up, the library is Nightjar's sample library with
original art, and no reading in them is a measurement. The README says so below its first picture.

| Folder | What is in it |
| --- | --- |
| `readme/` | The README's pictures, films, buttons and wordmark |
| `showcase/` | Pictures in the guides |
| `covers/` | Covers of the sample games in the guides' pictures |
| `apps/` | The scenes Nightjar draws for the pictures |

## Make them again

All captures go into one folder, called `<captures>` here. Take the part you need: a change in the console needs only
step 1 and step 5.

1. **The console, its pages for a browser, the panel on a Steam Deck and the game.** With Node.js 22, Playwright and a
   Chromium:

   ```sh
   (cd rust/web && npm ci)
   (cd rust/decky && npm ci && npm run preview)
   export PLAYWRIGHT_MODULE=/path/to/node_modules/playwright CHROMIUM_EXECUTABLE=/path/to/chrome
   node docs/media/capture_readme.cjs <captures>/console
   ```

   A name after the folder takes one part, such as `stills`. The head of the script lists the parts, and the variables
   that take only some pictures again.

2. **Nightjar's screens.** With the Android SDK and Rust: `docs/media/capture_apps.sh <captures>`

3. **The couch menu,** drawn by the host's own test on Linux or Windows:

   ```sh
   RUBYLIGHT_COUCH_MENU_DUMP_DIR=<captures>/couch RUBYLIGHT_COUCH_MENU_DUMP_SIZES=3840x2160 \
     python3 tools/dev.py cargo -- test --locked -p butterpollo-session couch_menu_render_dump
   ```

4. **The installer,** on a Windows PC: the same with `RUBYLIGHT_SETUP_DUMP_DIR=<captures>/setup` and
   `-p butterpollo-setup setup_dialog_dump`.

5. **Put them together:** `python3 docs/media/build_readme_media.py <captures>`, or only some with their names, such as
   `hero why`. `README_OUT=<folder>` writes them somewhere else, to look at them first. Needs Pillow.

`build_readme_buttons.py` draws the buttons, and `wordmark.py` the name with its version.

## Rules for a new picture

- It shows something the current release does, in the sample library: no real names, addresses, PC names or games.
- Each wide picture has one of its own for a phone, `<name>-phone.webp`. Each film has `<name>-still.webp`, for whoever
  asks for less motion, and lasts three to eight seconds.
- All of them together stay below 6 MB.
- The README gives each one a description (`alt`) that says what it shows, with the words that stand in it.
- The README's column is 838 pixels wide on a desktop, about 520 on an opened foldable and 294 on a small phone. Look at
  the page in all three, light and dark.
