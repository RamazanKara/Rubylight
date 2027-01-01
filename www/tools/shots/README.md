# The pictures of the apps

`src/assets/shots` holds real screens of Nightjar and of Rubylight's settings page, in English and German, by night and, where the app has one, by day. Nobody draws them by hand: the apps' own tests paint them, and the settings page is photographed in a browser. Only what they show is made up, and it is the same everywhere: the 36 sample games of the demo, Racing Game running on the Gaming PC and playing on the living room TV, other PCs and devices with plain names, no addresses.

`src/assets/scenes` and `src/assets/films` show the same screens in the paper house, on its televisions and monitors and in paper hands. `scene/app-scenes.mjs` says which screen shines where.

They show version 8.3.1 as it looked on 1 January 2027. To make them again for another version, take a checkout of it, called `<checkout>` below, and an empty folder `<out>`, both as absolute paths. All commands run in `www`.

1. Give the checkout the scenes, and its settings page what it is built with.

   ```sh
   git -C <checkout> apply "$PWD/tools/shots/scenes.patch"
   (cd <checkout>/rust/web && npm ci)
   ```

   The patch changes only the demo and the tests: names for the PCs, room for a phone's status bar, pictures without words, what the camera sees, films, and a running game behind the Control Center. It was made for commit `53ded01f15`; on a later one add `--3way`, and where a line no longer fits, do the same by hand.

2. Take setup's windows on a Windows PC, because only Windows draws them. The test shows each one for a moment and installs nothing. Setup is in English, and only Windows' own button speaks the PC's language: the second run gives it the English word on a German PC.

   ```powershell
   $env:RUBYLIGHT_SETUP_DUMP_DIR = '<setup-de>'; python tools\dev.py cargo -- test --locked -p butterpollo-setup setup_dialog_dump
   $env:RUBYLIGHT_SETUP_DUMP_DIR = '<setup-en>'; $env:RUBYLIGHT_SETUP_DUMP_CANCEL = 'Abbrechen=Cancel'; python tools\dev.py cargo -- test --locked -p butterpollo-setup setup_dialog_dump
   ```

3. Make everything, with `npm run dev` in another window. It takes about six minutes, and the first time the two apps are built before it.

   ```sh
   export SITE=http://127.0.0.1:4321 PLAYWRIGHT=<folder of playwright-core> CHROME=<a Chrome or Chromium>
   sh tools/shots/all.sh <checkout> <out> <setup-en> <setup-de>
   ```

   `all.sh` is a list of commands, and each of them also runs alone. `ONLY=start-scan,picture node scene/apps.mjs <out>/android <out>/desktop <out>/console <out>/setup` puts only these two into the house again. The film of the first game needs ffmpeg.

4. Look at every picture at full size: words cut off, the wrong language, the wrong time of day, an empty cover.

A new screen needs a line in `android.txt`, `desktop.txt` or `console.mjs`, and its words for people who can't see it in `src/data/shots.ts`. A new room with a screen in it needs an entry in `scene/app-scenes.mjs`, and its words in `src/data/scenes.ts`. `convert.mjs` also makes `src/assets/idle.webp`, the screens without words that shine in the paper house; `src/data/idle.ts` says where each one lies.
