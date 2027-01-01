/** The home page's words. They say what one gets; how to set it up stands in the guides behind the links. Every line has
 *  to be true as it stands: docs/, client/docs/ and data/features.ts are the sources. */

import * as measured from '../../data/one.ts'
import { said } from '../../data/one.ts'
import type { SceneName } from '../../data/scenes.ts'
import type { Text } from '../../data/text.ts'
import { checked } from '../../data/version.ts'
import type { Route } from '../../i18n/routes.ts'

interface StopText {
  /** The section's anchor, the same in both languages. */
  id: string
  /** Its place in the journey; see engine/places.ts. */
  stop: number
  title: Text
  text: Text
  points: Text[]
  more: { text: Text; route: Route; at?: string }
}

export const meta = {
  title: { en: 'Rubylight: stream PC and Mac games to TV, phone or handheld', de: 'Rubylight: PC- und Mac-Spiele auf TV und Handy streamen' },
  description: {
    en: 'Stream games from Windows, Mac or Linux to your TV, phone, Steam Deck or laptop. Play in up to 8K and HDR with low delay. Free and open source.',
    de: 'Streame Spiele von Windows, Mac oder Linux auf TV, Handy, Steam Deck oder Laptop. Spiel mit wenig Verzögerung in bis zu 8K und HDR. Kostenlos und quelloffen.',
  },
} satisfies Record<string, Text>

export const hero = {
  /** Its two halves: the line breaks between them wherever there is room for that. */
  title: { en: ['Play your games', 'in any room.'], de: ['Deine Spiele', 'in jedem Zimmer.'] },
  lead: {
    en: 'Rubylight streams them from your Windows PC, Linux PC or Mac. Nightjar shows them on your TV, phone, handheld or laptop.',
    de: 'Rubylight streamt sie von deinem Windows-PC, Linux-PC oder Mac. Nightjar zeigt sie auf Fernseher, Handy, Handheld oder Laptop.',
  },
  pc: { en: 'Get Rubylight', de: 'Rubylight holen' },
  nightjar: { en: 'Get Nightjar', de: 'Nightjar holen' },
  /** On a phone or tablet. */
  hand: {
    pc: { en: '1. PC or Mac', de: '1. PC oder Mac' },
    send: { en: 'Send the link', de: 'Link senden' },
    here: { en: '2. On this device', de: '2. Auf diesem Gerät' },
    free: { en: 'Free and open source, no sign-up.', de: 'Kostenlos und quelloffen, ohne Registrierung.' },
  },
  shared: { en: 'Open this on the PC or Mac with your games: rubylight.de/pc', de: 'Auf dem PC oder Mac mit deinen Spielen öffnen: rubylight.de/pc' },
  /** The first of the facts leads to the part of the page that shows it. */
  delay: { en: 'Low delay, measured', de: 'Wenig Verzögerung, nachgemessen' },
  facts: {
    en: [
      'Up to 500 fps, with VRR',
      'Up to 8K, in HDR',
      'Your launchers, one library',
      'Friends join in the browser',
      'Free and open source, no sign-up',
    ],
    de: [
      'Bis zu 500 fps, mit VRR',
      'Bis zu 8K, in HDR',
      'Deine Launcher, eine Bibliothek',
      'Freunde spielen im Browser mit',
      'Kostenlos, quelloffen, ohne Registrierung',
    ],
  },
  switching: { en: 'On Sunshine, Apollo or Vibepollo? Your devices stay paired.', de: 'Du nutzt Sunshine, Apollo oder Vibepollo? Deine Geräte bleiben gekoppelt.' },
}

export const stage = {
  label: {
    en: 'A house folded from white paper at night, cut open toward you. A small racing game runs on one of its screens and lights the room.',
    de: 'Ein aus weißem Papier gefaltetes Haus bei Nacht, zu dir hin offen. Auf einem der Bildschirme läuft ein kleines Rennspiel und beleuchtet das Zimmer.',
  },
  drive: { en: 'Take the wheel', de: 'Selbst fahren' },
  done: { en: 'Get up', de: 'Aufstehen' },
  keys: { en: 'Arrow keys or a controller. Esc goes back.', de: 'Pfeiltasten oder Controller. Mit Esc geht es zurück.' },
  touch: { en: 'Hold and slide to steer.', de: 'Zum Lenken halten und schieben.' },
  pause: { en: 'Pause all motion', de: 'Bewegung anhalten' },
  go: { en: 'Resume motion', de: 'Bewegung fortsetzen' },
  note: { en: 'This little game runs right here, in your browser.', de: 'Dieses kleine Spiel läuft direkt hier, in deinem Browser.' },
} satisfies Record<string, Text>

