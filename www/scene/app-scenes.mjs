/** What apps.mjs draws: which room, seen from where, with which of the apps' real screens in it.
 *
 *  `place` is a view of the stage and `view` what differs from it, `area` is where that view's box lies in the picture.
 *  `shows` names a PNG for each screen of the house, `plays` the screens that run the racing game itself. */

/** The paper hands. `glass` is where its hole lies in the picture (devices.py prints it): left, top, right and bottom, as parts of it.
 *  `corner` is how round the screen's corners are, as a part of its width, and `crease` says that it folds in the middle. */
export const hands = {
  held: { glass: [0.25618, 0.01995, 0.51097, 0.43736], corner: 0.12 },
  'held-wide': { glass: [0.31417, 0.07044, 0.68579, 0.30183], corner: 0.05 },
  'held-fold': { glass: [0.32154, 0.02219, 0.67808, 0.47768], corner: 0.05, crease: true },
}

/** The PC under the roof: its monitor from nearby, with the case and its ruby beside it. */
const desk = { place: 'study', view: { eye: [0.35, 0.2, 9.6], pitch: -4, box: [-0.74, 1.3, 8.8, 9.66], depth: 2.91 } }
/** Its monitor, and a bit of the desk. */
const step = { ...desk, view: { ...desk.view, eye: [0.02, 0.2, 9.6], box: [-0.74, 0.34, 8.95, 9.66] }, area: [0.05, 0.95, 0.2, 0.94], size: [1260, 840] }
/** Only the monitor, large enough to read. */
const monitor = { place: 'study', view: { eye: [-0.1, 0.2, 9.6], pitch: -4, box: [-0.74, 0.34, 8.95, 9.66], depth: 2.91 }, area: [0.05, 0.95, 0.07, 0.95] }
/** The television: from nearby, and with the people before it. */
const tv = { place: 'living', view: { box: [-1.06, 1.3, 6.02, 7.45] }, area: [0.06, 0.94, 0.06, 0.95], glow: 1.8 }
const sofa = { place: 'living', there: ['in living'], area: [0.2, 0.9, 0.1, 0.86] }

const wide = [1280, 800]
/** By night the hand that holds a phone takes the colour of the room it is in. */
const [ruby, dusk] = [[1.5, 0.78, 0.74], [1.42, 0.82, 0.76]]

/** `hand` is a phone in paper hands before the room: `of` says which ones, `shows` what is on its screen, `at` where its middle is
 *  and `high` how high it is, as parts of the picture. */

