/** Every word on /nightjar/ except the installation steps (platforms.ts). German is written on its own, not translated.
 *  What the page says about the app comes from client/docs and client/README.md; tests/nightjar-text.test.ts keeps the
 *  wording rules. */

import { checked } from '../../data/version.ts'
import type { Lang } from '@/i18n/routes.ts'

/** The features on this page's wall (data/features.ts), each in a little room of its own. */
export const little = ['touch-controls', 'gyro', 'magnifier', 'pin-lock', 'clips', 'microphone', 'frame-warp', 'stream-doctor']

/** One row of the table that says how the Control Center opens. */
export interface Opening {
  on: string
  /** The kind of device a visitor may have in front of them, as Center.astro names it. */
  who?: string
  /** Each way is a set of keys pressed together. */
  ways: string[][]
  /** Pressed for a moment instead of tapped. */
  hold?: boolean
}

const en = {
  title: 'Nightjar: PC games on your TV, phone or handheld',
  description:
    'Play your PC games on TV, phone, handheld or laptop: all your PCs in one library, HDR, gyro and touch controls. Free on GitHub, for Rubylight and Sunshine.',
  pictures: {
    home: `Nightjar ${checked.version} with a sample library.`,
    game: `Nightjar ${checked.version} with a sample game. The readings are simulated.`,
    computer: `Nightjar ${checked.version} on a computer.`,
  },

  head: {
    title: 'Nightjar, for the screen you play on.',
    lead: 'Your PC runs the game, and Nightjar brings it to you: on the TV, phone, handheld or laptop, at your screen’s own resolution and refresh rate. It works with Rubylight, Sunshine, Apollo and Vibepollo.',
    pad: 'Try your controller',
  },

  home: {
    title: 'Your last game is already waiting.',
    lead: 'Open Nightjar, and the game you played last fills the screen. One press and you’re back in it. If the PC is asleep, Nightjar wakes it up first.',
    more: 'Below it are the games of all your PCs with their covers, even while a PC sleeps. With Rubylight they are sorted into rows for Steam, Epic Games, GOG and your other launchers.',
  },

  center: {
    title: ['The menu slides in.', 'The game stays.'],
    lead: 'One combination on the controller, and the Control Center opens over the running game. It has the same eight sections on your phone, your TV and your computer. With a second PC, a computer and many Android phones and tablets add a ninth: split screen.',
    /** What each area of the menu is good for, in the order of center/app.ts. */
    sections: [
      'Mouse, overlay, shortcuts',
      'Bitrate, magnifier, and a check-up for the stream',
      'Volume, microphone, balance of game and voices',
      'Save the last moments, or record',
      'Clipboard, files, the PC’s own commands',
      'PC keyboard, USB devices, settings',
      'Who’s playing, and what they may do',
      'Pause the game, or end the session',
      'A second PC’s game beside this one',
    ],
    ways: '“Disconnect” leaves the game running on the PC, “Quit game” closes it. Both are at the bottom of every section.',
    mine: 'On this device, you open it like this. Click the keys:',
    every: 'How it opens on every device',
    openings: [
      { on: 'Android', who: 'android', ways: [['Back'], ['Start', 'Back', 'LB', 'RB']] },
      { on: 'iPhone, iPad', who: 'apple', ways: [['Tap with three fingers'], ['Start', 'Back']] },
      {
        on: 'Windows, Linux',
        who: 'computer',
        ways: [
          ['Ctrl', 'Alt', 'Shift', 'Tab'],
          ['Start', 'Back'],
        ],
      },
      {
        on: 'Mac',
        who: 'mac',
        ways: [
          ['Control', 'Option', 'Shift', 'Tab'],
          ['Start', 'Back'],
        ],
      },
      { on: 'Apple TV', ways: [['Play/Pause'], ['Start', 'Back']] },
      { on: 'LG TV', who: 'lg', ways: [['Start', 'Back'], ['Back']], hold: true },
    ] as Opening[],
    hold: 'held down',
    or: 'or',
    guide: 'On Android, computers and LG TVs, holding the controller’s Guide button works too.',
  },

  screen: {
    title: 'It adapts to your screen.',
    lead: 'Nightjar starts with the resolution and refresh rate of the screen it runs on, and checks beforehand what the device can play. There’s nothing to look up.',
    more: 'With Rubylight, Apollo or Vibepollo on Windows 11, the PC even makes a display in exactly this size, ultrawide included.',
    yours: 'The screen you’re reading this on',
    size: 'pixels',
    rate: 'refresh rate in this browser',
    range: 'dynamic range',
    high: 'HDR',
    standard: 'SDR',
    start: 'Nightjar would start with about {mbps} Mbps here.',
    kept: 'Your browser tells this page, and it goes no further.',
    examples: 'For example',
  },

  pad: {
    title: 'Go on, press something.',
    lead: 'Connect a controller and press a button, or play with the one made of paper. You see what your sticks really do, and what Nightjar makes of it.',
    noscript: 'To play with it, your browser needs JavaScript.',
    paper: 'This one is made of paper, so its sticks stand a little crooked. Press a button on your own controller, and yours takes over.',
    blocked: 'This browser doesn’t show controllers to websites. The one made of paper works all the same.',
    connected: 'That’s what your browser calls it.',
    nameless: 'A controller without a name',
    unknown: 'Your browser doesn’t know how this controller’s buttons are arranged. They light up by number, below.',
    gone: 'Your controller is gone. The one made of paper is back.',
    play: 'Paper controller, played with the keyboard.',
    keys: 'With the keyboard: W A S D for the left stick, I J K L for the right one, the arrow keys, 1 to 4, Q and O for the triggers, E and U above them. Shift goes halfway, Esc stops.',
    left: 'Left stick',
    right: 'Right stick',
    stick: 'your stick',
    shows: 'to the game',
    rests: 'Rests at {n}.',
    reaches: 'Reaches {n} all the way around.',
    circle: 'Turn it in a full circle once.',
    tried: '{n} of {all} buttons tried',
    all: 'All {all} buttons arrived.',
    curve: 'What Nightjar makes of it',
    tilt: 'how far you tilt',
    game: 'how far the game goes',
    /** The workshop on a phone, one task at a time */
    task: 'What to try',
    tasks: { sticks: 'Sticks', zones: 'Dead zones', triggers: 'Triggers', rumble: 'Vibration' },
    app: 'Which Nightjar?',
    android: 'On Android',
    other: 'Everywhere else',
    androidNote:
      'Outside the dead zone, the stick counts exactly as far as you tilt it. Set the dead zone below zero, and small movements jump past the one the game has itself.',
    otherNote: 'On Windows, Linux, Mac, iPhone, iPad, Apple TV and LG TVs, Nightjar spreads the rest of the way over the full range, so every movement starts gently.',
    inner: 'Stick dead zone',
    innerNote: 'Ignores small movements near the center. Raise it when a stick drifts.',
    innerHint: 'Your stick rests at {n}. {least} hides that.',
    outer: 'Stick outer dead zone',
    outerNote: 'Full tilt a little before the rim. Raise it when a stick no longer gets there.',
    outerHint: 'Your stick gets to {n} in every direction. {least} fills the gap.',
    trigger: 'Trigger dead zone',
    triggerNote: 'Ignores a light touch.',
    reset: 'Back to Nightjar’s defaults',
    triggers: 'Triggers',
    rumble: 'Vibration',
    strong: 'Strong motor',
    light: 'Light motor',
    paperRumble: 'The paper one shakes along.',
    noRumble: 'This browser can’t make this controller vibrate.',
    readings: 'New readings a second',
    readingsPaper: 'With your own controller, keep turning a stick, and this counts how often something new arrives.',
    readingsTurn: 'Keep turning a stick.',
    readingsNote: 'That’s what arrives in this browser. Your controller may send more.',
    here: 'All of this runs in your browser, and nothing leaves it.',
    fullTitle: 'The full version is in Nightjar.',
    full: 'There you test every connected controller, set the dead zones for good and give each button a new job. On Android the test also shows motion sensors and touchpad and tries out the lights, if your controller has them.',
    works: 'It works with Xbox, PlayStation, Nintendo Switch Pro, Switch 2 Pro and Steam controllers, up to 16 at the same time.',
    names: {
      xbox: ['A', 'B', 'X', 'Y', 'LB', 'RB', 'LT', 'RT', 'View', 'Menu'],
      nintendo: ['B', 'A', 'Y', 'X', 'L', 'R', 'ZL', 'ZR', 'Minus', 'Plus'],
      playstation: ['Cross', 'Circle', 'Square', 'Triangle', 'L1', 'R1', 'L2', 'R2', 'Create/Share', 'Options'],
      place: [
        'bottom button',
        'right button',
        'left button',
        'top button',
        'left shoulder',
        'right shoulder',
        'left trigger',
        'right trigger',
        'left middle button',
        'right middle button',
      ],
      rest: ['left stick click', 'right stick click', 'D-pad up', 'D-pad down', 'D-pad left', 'D-pad right', 'center button'],
      touchpad: 'touchpad',
      number: 'button {n}',
    },
    more: [
      ['Every button does what you want.', 'Give each button, stick and trigger a new task and try it on the spot. Nightjar remembers it for each controller model.'],
      ['No gyro in your controller?', 'Clip your phone to it and aim by moving both, with Nightjar on Android, iPhone and iPad.'],
      ['Triggers that push back.', 'Rubylight sends the DualSense’s adaptive triggers along with the stream.'],
      ['Windows shortcuts without a keyboard.', 'Turn on the wheel, hold Start, and eight shortcuts are right under your thumb. You choose what goes where.'],
    ],
  },

  move: {
    title: ['Start on the sofa.', 'Finish in bed.'],
    lead: 'Pick the game on the other device and press “Continue here”. Rubylight sends the stream over, and the game keeps running on the PC the whole time.',
    sofa: 'The living room with its TV.',
    bed: 'The bed, with a handheld in both hands.',
    here: 'Continue here',
    back: 'Back to the TV',
  },

  friend: {
    title: 'Bring a friend in with a link.',
    lead: 'You just keep playing. Your friend sees the same picture, hears the same sound and has their own controller.',
    steps: [
      ['You create a link', 'During the game, in the Control Center under “Guests”.'],
      ['They open it in Nightjar', 'No PIN, no open port on your router.'],
      ['You let them in', 'Nightjar asks you first.'],
    ],
    tag: 'One of the things Rubylight adds.',
  },

  wall: { title: 'The little things add up.', lead: 'Eight of {n} features that make an evening easier.' },

  works: {
    title: 'It works with the PC you have.',
    any: 'On every PC',
    anyNames: 'With Rubylight, Sunshine, Apollo, Vibepollo and whatever else works with Moonlight.',
    anyList: [
      'All your PCs in one library',
      'One press wakes a sleeping PC',
      'Pairing with a PIN, no sign-up',
      'Controller, keyboard and mouse',
      'HDR10 and surround sound',
      'Brings you back into the game on its own',
    ],
    more: 'Rubylight adds',
    moreNames: 'Free, for Windows 10 and 11.',
    /** What it is, and where it runs. */
    moreList: [
      ['“Continue here”, and links for friends', ''],
      ['Playing away from home, without a VPN or an open port', ''],
      ['Your own Windows desktop, for working', 'Android, computers'],
      ['HDR10+, HLG and Dolby Vision', 'Android, HLG and Dolby Vision on Windows, too'],
      ['Frame Warp shows your camera turn at the next refresh', 'Android, iPhone, iPad, computers, Apple TV'],
      ['Every button press arrives, even on busy Wi-Fi', `New in ${checked.version}`],
      ['Clips, and pausing the game', ''],
      ['Text and files, both ways', 'Android, iPhone, iPad, computers'],
      ['Plug in a USB device here, use it on the PC', 'Android, computers'],
      ['Pairing by scanning a code', 'Android, iPhone, iPad'],
      ['A row for each launcher', ''],
    ],
    coming: 'Coming from Moonlight?',
    comingText: `On Windows, Mac and Linux, Nightjar brings over the PCs you paired in Moonlight. It offers to do that at the first start, and you play right away. New in ${checked.version}.`,
    comingMore: 'How that works',
    rubylight: 'What Rubylight does on the PC',
  },

  get: {
    title: 'What do you play on?',
    lead: 'Nightjar is free, with no sign-up, no ads and no tracking. On Google Play it costs a little, updates automatically and supports the project. Version 8.1 is on its way there.',
    list: 'Devices',
    needs: 'For',
    updates: 'Updates',
    note: 'Good to know',
    version: 'Version',
    none: 'Nightjar’s own button appears right here.',
    more: 'Other files',
    buy: 'Buy it on Google Play',
    source: 'Nightjar’s source code',
    files: 'All files and checksums',
    guide: 'The whole guide',
    others: 'A Samsung TV, or another screen?',
    othersText: 'On a Samsung TV, you play in the TV’s own browser, with Rubylight on the PC. Any other TV gets Nightjar through a stick with Google TV.',
    othersMore: 'How that works',
  },

  thanks: {
    title: 'Nightjar comes from Moonlight.',
    text: 'It began as a fork of Moonlight Android by Cameron Gutman, Diego Waxemberg, Aaron Neyer, Andrew Hennessy and contributors. Its engine was ported from moonlight-common-c, and the computer app builds on moonlight-qt. Thank you.',
    moonlight: 'Moonlight',
    people: 'Everyone who helped with Nightjar',
    credits: 'Credits and licenses',
  },
}

