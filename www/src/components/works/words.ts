/** The words around the answers on /works/. The answers themselves are in src/data/works.ts. */

import type { Lang } from '../../i18n/routes.ts'

const en = {
  title: 'Your\u00a0PC. Your\u00a0screen. Your\u00a0steps.',
  /** The title in the browser's tab and in search results: it names what one finds here. */
  tab: 'Devices: graphics cards, TVs, phones, handhelds',
  description:
    'Stream PC games from Radeon, GeForce or Intel graphics to Google TV, Fire TV, LG, Samsung, Steam Deck, phone or laptop: what you get, and how to get there.',
  below: 'Below, you’ll see what every graphics card and every screen can do, and how to set it up step by step.',
  card: 'The graphics card or system of the PC with your games',
  screen: 'The device you play on',
  guess: 'Your browser says this PC has: ',
  stays: 'That stays on your device.',
  second: 'If there is a second card in it, choose “two graphics cards”.',
  yourPc: 'Your PC',
  yourScreen: 'Your screen',
  steps: 'Your steps',
  stages: {
    pc: 'On the PC',
    device: { tv: 'On the TV', handheld: 'On the handheld', phone: 'On the phone or tablet', laptop: 'On the computer you play on' },
    play: 'Connect and play',
  },
  /** Followed by what one can turn on: "HDR, surround sound". */
  more: 'And then: ',
  button: 'Rubylight for your PC',
  /** Where another program streams, as on Linux, only this one comes from here. */
  nightjar: 'Nightjar for your device',
  copy: 'Copy link',
  send: 'Send link',
  copied: 'Copied',
  there: 'It’s in the address bar',
  notes: 'Good to know',
  all: 'Everything at a glance',
  allLead: 'Every row opens its steps and has a link of its own, for when somebody asks.',
  pc: 'The PC with your games',
  rest: 'The rest of your setup',
  windows: { name: 'Your Windows', text: 'Rubylight runs on Windows 10 and 11, on PCs with an Intel or AMD processor (x64).' },
  network: { name: 'Your network', text: 'At home the game goes straight from your PC to your device, over your own network.' },
  hands: { name: 'What you play with', text: 'Whatever you press at your screen happens in the game on the PC.' },
  missing: 'Another card, another screen?',
  missingText: 'Ask on GitHub, and name your graphics card, your version of Windows and the device you want to play on.',
  ask: 'Ask a question',
  checked: 'Checked against version {version} on {day}.',
}

const de: typeof en = {
  title: 'Dein\u00a0PC. Dein\u00a0Bildschirm. Deine\u00a0Schritte.',
  tab: 'Geräte: Grafikkarte, Fernseher, Handy, Handheld',
  description:
    'PC-Spiele streamen mit Radeon, GeForce oder Intel, auf Google TV, Fire TV, LG, Samsung, Steam Deck, Handy oder Laptop: was du bekommst und wie du hinkommst.',
  below: 'Weiter unten steht, was jede Grafikkarte und jeder Bildschirm kann und wie du alles Schritt für Schritt einrichtest.',
  card: 'Grafikkarte oder System des PCs mit deinen Spielen',
  screen: 'Gerät, auf dem du spielst',
  guess: 'Laut deinem Browser steckt in diesem PC: ',
  stays: 'Das bleibt auf deinem Gerät.',
  second: 'Steckt noch eine zweite Karte darin, wähl „zwei Grafikkarten“.',
  yourPc: 'Dein PC',
  yourScreen: 'Dein Gerät',
  steps: 'Deine Schritte',
  stages: {
    pc: 'Am PC',
    device: { tv: 'Am Fernseher', handheld: 'Am Handheld', phone: 'Am Handy oder Tablet', laptop: 'Am Rechner, auf dem du spielst' },
    play: 'Koppeln und spielen',
  },
  more: 'Und dann: ',
  button: 'Rubylight für deinen PC',
  nightjar: 'Nightjar für dein Gerät',
  copy: 'Link kopieren',
  send: 'Link schicken',
  copied: 'Kopiert',
  there: 'Er steht in der Adresszeile',
  notes: 'Gut zu wissen',
  all: 'Alles auf einen Blick',
  allLead: 'Jede Zeile öffnet ihre Schritte und hat einen eigenen Link, falls dich jemand fragt.',
  pc: 'Der PC mit deinen Spielen',
  rest: 'Und was noch dazugehört',
  windows: { name: 'Dein Windows', text: 'Rubylight läuft unter Windows 10 und 11, auf PCs mit einem Prozessor von Intel oder AMD (x64).' },
  network: { name: 'Dein Netzwerk', text: 'Zu Hause geht das Spiel direkt vom PC zu deinem Gerät, über dein eigenes Netzwerk.' },
  hands: { name: 'Womit du spielst', text: 'Was du an deinem Bildschirm drückst, passiert im Spiel auf dem PC.' },
  missing: 'Eine andere Karte, ein anderer Bildschirm?',
  missingText: 'Frag auf GitHub, und nenn deine Grafikkarte, deine Windows-Version und das Gerät, auf dem du spielen willst.',
  ask: 'Frage stellen',
  checked: 'Abgeglichen mit Version {version} am {day}.',
}

export const words: Record<Lang, typeof en> = { en, de }