export const scenes = {
  // What the camera of Nightjar's scan page looks at. The Android test takes it from here (tools/shots/android.txt).
  'seen-by-phone': { place: 'study', view: { eye: [0.1, 1, 9.36], pitch: -2, box: [-0.0285, 0.2145, 9.1965, 9.4395], depth: 2.91 }, area: [0.19, 0.81, 0.329, 0.671], size: [1080, 1957], shows: { monitor: 'console-pair-{lang}-{time}' }, to: 'android' },

  // The way to the first game: install, a password, pair, play. The last one is a film.
  'start-install': { ...step, shows: { monitor: 'setup-{lang}-{time}' } },
  'start-account': { ...step, shows: { monitor: 'console-account-{lang}-{time}' } },
  'start-scan': { ...step, view: { ...desk.view, box: [-0.69, 0.6, 8.9, 9.66] }, area: [0.02, 0.98, 0.1, 0.94], shows: { monitor: 'console-pair-{lang}-{time}' }, hand: { shows: 'phone-read-{lang}-{time}', at: [0.815, 0.53], high: 0.86, night: ruby } },
  'start-pin': { ...step, shows: { monitor: 'console-request-{lang}-{time}' } },

  // One for each part of the features page.
  picture: { ...tv, size: wide, shows: { tv: 'cc-picture-tv-dark-{lang}-1-still' } },
  sound: { place: 'bed', there: ['in bed'], area: [0.12, 0.98, -0.06, 0.72], size: wide, shows: { handheld: 'cc-audio-handheld-dark-{lang}-1-still' } },
  controls: { ...monitor, size: wide, shows: { monitor: 'in-monitor-controllers-{lang}-{time}' } },
  games: { ...sofa, size: wide, shows: { tv: 'in-tv-games-{lang}' } },
  playing: { ...sofa, size: wide, plays: ['tv'], hand: { shows: 'phone-home-{lang}-{time}', at: [0.74, 0.52], high: 0.88, night: dusk } },
  together: { ...sofa, size: wide, langs: ['en'], shows: { tv: 'two-games' } },
  away: { place: 'train', area: [0.08, 0.92, 0.04, 0.96], size: wide, moon: [0.13, 0.82], shows: { train: 'touch-phoneland-dark-{lang}-1-still' } },
  // its white page lights the dark kitchen, so it stays by night
  work: { place: 'kitchen', there: ['in kitchen'], area: [0.1, 0.9, 0.08, 1], size: wide, shows: { laptop: 'in-laptop-files-{lang}-day' } },

  // The screens Nightjar plays on, for its own page. The PC glows under the roof, and the game is in the garden.
  touch: { place: 'house', view: { box: [-2.9, 2.9, 7.3, 11.9] }, area: [0.27, 0.73, 0.462, 0.968], size: wide, moon: [0.13, 0.85], hand: { of: 'held-wide', shows: 'touch-phoneland-dark-{lang}-1-still', at: [0.5, 0.66], high: 0.47 } },
  unfolded: { place: 'kitchen', view: { eye: [-0.56, -0.6, 1.9], pitch: -8, box: [-1.3, 1.3, 0.5, 2.3] }, area: [0, 1, 0, 1], size: wide, hand: { of: 'held-fold', shows: 'fold-home-{lang}-{time}', at: [0.5, 0.49], high: 0.74 } },
  wheel: { place: 'bed', view: { box: [0.275, 0.565, 3.64, 3.8] }, there: ['in bed'], area: [0.02, 0.98, 0.14, 0.84], size: wide, shows: { handheld: 'wheel-handheld-dark-{lang}-1-still' } },

  yours: { place: 'cabin', area: [0.2, 0.96, 0.06, 0.94], moon: [0.16, 0.86], size: wide, langs: ['en'], shows: { cabin: 'idle-laptop' }, hand: { shows: 'look-high-score', at: [0.66, 0.52], high: 0.88 } },
}

export const films = {
  // Play: a game is started and runs, and then the remote looks for the next one. It begins with the button that starts it,
  // so that the still says what the film does.
  'start-play': {
    ...sofa, size: [1184, 1008], area: [0.13, 0.95, 0.1, 0.84], fps: 30, on: 'tv', plays: ['tv'], frames: 'in-tv-play-{lang}-{n}', poster: 0,
    /** The app's pictures come 20 times a second: from `from` the page stands still, from `press` "Play" is chosen. The game fades
     *  in over the last of them. */
    moments(frame, has) {
      const [from, press, fade, runs, out] = [19, 72, 10, 84, 12]
      let last = from
      while (has(`in-tv-play-{lang}-${String(last + 1).padStart(4, '0')}`)) last++
      const app = (first, last) => Array.from({ length: Math.floor((last - first + 1) * 1.5) }, (_, i) => ({ shows: frame(first + Math.floor(i / 1.5)), playing: 0 }))
      const into = Array.from({ length: fade }, (_, i) => ({ shows: frame(last), playing: (i + 1) / fade }))
      const game = Array.from({ length: runs }, () => ({ shows: frame(last), playing: 1 }))
      const back = Array.from({ length: out }, (_, i) => ({ shows: frame(from), playing: 1 - (i + 1) / out }))
      return [...app(press, last), ...into, ...game, ...back, ...app(from, press - 1)]
    },
  },
}