/** The whole house: a sentence whose parts lead to the rooms and, pointed at, light the screen there. */
export const rooms = {
  title: { en: 'One PC. Every screen you own.', de: 'Ein PC. Jeder Bildschirm, den du hast.' },
  sentence: [
    { text: { en: 'Play ', de: 'Spiel ' } },
    { text: { en: 'on the TV', de: 'am Fernseher' }, leads: 'sofa', lights: 'tv' },
    { text: { en: ' from the sofa and ', de: ' vom Sofa aus und ' } },
    { text: { en: 'on a handheld', de: 'auf dem Handheld' }, leads: 'bed', lights: 'handheld' },
    { text: { en: ' in bed. Work ', de: ' im Bett. Arbeite ' } },
    { text: { en: 'on the laptop', de: 'am Laptop' }, leads: 'kitchen-table', lights: 'laptop' },
    { text: { en: ' while someone else plays. Let ', de: ', während jemand anders spielt. Lass ' } },
    { text: { en: 'a friend', de: 'einen Freund' }, leads: 'friend', lights: 'friend' },
    { text: { en: ' join in, or keep playing ', de: ' mitspielen, oder spiel ' } },
    { text: { en: 'on the train', de: 'im Zug' }, leads: 'train', lights: 'train' },
    { text: { en: '.', de: ' weiter.' } },
  ] as { text: Text; leads?: string; lights?: 'tv' | 'handheld' | 'laptop' | 'friend' | 'train' }[],
  systems: {
    en: 'Nightjar runs on Android, Windows, macOS, Linux, iPhone, iPad, Apple TV and LG TVs. Xbox and Samsung TVs play along with Moonlight or right in the browser.',
    de: 'Nightjar läuft auf Android, Windows, macOS, Linux, iPhone, iPad, Apple TV und LG-Fernsehern. Xbox und Samsung-Fernseher spielen mit Moonlight oder direkt im Browser mit.',
  },
  more: { en: 'All devices', de: 'Alle Geräte' },
}

/** How one starts: three pictures of the real thing (data/scenes.ts), and a line below each of them. */
export const start = {
  title: { en: 'Install, scan, play.', de: 'Installieren, scannen, spielen.' },
  lead: { en: 'No sign-up, and nothing to change on your router.', de: 'Ohne Registrierung, und am Router stellst du nichts um.' },
  steps: [
    {
      scene: 'start-install',
      title: { en: 'Install Rubylight', de: 'Rubylight installieren' },
      text: { en: 'On the PC or Mac with your games.', de: 'Auf dem PC oder Mac mit deinen Spielen.' },
    },
    {
      scene: 'start-scan',
      title: { en: 'Scan the code', de: 'Code scannen' },
      text: { en: 'With Nightjar on your phone. On the TV, a PIN does it.', de: 'Mit Nightjar auf dem Handy. Am Fernseher geht es mit einer PIN.' },
    },
    {
      scene: 'start-play',
      film: true,
      title: { en: 'Play', de: 'Spielen' },
      text: { en: 'The games from all your launchers are already there.', de: 'Die Spiele aus all deinen Launchern sind schon da.' },
    },
  ],
  sample: {
    en: `Version ${checked.version} with a sample library. The games and readings in the pictures are made up.`,
    de: `Version ${checked.version} mit einer Beispielbibliothek. Spiele und Messwerte in den Bildern sind erfunden.`,
  },
} satisfies { title: Text; lead: Text; steps: { scene: SceneName; film?: true; title: Text; text: Text }[]; sample: Text }

export const places = { title: { en: 'The PC stays put. The game comes along.', de: 'Der PC bleibt stehen. Das Spiel kommt mit.' } } satisfies Record<string, Text>