const de: typeof en = {
  title: 'Nightjar: PC-Spiele auf TV und Handy streamen',
  description:
    'PC-Spiele auf Fernseher, Handy, Handheld oder Laptop: alle PCs in einer Bibliothek, mit HDR, Gyro und Bildschirmtasten. Kostenlos, für Rubylight und Sunshine.',
  pictures: {
    home: `Nightjar ${checked.version} mit einer Beispielbibliothek.`,
    game: `Nightjar ${checked.version} mit einem Beispielspiel. Die Messwerte sind simuliert.`,
    computer: `Nightjar ${checked.version} am Computer.`,
  },

  head: {
    title: 'Nightjar, für den Bildschirm, auf dem du spielst.',
    lead: 'Dein PC rechnet, und Nightjar bringt dir das Spiel: auf Fernseher, Handy, Handheld oder Laptop, in der Auflösung und Bildwiederholrate deines Bildschirms. Es funktioniert mit Rubylight, Sunshine, Apollo und Vibepollo.',
    pad: 'Controller ausprobieren',
  },

  home: {
    title: 'Dein letztes Spiel wartet schon.',
    lead: 'Öffne Nightjar, und das Spiel vom letzten Mal füllt den Bildschirm. Ein Knopfdruck, und du bist wieder drin. Schläft der PC, weckt Nightjar ihn vorher auf.',
    more: 'Darunter stehen die Spiele all deiner PCs mit ihren Covern, auch wenn ein PC gerade schläft. Mit Rubylight sind sie nach Steam, Epic Games, GOG und deinen anderen Launchern geordnet.',
  },

  center: {
    title: ['Das Menü kommt dazu.', 'Das Spiel bleibt.'],
    lead: 'Eine Tastenkombination auf dem Controller, und das Kontrollzentrum öffnet sich über dem laufenden Spiel. Es hat überall dieselben acht Bereiche, auf dem Handy, am Fernseher und am Computer. Mit einem zweiten PC kommt am Computer und auf vielen Android-Handys und -Tablets ein neunter dazu: der geteilte Bildschirm.',
    sections: [
      'Maus, Overlay, Tastenkürzel',
      'Bitrate, Lupe und ein Check für deinen Stream',
      'Lautstärke, Mikrofon, Spiel und Stimmen abmischen',
      'Die letzten Momente sichern oder aufnehmen',
      'Zwischenablage, Dateien, Befehle des PCs',
      'PC-Tastatur, USB-Geräte, Einstellungen',
      'Wer mitspielt und was er darf',
      'Spiel pausieren oder Sitzung beenden',
      'Das Spiel eines zweiten PCs daneben',
    ],
    ways: '„Trennen“ lässt das Spiel auf dem PC weiterlaufen, „Spiel beenden“ schließt es. Beides steht in jedem Bereich ganz unten.',
    mine: 'Auf diesem Gerät öffnest du es so. Klick auf die Tasten:',
    every: 'So öffnest du es auf jedem Gerät',
    openings: [
      { on: 'Android', who: 'android', ways: [['Zurück'], ['Start', 'Back', 'LB', 'RB']] },
      { on: 'iPhone, iPad', who: 'apple', ways: [['Mit drei Fingern tippen'], ['Start', 'Back']] },
      {
        on: 'Windows, Linux',
        who: 'computer',
        ways: [
          ['Strg', 'Alt', 'Umschalt', 'Tab'],
          ['Start', 'Back'],
        ],
      },
      {
        on: 'Mac',
        who: 'mac',
        ways: [
          ['Control', 'Option', 'Umschalt', 'Tab'],
          ['Start', 'Back'],
        ],
      },
      { on: 'Apple TV', ways: [['Play/Pause'], ['Start', 'Back']] },
      { on: 'LG-Fernseher', who: 'lg', ways: [['Start', 'Back'], ['Zurück']], hold: true },
    ] as Opening[],
    hold: 'gedrückt halten',
    or: 'oder',
    guide: 'Auf Android, am Computer und auf LG-Fernsehern kannst du auch die Guide-Taste des Controllers gedrückt halten.',
  },

  screen: {
    title: 'Es richtet sich nach deinem Bildschirm.',
    lead: 'Nightjar startet mit der Auflösung und Bildwiederholrate des Bildschirms, auf dem es läuft, und prüft vorher, was das Gerät abspielen kann. Da gibt es nichts nachzuschlagen.',
    more: 'Mit Rubylight, Apollo oder Vibepollo unter Windows 11 legt der PC sogar ein Display in genau dieser Größe an, auch in Ultrabreit.',
    yours: 'Der Bildschirm, auf dem du das hier liest',
    size: 'Pixel',
    rate: 'Bildwiederholrate in diesem Browser',
    range: 'Dynamikumfang',
    high: 'HDR',
    standard: 'SDR',
    start: 'Nightjar würde hier mit etwa {mbps} Mbit/s starten.',
    kept: 'Das verrät dein Browser dieser Seite, und dabei bleibt es.',
    examples: 'Zum Beispiel',
  },

  pad: {
    title: 'Na los, drück mal was.',
    lead: 'Schließ einen Controller an und drück eine Taste, oder spiel mit dem aus Papier. Du siehst, was deine Sticks wirklich machen und was Nightjar daraus macht.',
    noscript: 'Zum Ausprobieren braucht dein Browser JavaScript.',
    paper: 'Der hier ist aus Papier, darum stehen seine Sticks ein wenig schief. Drück auf deinem eigenen Controller eine Taste, und du siehst deinen.',
    blocked: 'Dieser Browser zeigt Webseiten keine Controller. Der aus Papier geht trotzdem.',
    connected: 'So nennt ihn dein Browser.',
    nameless: 'Ein Controller ohne Namen',
    unknown: 'Dein Browser weiß nicht, wie die Tasten dieses Controllers angeordnet sind. Sie leuchten unten nach Nummern auf.',
    gone: 'Dein Controller ist weg. Der aus Papier ist wieder da.',
    play: 'Controller aus Papier, spielbar mit der Tastatur.',
    keys: 'Mit der Tastatur: W A S D für den linken Stick, I J K L für den rechten, die Pfeiltasten, 1 bis 4, Q und O für die Trigger, E und U darüber. Mit Umschalt geht es nur halb so weit, mit Esc hörst du auf.',
    left: 'Linker Stick',
    right: 'Rechter Stick',
    stick: 'dein Stick',
    shows: 'im Spiel',
    rests: 'Ruht bei {n}.',
    reaches: 'Kommt rundum auf {n}.',
    circle: 'Dreh ihn einmal ganz im Kreis.',
    tried: '{n} von {all} Tasten ausprobiert',
    all: 'Alle {all} Tasten sind angekommen.',
    curve: 'Das macht Nightjar daraus',
    tilt: 'so weit neigst du ihn',
    game: 'so weit geht das Spiel mit',
    task: 'Was du ausprobierst',
    tasks: { sticks: 'Sticks', zones: 'Totzonen', triggers: 'Trigger', rumble: 'Vibration' },
    app: 'Welches Nightjar?',
    android: 'Auf Android',
    other: 'Überall sonst',
    androidNote:
      'Außerhalb der Totzone zählt der Stick genau so weit, wie du ihn neigst. Stell sie unter null, und kleine Bewegungen überspringen die Totzone, die das Spiel selbst hat.',
    otherNote:
      'Unter Windows, Linux und macOS, auf iPhone, iPad, Apple TV und LG-Fernsehern verteilt Nightjar den restlichen Weg auf den ganzen Bereich. So beginnt jede Bewegung sanft.',
    inner: 'Stick-Totzone',
    innerNote: 'Ignoriert kleine Bewegungen nahe der Mitte. Mehr davon hilft, wenn ein Stick driftet.',
    innerHint: 'Dein Stick ruht bei {n}. Mit {least} fällt das nicht mehr auf.',
    outer: 'Äußere Stick-Totzone',
    outerNote: 'Voller Ausschlag schon kurz vor dem Rand. Hilft, wenn ein Stick nicht mehr ganz hinkommt.',
    outerHint: 'Dein Stick kommt in jeder Richtung auf {n}. {least} füllen die Lücke.',
    trigger: 'Trigger-Totzone',
    triggerNote: 'Ignoriert eine leichte Berührung.',
    reset: 'Zurück zu den Standardwerten',
    triggers: 'Trigger',
    rumble: 'Vibration',
    strong: 'Starker Motor',
    light: 'Leichter Motor',
    paperRumble: 'Der aus Papier wackelt mit.',
    noRumble: 'Dieser Browser kann diesen Controller nicht vibrieren lassen.',
    readings: 'Neue Messwerte pro Sekunde',
    readingsPaper: 'Dreh bei deinem eigenen Controller einen Stick immer weiter, dann zählt das hier, wie oft etwas Neues ankommt.',
    readingsTurn: 'Dreh einen Stick immer weiter.',
    readingsNote: 'So viele kommen in diesem Browser an. Dein Controller schickt vielleicht mehr.',
    here: 'Das alles läuft in deinem Browser, und nichts davon verlässt ihn.',
    fullTitle: 'Die vollständige Fassung steckt in Nightjar.',
    full: 'Dort testest du jeden angeschlossenen Controller, stellst die Totzonen dauerhaft ein und gibst jeder Taste eine andere Aufgabe. Auf Android zeigt der Test auch Bewegungssensoren und Touchpad und probiert die Lichter aus, wenn dein Controller welche hat.',
    works: 'Nightjar funktioniert mit Xbox-, PlayStation-, Switch-Pro-, Switch-2-Pro- und Steam-Controllern, bis zu 16 gleichzeitig.',
    names: {
      xbox: ['A', 'B', 'X', 'Y', 'LB', 'RB', 'LT', 'RT', 'Ansicht', 'Menü'],
      nintendo: ['B', 'A', 'Y', 'X', 'L', 'R', 'ZL', 'ZR', 'Minus', 'Plus'],
      playstation: ['Kreuz', 'Kreis', 'Quadrat', 'Dreieck', 'L1', 'R1', 'L2', 'R2', 'Create/Share', 'Options'],
      place: [
        'untere Taste',
        'rechte Taste',
        'linke Taste',
        'obere Taste',
        'linke Schulter',
        'rechte Schulter',
        'linker Trigger',
        'rechter Trigger',
        'linke Mitteltaste',
        'rechte Mitteltaste',
      ],
      rest: ['linker Stick gedrückt', 'rechter Stick gedrückt', 'Steuerkreuz hoch', 'Steuerkreuz runter', 'Steuerkreuz links', 'Steuerkreuz rechts', 'mittlere Taste'],
      touchpad: 'Touchpad',
      number: 'Taste {n}',
    },
    more: [
      [
        'Jede Taste, wie du sie willst.',
        'Gib Tasten, Sticks und Triggern eine neue Aufgabe und probier sie sofort aus. Nightjar merkt sie sich für jedes Controller-Modell.',
      ],
      ['Dein Controller hat keinen Gyro?', 'Klemm dein Handy daran und ziele, indem du beide bewegst. Das geht mit Nightjar auf Android, iPhone und iPad.'],
      ['Trigger, die sich wehren.', 'Rubylight schickt die adaptiven Trigger des DualSense mit in den Stream.'],
      ['Windows-Kürzel ohne Tastatur.', 'Schalte das Rad ein, halte Start gedrückt, und acht Kürzel liegen unter deinem Daumen. Was wo liegt, bestimmst du.'],
    ],
  },

  move: {
    title: ['Auf dem Sofa anfangen.', 'Im Bett weiterspielen.'],
    lead: 'Wähl das Spiel auf dem anderen Gerät und drück „Hier fortsetzen“. Rubylight schickt den Stream hinüber, und das Spiel läuft auf dem PC die ganze Zeit weiter.',
    sofa: 'Das Wohnzimmer mit dem Fernseher.',
    bed: 'Das Bett, mit einem Handheld in beiden Händen.',
    here: 'Hier fortsetzen',
    back: 'Zurück auf den Fernseher',
  },

  friend: {
    title: 'Hol jemanden mit einem Link dazu.',
    lead: 'Du spielst einfach weiter. Dein Gast sieht dasselbe Bild, hört denselben Ton und hat seinen eigenen Controller.',
    steps: [
      ['Du erstellst einen Link', 'Mitten im Spiel, im Kontrollzentrum unter „Gäste“.'],
      ['Dein Gast öffnet ihn in Nightjar', 'Ohne PIN und ohne offenen Port am Router.'],
      ['Du lässt ihn rein', 'Nightjar fragt dich vorher.'],
    ],
    tag: 'Das kommt mit Rubylight dazu.',
  },

  wall: { title: 'Auch die kleinen Dinge zählen.', lead: 'Acht von {n} Funktionen, die dir den Abend leichter machen.' },

  works: {
    title: 'Es passt zu dem PC, den du hast.',
    any: 'An jedem PC',
    anyNames: 'Mit Rubylight, Sunshine, Apollo, Vibepollo und allem, was sonst mit Moonlight funktioniert.',
    anyList: [
      'Alle deine PCs in einer Bibliothek',
      'Ein Knopfdruck weckt den schlafenden PC',
      'Koppeln mit PIN, ohne Registrierung',
      'Controller, Tastatur und Maus',
      'HDR10 und Surround-Ton',
      'Bringt dich von allein zurück ins Spiel',
    ],
    more: 'Mit Rubylight kommt dazu',
    moreNames: 'Kostenlos, für Windows 10 und 11.',
    moreList: [
      ['„Hier fortsetzen“ und Links für Gäste', ''],
      ['Unterwegs spielen, ohne VPN und ohne offenen Port', ''],
      ['Dein eigener Windows-Desktop zum Arbeiten', 'Android, Computer'],
      ['HDR10+, HLG und Dolby Vision', 'Android, HLG und Dolby Vision auch unter Windows'],
      ['Frame Warp zeigt deine Kameradrehung schon beim nächsten Bildwechsel', 'Android, iPhone, iPad, Computer, Apple TV'],
      ['Jeder Tastendruck kommt an, auch im vollen WLAN', `Neu in ${checked.version}`],
      ['Clips, und das Spiel pausieren', ''],
      ['Text und Dateien in beide Richtungen', 'Android, iPhone, iPad, Computer'],
      ['Ein USB-Gerät hier einstecken, am PC benutzen', 'Android, Computer'],
      ['Koppeln per QR-Code', 'Android, iPhone, iPad'],
      ['Eine Reihe für jeden Launcher', ''],
    ],
    coming: 'Du kommst von Moonlight?',
    comingText: `Unter Windows, Mac und Linux übernimmt Nightjar die PCs, die du mit Moonlight gekoppelt hast. Beim ersten Start bietet es dir das an, und du spielst gleich los. Neu in ${checked.version}.`,
    comingMore: 'So geht das (Englisch)',
    rubylight: 'Was Rubylight auf dem PC macht',
  },

  get: {
    title: 'Worauf spielst du?',
    lead: 'Nightjar ist kostenlos, ohne Registrierung, Werbung und Tracking. Bei Google Play kostet es ein wenig, aktualisiert sich von selbst und unterstützt das Projekt. Version 8.1 ist dorthin unterwegs.',
    list: 'Geräte',
    needs: 'Für',
    updates: 'Updates',
    note: 'Gut zu wissen',
    version: 'Version',
    none: 'Der Knopf für Nightjar erscheint genau hier.',
    more: 'Weitere Dateien',
    buy: 'Bei Google Play kaufen',
    source: 'Quellcode von Nightjar',
    files: 'Alle Dateien und Prüfsummen',
    guide: 'Die ganze Anleitung (Englisch)',
    others: 'Ein Samsung-Fernseher oder ein ganz anderer Bildschirm?',
    othersText: 'Auf einem Samsung-Fernseher spielst du mit Rubylight im Browser des Fernsehers. Auf jeden anderen kommt Nightjar mit einem Google-TV-Stick.',
    othersMore: 'So geht das',
  },

  thanks: {
    title: 'Nightjar kommt von Moonlight.',
    text: 'Es begann als Fork von Moonlight Android von Cameron Gutman, Diego Waxemberg, Aaron Neyer, Andrew Hennessy und weiteren. Sein Kern ist aus moonlight-common-c hervorgegangen, und die App für Computer baut auf moonlight-qt auf. Danke.',
    moonlight: 'Moonlight',
    people: 'Alle, die an Nightjar mitgewirkt haben',
    credits: 'Mitwirkende und Lizenzen',
  },
}

export type Words = typeof en
export const words: Record<Lang, Words> = { en, de }
