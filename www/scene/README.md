# The paper house

The house, the valley, the cabin and the train on the home page. Python scripts fold them in Blender and compute their light once; the page only mixes that light with the colours of the moment (`src/engine/`). Nothing here runs in the normal build: the finished files lie in `public/world/`, `public/og/`, `src/assets/stills/`, `src/assets/boxes/`, `src/assets/rooms/`, `src/assets/devices/`, `src/assets/scenes/`, `src/assets/films/`, `src/components/works/rooms/` and `src/components/foot/`, and three lie beside what uses them: `src/components/home/stills.css`, `src/assets/play-wide.webp` and `src/assets/play-tall.webp`.

## Rules of this world

- Everything is folded from the same white paper. Only glass, devices and hair are darker card.
- There are no lamps that shine. Colour comes from three things: the game on a screen, the ruby in the PC and the moon. At the end of the page the morning shows that everything was white.
- The camera never turns. It stands straight in front of the house and moves its lens, so upright lines stay upright.
- Nobody moves far. Cats turn their heads, ears twitch, thumbs steer: small enough that the light, which was computed for them sitting still, stays true.

## Files

| File | What it does |
| --- | --- |
| `paper.py` | The tools: folding, cutting, joining |
| `house.py`, `land.py`, `people.py`, `things.py` | What stands in the world |
| `world.py` | Puts house and land together |
| `place.py`, `views.py` | Where things stand, and where the camera does |
| `preview.py` | A quick picture, to judge a change |
| `bake.py` | Computes the light and writes `stage.json`, `stage.bin` and one grey picture for each of the six lights |
| `car.py` | The car of the racing game |
| `boxes.py` | The little rooms beside the features: a film of twelve pictures for each |
| `things_in_boxes.py`, `box_tools.py` | What stands in the little rooms, one function for each, and the tools for it |
| `devices.py` | The PC, televisions, phone, handheld and computers that stand on the pages by themselves, and the paper hands that hold a phone |
| `stills.mjs`, `frames.mjs` | The home page's still pictures and the picture for links |
| `rooms.mjs` | The single rooms on `/works/` and `/nightjar/` |
| `apps.mjs`, `app-scenes.mjs` | The apps' real screens in the house: pictures and short films. `setup.mjs` puts setup's window on a monitor for them |
| `valley.mjs` | The view across the valley at the end of every page |
| `game.mjs`, `race.mjs` | Stills of the racing game: the first picture of `/play/` and `game.webp`, which glows on the screens of the folded devices |
| `camera.mjs` | What the scripts for pictures share, and what they need |

Only `src/assets/paper.webp` has no script, the grain on the hills and cards that the pages draw themselves: it was made once from random numbers, in neutral grey, so that it can lie over every colour.

## Change something

You need Python 3.13 with `bpy` 5.3, `numpy` and `pillow` (`pip install bpy numpy pillow`), and `avifenc` and `avifdec` 1.0 or newer. In this folder:

```sh
python preview.py /tmp/house.png house,living 48          # a look, in seconds

python bake.py prepare /tmp/work
python bake.py light /tmp/work night 1024 16              # a draft of the light, about a minute
python bake.py light /tmp/work screens 1024 16
python bake.py light /tmp/work morning 1024 16
python bake.py export /tmp/work ../public/world

python car.py ../public/world/car.bin                     # only if the car has changed
```

For the finished light use `2048 512` instead of `1024 16`. The three runs can go side by side; with 16 threads they took a little over half an hour.

Then take the pictures again, with `npm run dev` in another window:

```sh
SITE=http://127.0.0.1:4321 node stills.mjs
SITE=http://127.0.0.1:4321 node rooms.mjs
SITE=http://127.0.0.1:4321 node valley.mjs
SITE=http://127.0.0.1:4321 node game.mjs                  # only if the game or the car has changed
```

`npm test` notices when a view has changed and the still pictures haven't. The views stand twice, in `views.py` for the light and in `stage.json` for the page; `bake.py export` writes the second from the first.

## What moves

What can move is folded inside `with moving(name, at)` (`paper.py`): that gives it a joint with a name and the point it turns about. `bake.py export` writes the joints into `stage.json` and the number of its joint into every corner. `src/engine/life.ts` decides who does what: it knows the joints by their names, and a part has seven at most.

## The little rooms

Every feature with a picture has a function of its name in `things_in_boxes.py`. It folds the thing as it is at one moment, from 0 to 1, and hangs up its light. `boxes.py` puts it into an open box and makes the film: the light goes on, the thing moves.

```sh
python boxes.py try /tmp/clips.png clips                  # four small, grainy pictures by night and by day, in seconds
THREADS=14 python boxes.py trace /tmp/boxes clips 64      # the whole film, a few minutes
python boxes.py look /tmp/boxes /tmp/clips.png clips      # what came out, at full size
python boxes.py print /tmp/boxes clips                    # the two sheets the page loads, in src/assets/boxes
python boxes.py still /tmp/boxes clips                    # its last moment, sharp, for the opened room: src/assets/rooms
```

`trace` does nothing for a film that is up to date. To give another feature a room, write its function, trace and print it, and name the feature in a page's list (`<Wall>`).

## The devices

`devices.py` folds each device with a function of its own and writes it with a transparent ground, by night and by day. `<Device kind="tv" />` puts it on a page.

```sh
python devices.py try /tmp/devices.png tv,phone           # small and grainy, in seconds
python devices.py trace /tmp/devices all 160              # all of them, about ten minutes
python devices.py print /tmp/devices all                  # the pictures the pages load, in src/assets/devices
```

If one gets another width, `npm test` asks for the new `--wide` in `src/components/Device.astro`.

Their screens show Nightjar's Home, from `src/assets/idle.webp` and `src/assets/shots/`. After `tools/shots` has made those again, trace and print the devices again, too.

`held`, `held-wide` and `held-fold` are hands with a phone in them, upright, sideways and folded open. `print` writes them into this folder, with a hole where the glass is, and says where that hole lies. `app-scenes.mjs` keeps those numbers, and `apps.mjs` lays the app's screen behind the hole, so that the thumbs stay in front of it.

## The apps in the house

`apps.mjs` lights the house with the picture that is on its screens, so a room is as bright as the app in it. The screens come from `tools/shots`, whose README has the one command for all of them.