export const stops: StopText[] = [
  {
    id: 'sofa',
    stop: 2,
    title: { en: 'On the sofa, on the TV', de: 'Auf dem Sofa, am Fernseher' },
    text: {
      en: 'Your PC does the work in another room, and your biggest screen is all yours.',
      de: 'Dein PC macht die Arbeit in einem anderen Zimmer, und dein größter Bildschirm gehört ganz dir.',
    },
    points: [
      { en: '4K, 120 fps and Dolby Vision', de: '4K, 120 fps und Dolby Vision' },
      { en: 'Surround sound up to 7.1.4', de: 'Surround-Ton bis 7.1.4' },
      { en: 'One press wakes the PC and starts your game', de: 'Ein Knopfdruck weckt den PC und startet dein Spiel' },
    ],
    more: { text: { en: 'Find your TV', de: 'Deinen Fernseher finden' }, route: 'works', at: 'on-the-tv' },
  },
  {
    id: 'bed',
    stop: 3,
    title: { en: 'In bed, on a handheld', de: 'Im Bett, auf dem Handheld' },
    text: {
      en: 'Press “Continue here”, and about two seconds later you’re right back where you left off.',
      de: 'Drück „Hier fortsetzen“, und etwa zwei Sekunden später bist du wieder mittendrin.',
    },
    points: [
      { en: 'A picture in exactly your handheld’s shape', de: 'Ein Bild genau in der Form deines Handhelds' },
      { en: 'Gyro and back buttons work in the game', de: 'Gyro und Rücktasten funktionieren im Spiel' },
      { en: 'Stop mid-fight, pick it up after dinner', de: 'Mitten im Kampf anhalten, nach dem Essen weiterspielen' },
    ],
    more: { text: { en: 'What Nightjar can do', de: 'Was Nightjar kann' }, route: 'nightjar' },
  },
  {
    id: 'kitchen-table',
    stop: 5,
    title: { en: 'One PC, two people', de: 'Ein PC, zwei Leute' },
    text: {
      en: 'Someone plays upstairs. At the kitchen table, you work on the same PC, on your own Windows desktop.',
      de: 'Oben spielt jemand. Du arbeitest am Küchentisch auf demselben PC, in einem eigenen Windows-Desktop.',
    },
    points: [
      { en: 'Separate windows, or the whole desktop', de: 'Einzelne Fenster oder der ganze Desktop' },
      { en: 'Your own keyboard, mouse, clipboard and sound', de: 'Eigene Tastatur, Maus, Zwischenablage und eigener Ton' },
      { en: 'Or the other way round: a game in the background for the tablet', de: 'Oder andersherum: im Hintergrund ein Spiel für das Tablet' },
    ],
    more: { text: { en: 'Working on your gaming PC', de: 'Am Spiele-PC arbeiten' }, route: 'features', at: 'work' },
  },
  {
    id: 'friend',
    stop: 7,
    title: { en: 'A friend joins in from home', de: 'Ein Freund spielt von zu Hause mit' },
    text: {
      en: 'Send a link, let your friend in, and you’re in the same game, each with your own controller.',
      de: 'Schick einen Link, lass deinen Freund rein, und ihr seid im selben Spiel, jeder mit eigenem Controller.',
    },
    points: [
      { en: 'No PIN, and nothing to set up on the router', de: 'Ohne PIN und ohne etwas am Router einzustellen' },
      { en: 'Up to four friends, right in the browser', de: 'Bis zu vier Freunde, direkt im Browser' },
      { en: 'Split-screen games with a whole screen for each of you', de: 'Splitscreen-Spiele mit einem ganzen Bildschirm für jeden' },
    ],
    more: { text: { en: 'Everything for playing together', de: 'Alles fürs Zusammenspielen' }, route: 'features', at: 'together' },
  },
  {
    id: 'train',
    stop: 8,
    title: { en: 'On the train, with your PC at home', de: 'Im Zug, und der PC bleibt zu Hause' },
    text: {
      en: 'The game runs on your PC at home. Right after a tunnel you’re back in it, automatically.',
      de: 'Das Spiel läuft zu Hause auf deinem PC. Nach einem Tunnel bist du ganz von allein wieder drin.',
    },
    points: [
      { en: 'Straight to your PC, without a VPN', de: 'Direkt zu deinem PC, ohne VPN' },
      { en: 'Tailscale and ZeroTier built into both apps', de: 'Tailscale und ZeroTier in beide Apps eingebaut' },
      { en: 'The picture adapts to your connection', de: 'Das Bild passt sich deiner Verbindung an' },
    ],
    more: { text: { en: 'Everything for playing away from home', de: 'Alles fürs Spielen unterwegs' }, route: 'features', at: 'away' },
  },
]

/** What happens to one picture. The times come from data/one.ts; the sentences around them name the measurement. */
export interface Moment {
  /** Milliseconds after the PC has taken the picture. */
  at: number
  title: Text
  text: Text
  /** When and how the numbers were measured stands here. */
  method?: true
  /** Something said on the way: it has no time of its own. */
  aside?: true
  /** Here the visitor can lose a packet. */
  lose?: true
  /** From here one gets to the blind test. */
  feel?: true
}

export const one = {
  title: { en: 'What happens to one picture', de: 'Was mit einem einzelnen Bild passiert' },
  lead: {
    en: 'The game is frozen now. Scroll to let time pass: from one knot to the next is one millisecond.',
    de: 'Jetzt steht das Spiel still. Scroll, damit die Zeit vergeht: Von Knoten zu Knoten ist es eine Millisekunde.',
  },
  moments: [
    {
      at: 0,
      title: { en: 'The PC takes the picture', de: 'Der PC nimmt das Bild auf' },
      text: {
        en: 'Your graphics card folds 6.2 MB down to about 83 KB.',
        de: 'Deine Grafikkarte faltet 6,2 MB auf etwa 83 KB zusammen.',
      },
    },
    {
      at: measured.fold,
      title: { en: 'It’s on its way', de: 'Es ist unterwegs' },
      text: {
        en: `In many small packets, with 20% spares behind them. ${said(measured.fly).en} later all of it has arrived over Wi-Fi.`,
        de: `In vielen kleinen Paketen, dahinter 20 % Ersatz. ${said(measured.fly).de} später ist alles über WLAN angekommen.`,
      },
    },
    {
      at: measured.fold + measured.fly,
      title: { en: 'Nightjar opens it', de: 'Nightjar faltet es auf' },
      text: {
        en: `The handheld’s video chip unfolds it. Another ${said(measured.open).en}.`,
        de: `Der Videochip des Handhelds faltet es auf. Noch einmal ${said(measured.open).de}.`,
      },
    },
    {
      at: measured.ready,
      method: true,
      title: { en: 'Ready for the screen', de: 'Bereit für den Bildschirm' },
      text: {
        en: `${said(measured.ready).en} from the PC to the handheld. Rubylight sends each picture so that it arrives just before the screen refreshes.`,
        de: `${said(measured.ready).de} vom PC bis zum Handheld. Rubylight schickt jedes Bild so los, dass es kurz vor dem nächsten Bildwechsel ankommt.`,
      },
    },
    {
      at: 9.8,
      aside: true,
      lose: true,
      title: { en: 'When a packet gets lost', de: 'Wenn ein Paket verloren geht' },
      text: {
        en: `A spare takes its place. We dropped 1 in 100 on purpose, and every picture was shown.`,
        de: `Ein Ersatzpaket springt ein. Wir haben absichtlich eins von 100 verworfen, und jedes Bild wurde gezeigt.`,
      },
    },
    {
      at: 13.3,
      aside: true,
      title: { en: 'Your PC does the hard part', de: 'Das Schwere macht dein PC' },
      text: {
        en: 'The handheld only had to unfold the picture. So your biggest games run even on your phone.',
        de: 'Der Handheld musste das Bild nur auffalten. So laufen deine größten Spiele sogar auf dem Handy.',
      },
    },
    {
      at: measured.next,
      feel: true,
      title: { en: 'The PC takes the next picture', de: 'Der PC nimmt das nächste Bild auf' },
      text: {
        en: `At 60 frames per second, a new one follows every ${said(measured.next).en}. The first one has long been open.`,
        de: `Bei 60 Bildern pro Sekunde kommt alle ${said(measured.next).de} ein neues. Das erste ist da längst offen.`,
      },
    },
  ] satisfies Moment[],
  measured: {
    en: 'Measured in October 2026, over Wi-Fi.',
    de: 'Gemessen im Oktober 2026, über WLAN.',
  },
  how: { en: 'How we measured', de: 'So haben wir gemessen' },
  method: {
    en: `October 23, 2026, with a test build of version 3.0: 1080p at 60 frames per second, HEVC at 40 Mbps, very good Wi-Fi, medians of four runs of 75 seconds each. In one more run we dropped 1 packet in 100: ${measured.rebuilt.toLocaleString('en')} were rebuilt. Today Rubylight spreads the packets of a picture over a few more milliseconds on Wi-Fi, so that even fewer get lost.`,
    de: `23. Oktober 2026, mit einer Testversion von 3.0: 1080p mit 60 Bildern pro Sekunde, HEVC mit 40 Mbps, sehr gutes WLAN, Mediane aus vier Läufen von je 75 Sekunden. In einem weiteren Lauf haben wir eins von 100 Paketen verworfen: ${measured.rebuilt.toLocaleString('de')} wurden wiederhergestellt. Heute verteilt Rubylight die Pakete eines Bildes im WLAN auf ein paar Millisekunden mehr, damit noch weniger verloren gehen.`,
  },
  more: { en: 'What the numbers mean', de: 'Was die Zahlen bedeuten (Englisch)' },
  lose: { en: 'Lose a packet', de: 'Ein Paket verlieren' },
  feel: { en: 'How little delay can you feel?', de: 'Wie wenig Verzögerung spürst du noch?' },
  /** What one sees then, beside the clock. */
  tells: {
    lost: { en: 'One packet is lost.', de: 'Ein Paket geht verloren.' },
    helped: { en: 'A spare takes its place.', de: 'Ein Ersatzpaket springt ein.' },
    whole: { en: 'The picture is complete.', de: 'Das Bild ist vollständig.' },
  },
  said,
}
