/** "Your PC. Your screen. Your steps.": what one gets with every graphics card and on every screen, and the way there.
 *  Every answer can be linked by its id, as in /works/#nvidia, so an id never changes once it is published.
 *  Write only what a guide says, and name the guide. What somebody has to know is part of the claim or a step. */

import { type Route, to } from '../i18n/routes.ts'
import type { Result, Stage } from '../lib/choice.ts'
import { hostBrew, linuxHost } from '../components/downloads/download-text.ts'
import { links as out } from './links.ts'
import type { Text } from './text.ts'

export interface Link {
  text: Text
  href: Text
}

/** One thing to do. Words between *stars* are read off a screen; `plain` takes the stars out. */
export interface Step extends Text {
  link?: Link
  /** A command or an address to copy. */
  copy?: string
  /** Something to type by hand on the device. */
  code?: Text
  /** Where it is done. Without it, on the device one plays on. */
  at?: Stage
  /** What a step for later is about, in a word or two. The plan names them all in one line. */
  about?: Text
}

export interface Topic {
  /** Also the anchor on /works/. */
  id: string
  /** Heading on /works/. */
  name: Text
  /** yes: it works, however many steps it takes. way: the answer is a way to go, and `verdict` says which. */
  result: Result
  /** The words beside the mark where a plain yes would say too little. */
  verdict?: Text
  /** What one gets, at a glance. */
  get: Text
  /** What one gets, in a sentence or two. Without stars for cards and screens: /pc/ shows it as it stands here. */
  short: Text
  /** What to do, in order. */
  steps: Step[]
  /** Good to know: what many people use or like. */
  notes?: Step[]
  links?: Link[]
  /** Where the statements come from: a guide and its heading, or another site and the day it was read. */
  sources: string[]
}

export interface Answer extends Topic {
  /** As it stands in the sentence: "an AMD Radeon card", "my Fire TV". */
  inline: Text
  /** The entry in the sentence's list, where the heading isn't the best word for it. */
  option?: Text
}

export interface Device extends Answer {
  /** Which screen in the paper house lights up for it. */
  screen: 'tv' | 'handheld' | 'phone' | 'laptop'
}

const t = (en: string, de: string): Text => ({ en, de })
const step = (en: string, de: string, more: Omit<Step, keyof Text> = {}): Step => ({ en, de, ...more })
const pc = (en: string, de: string, more: Omit<Step, keyof Text | 'at'> = {}): Step => ({ en, de, at: 'pc', ...more })
const play = (en: string, de: string): Step => ({ en, de, at: 'play' })
/** What an answer promises and one turns on once it runs. */
const later = (about: Text, en: string, de: string): Step => ({ en, de, at: 'more', about })
const page = (route: Route, en: string, de: string, anchor = ''): Link => ({ text: t(en, de), href: t(to(route, 'en', anchor), to(route, 'de', anchor)) })
const answer = (id: string, en: string, de: string): Link => page('works', en, de, id)
const site = (href: string, en: string, de: string, hrefDe = href): Link => ({ text: t(en, de), href: t(href, hrefDe) })
/** The guides are in English only, and a German page says so. */
const guide = (path: string, en: string, de: string): Link => site(`/docs/${path}`, en, `${de} (Englisch)`)

/** The sentence around the two choices. */
export const sentence = { en: ['My PC has ', ' and I want to play on ', '.'], de: ['Mein PC hat ', ' und ich will auf ', ' spielen.'] } as const

export const yes = t('Yes', 'Ja')

const rubylight = page('pc', 'Get Rubylight', 'Rubylight holen')
const macHost = page('download', 'Rubylight for Mac', 'Rubylight für den Mac', 'pc-mac')
const downloads = page('download', 'All downloads', 'Alle Downloads')
const googleTv = answer('android-tv', 'The steps for Google TV', 'Die Schritte für Google TV')
const fireTv = answer('fire-tv', 'The steps for Fire TV', 'Die Schritte für Fire TV')
const displays = guide('picture-and-smoothness/#displays', 'More about displays', 'Mehr zu Bildschirmen')
const remote = guide('nightjar/controls/#tv-and-fire-tv-remotes', 'What the remote can do', 'Was die Fernbedienung kann')
const touch = guide('nightjar/controls/#on-screen-controls', 'Buttons on the screen', 'Tasten auf dem Bildschirm')
const googlePlay = site(out.play, 'Nightjar on Google Play', 'Nightjar bei Google Play')
const apk = site(`${out.clientReleases}/latest/download/nightjar.apk`, 'nightjar.apk, free from GitHub', 'nightjar.apk, kostenlos von GitHub')
const moonlight = site(
  'https://apps.apple.com/us/app/moonlight-game-streaming/id1000551566',
  'Moonlight in the App Store',
  'Moonlight im App Store',
  'https://apps.apple.com/de/app/moonlight-game-streaming/id1000551566',
)

/** What every answer about a screen begins with. The plan leaves out the first where the answer about the card says it,
 *  and /pc/ has chapters of its own for both. */
export const onThePc = [
  pc('Install Rubylight on the PC or Mac with your games.', 'Installiere Rubylight auf dem PC oder Mac mit deinen Spielen.', { link: rubylight }),
  pc('Open Rubylight there and choose a password. You can keep the suggested username.', 'Öffne Rubylight dort und wähl ein Passwort. Du kannst den vorgeschlagenen Benutzernamen behalten.'),
]
/** The step that says where to get Rubylight. */
export const getsRubylight = ({ link }: Step) => link?.href.en === rubylight.href.en || link?.href.en === macHost.href.en
const setup = pc(
  'Install Rubylight on the PC with your games. Setup checks your card.',
  'Installiere Rubylight auf dem PC mit deinen Spielen. Das Setup prüft deine Karte.',
  { link: rubylight },
)
const pairWith = (app: string) =>
  play(
    `Open ${app} on the same network as your PC and choose the PC. When your device asks to connect in Rubylight, enter the PIN it shows and press *Approve*.`,
    `Öffne ${app} im selben Netzwerk wie dein PC und wähl ihn aus. Sobald dein Gerät in Rubylight um eine Verbindung bittet, gib die PIN aus ${app} ein und drück *Zulassen*.`,
  )
const pair = pairWith('Nightjar')
const pairMoonlight = pairWith('Moonlight')
const controllerTo = (en: string, de: string) => play(`Connect a controller to ${en} and play.`, `Verbinde einen Controller mit ${de} und spiel los.`)
const controller = controllerTo('the TV', 'dem Fernseher')
const android = step(
  'Install Nightjar: free as nightjar.apk from GitHub, or from Google Play, where you pay once and updates install automatically.',
  'Installiere Nightjar: kostenlos als nightjar.apk von GitHub oder aus Google Play, wo du einmal zahlst und Updates von allein kommen.',
  { link: apk },
)
const fromAndroid7 = step('Nightjar runs on Android 7.1 and newer.', 'Nightjar läuft ab Android 7.1.')

const hdr = later(
  t('HDR', 'HDR'),
  'Turn on HDR in the game. On supported Android devices, new installs of Nightjar start with *Settings → Quick settings → HDR* set to *Auto (recommended)*.',
  'Schalte HDR im Spiel ein. Auf unterstützten Android-Geräten steht in Nightjar nach der Erstinstallation *Einstellungen → Schnelleinstellungen → HDR* auf *Auto (empfohlen)*.',
)
const hdrOnComputer = later(
  t('HDR', 'HDR'),
  'For HDR, first turn it on in the display settings of the computer you play on. Then set *Settings → Quick settings → HDR* in Nightjar to *Auto (recommended)* and turn HDR on in the game.',
  'Für HDR schalte es zuerst in den Anzeigeeinstellungen des Rechners ein, auf dem du spielst. Stell dann in Nightjar *Einstellungen → Schnelleinstellungen → HDR* auf *Auto (empfohlen)* und schalte HDR im Spiel ein.',
)
const hdrInMoonlight = later(
  t('HDR', 'HDR'),
  'For HDR, turn it on in Moonlight’s settings and in the game.',
  'Für HDR schalte es in den Einstellungen von Moonlight und im Spiel ein.',
)
const surround = later(
  t('surround sound', 'Surround-Ton'),
  'For surround sound, choose 5.1 or more in Nightjar under *Settings → Audio → Audio channels*.',
  'Für Surround-Ton wähl in Nightjar unter *Einstellungen → Audio → Audiokanäle* 5.1 oder mehr.',
)
const wake = later(
  t('wake the PC with one press', 'PC per Knopfdruck wecken'),
  'To wake the PC with one press, choose *Turn on* in Rubylight under *Settings → Quick settings → Wake this PC from a device*.',
  'Damit ein Knopfdruck den PC weckt, drück in Rubylight unter *Einstellungen → Schnelleinstellungen → Diesen PC von einem Gerät aus aufwecken* auf *Einschalten*.',
)

const [comingEn, comingDe] = [
  'Already playing with Moonlight on this computer? *Add PC → From Moonlight* in Nightjar brings over your PCs, already paired.',
  'Spielst du auf diesem Rechner schon mit Moonlight? *PC hinzufügen → Von Moonlight* in Nightjar übernimmt seine PCs samt Kopplung.',
]
const fromMoonlight = step(comingEn, comingDe)
/** The number that leads the app Downloader to the newest nightjar.apk. */
const downloader = t('3815143', '3815143')
const byDownloader = step(
  'Install the app Downloader by AFTVnews from Google Play and enter this number in it. Let it install apps when the TV asks, and you get Nightjar for free.',
  'Installiere aus Google Play die App Downloader von AFTVnews und gib darin diese Zahl ein. Erlaub ihr, Apps zu installieren, wenn der Fernseher fragt, und du bekommst Nightjar kostenlos.',
  { code: downloader },
)
const flatpak = 'flatpak install --user --from https://ramazankara.github.io/nightjar/flatpak/nightjar.flatpakref'

const matrix = 'docs/hardware-matrix.md, “1. GPU generations”'
const needs = 'docs/getting-started.md, “Before you start”'
const refused = 'docs/troubleshooting.md, “Setup or the host says this PC cannot run Rubylight”'
const choosing = 'docs/configuration.md, “Graphics card and capture method”'
const pairing = 'docs/getting-started.md, “Open the console”, “Pair a device and start Desktop”'
const turningOn = 'client/docs/settings.md, “Quick settings”, “Audio”'
const hdrGuide = 'docs/picture-and-smoothness.md, “Codec, HDR and sharp text”'
const waking = 'docs/everyday-use.md, “Sleep and wake”'
const moving = 'client/docs/pairing.md, “From Moonlight”'
const encoders = 'developer.nvidia.com, “Video Encode and Decode Support Matrix” (read 23 December 2026)'
const engines = 'github.com/GPUOpen-LibrariesAndSDKs/AMF, “GPU and APU HW Features and Support” (read 23 December 2026)'
const requirements = 'README.md, “Requirements”'
const chosen = 'docs/getting-started.md, “Choose your stream format”'
const onDisplays = 'docs/picture-and-smoothness.md, “Displays”'
const apps = 'client/README.md, “Install”, “Requirements”'
const does = 'client/docs/features.md, “Picture”, “Sound”, “Library”'
const formats = 'client/docs/video-and-latency.md, “HDR formats”, “Sound”'
const desktop = 'client/protocol/desktop/README.md, “Install”, “Installing”, “Using Nightjar”'
const fullRate = 'client/docs/settings.md, “Video”'
const anyApp = 'README.md, “Works with the client you already have”'
const menu = 'docs/controllers.md, “The couch menu”'
const vega = 'aftvnews.com, “These are the Fire TVs that don’t support Sideloading or Downloader due to Vega OS replacing Fire OS”, 2026-10-05 (read 22 December 2026)'
const store = 'apps.apple.com, Moonlight Game Streaming (read 23 December 2026)'

/* ---- The PC with the games ---- */

export const cards: Answer[] = [
  {
    id: 'radeon',
    inline: t('an AMD Radeon card', 'eine Radeon von AMD'),
    name: t('AMD Radeon', 'AMD Radeon'),
    result: 'yes',
    get: t('Up to 8K, HDR and AV1', 'Bis zu 8K, HDR und AV1'),
    short: t(
      'RX 6600 or higher: up to 8K and HDR. RX 5000: up to 4K and HDR. RX 7000, RX 9000, 780M and 890M can do AV1 as well.',
      'Ab der RX 6600 bis zu 8K und HDR, mit einer RX 5000 bis zu 4K und HDR. RX 7000, RX 9000, 780M und 890M können auch AV1.',
    ),
    steps: [
      pc('Install AMD Software: Adrenalin Edition, the full driver package.', 'Installiere AMD Software: Adrenalin Edition, das vollständige Treiberpaket.', {
        link: site('https://www.amd.com/en/support/download/drivers.html', 'AMD’s drivers', 'Treiber von AMD', 'https://www.amd.com/de/support/download/drivers.html'),
      }),
      setup,
    ],
    notes: [
      step(
        'Radeon graphics built into a processor can stream, too: Ryzen 6000, Ryzen 7020 and desktop Ryzen 7000 with HEVC and H.264.',
        'Auch die Radeon im Prozessor streamt: mit HEVC und H.264 in Ryzen 6000, Ryzen 7020 und Desktop-Ryzen 7000.',
      ),
      step('Older Radeon cards stream as well, with H.264 or HEVC.', 'Auch ältere Radeon-Karten streamen, mit H.264 oder HEVC.'),
    ],
    links: [
      answer('rx-6400', 'RX 6300, 6400 and 6500', 'RX 6300, 6400 und 6500'),
    ],
    sources: [matrix, chosen, needs, refused, engines],
  },
  {
    id: 'rx-6400',
    inline: t('a Radeon RX 6300, 6400 or 6500', 'eine Radeon RX 6300, 6400 oder 6500'),
    name: t('Radeon RX 6300, 6400 and 6500', 'Radeon RX 6300, 6400 und 6500'),
    result: 'yes',
    verdict: t('Yes, with the graphics chip in your processor', 'Ja, mit dem Grafikchip im Prozessor'),
    get: t('Streams through your processor’s chip', 'Streamt über den Chip im Prozessor'),
    short: t('The card runs the game, and the graphics chip in your processor streams it.', 'Die Karte berechnet das Spiel, und der Grafikchip im Prozessor streamt es.'),
    steps: [
      pc('Look in the Task Manager: with a second chip, it lists GPU 0 and GPU 1.', 'Sieh im Task-Manager nach: Mit einem zweiten Chip stehen dort GPU 0 und GPU 1.', {
        link: answer('unknown', 'How to look it up', 'So siehst du nach'),
      }),
      pc(
        'Install the driver for that chip, then Rubylight, and choose the chip under *Settings → Picture → Encoder → Graphics card*.',
        'Installiere den Treiber für diesen Chip, dann Rubylight, und wähl den Chip unter *Einstellungen → Bild → Encoder → Grafikkarte*.',
        { link: rubylight },
      ),
    ],
    notes: [step('A Radeon RX 6600 or higher streams on its own.', 'Eine Radeon ab der RX 6600 streamt selbst.')],
    sources: [matrix, refused, choosing, engines],
  },
  {
    id: 'nvidia',
    inline: t('an NVIDIA GeForce card', 'eine GeForce von NVIDIA'),
    name: t('NVIDIA GeForce', 'NVIDIA GeForce'),
    result: 'yes',
    get: t('Up to 8K, HDR, AV1 and RTX HDR', 'Bis zu 8K, HDR, AV1 und RTX HDR'),
    short: t(
      'GTX 1050 or higher: up to 8K and HDR. RTX 40 and 50 can do AV1 as well, and on any RTX card, RTX HDR brings HDR to games that have none.',
      'Ab der GTX 1050 bis zu 8K und HDR. RTX 40 und 50 können auch AV1, und RTX HDR bringt auf jeder RTX-Karte HDR in Spiele, die keins haben.',
    ),
    steps: [
      pc('Install NVIDIA’s current graphics driver.', 'Installiere den aktuellen Grafiktreiber von NVIDIA.', {
        link: site('https://www.nvidia.com/en-us/drivers/', 'NVIDIA’s drivers', 'Treiber von NVIDIA', 'https://www.nvidia.com/de-de/drivers/'),
      }),
      setup,
      later(
        t('RTX HDR', 'RTX HDR'),
        'For RTX HDR, press *Download* in Rubylight under *Settings → Picture → Integrations → NVIDIA components*. Then turn it on under *Settings → Picture → RTX HDR*, together with HDR in the app.',
        'Für RTX HDR drück in Rubylight unter *Einstellungen → Bild → Integrationen → NVIDIA-Komponenten* auf *Herunterladen*. Schalte es dann unter *Einstellungen → Bild → RTX HDR* ein, zusammen mit HDR in der App.',
      ),
    ],
    notes: [
      step('GTX 950 to 980 Ti stream with H.264 and HEVC.', 'GTX 950 bis 980 Ti streamen mit H.264 und HEVC.'),
      step(
        'With a GeForce MX up to MX450 or a GT 1030, let the graphics chip in your processor do the streaming: choose it under *Settings → Picture → Encoder → Graphics card*.',
        'Mit einer GeForce MX bis MX450 oder einer GT 1030 lass den Grafikchip im Prozessor streamen: Wähl ihn unter *Einstellungen → Bild → Encoder → Grafikkarte*.',
      ),
    ],
    links: [
      site(
        'https://developer.nvidia.com/video-encode-decode-support-matrix',
        'What NVENC can do on each card, at NVIDIA',
        'Was NVENC auf jeder Karte kann, bei NVIDIA (Englisch)',
      ),
    ],
    sources: [requirements, matrix, chosen, 'docs/configuration.md, “Graphics card and capture method”, “RTX HDR and RTX Video enhancement”', refused, encoders],
  },
  {
    id: 'intel',
    inline: t('Intel graphics', 'Intel-Grafik'),
    name: t('Intel graphics', 'Intel-Grafik'),
    result: 'yes',
    get: t('Up to HDR10 and AV1, with Quick Sync', 'Bis zu HDR10 und AV1, mit Quick Sync'),
    short: t(
      'Rubylight streams with Quick Sync, Intel’s video chip, and finds out what yours can do: H.264, HEVC or AV1, and HDR10.',
      'Rubylight streamt mit Quick Sync, dem Videochip von Intel, und findet selbst heraus, was deiner kann: H.264, HEVC oder AV1, dazu HDR10.',
    ),
    steps: [
      pc('Install Intel’s current graphics driver.', 'Installiere den aktuellen Grafiktreiber von Intel.', {
        link: site('https://www.intel.com/content/www/us/en/download-center/home.html', 'Intel’s drivers', 'Treiber von Intel'),
      }),
      pc(
        'Install Rubylight on the PC with your games. It chooses Quick Sync for you.',
        'Installiere Rubylight auf dem PC mit deinen Spielen. Es wählt Quick Sync von selbst.',
        { link: rubylight },
      ),
      later(
        t('HEVC and AV1', 'HEVC und AV1'),
        'Start with H.264 as the video codec, then turn it up to HEVC, AV1 and HDR.',
        'Fang mit H.264 als Videocodec an und dreh dann auf: HEVC, AV1 und HDR.',
      ),
    ],
    notes: [step('*Help → Graphics card check* in Rubylight shows what your graphics can do.', '*Hilfe → Grafikkartentest* in Rubylight zeigt, was deine Grafik kann.')],
    links: [guide('quick-sync/', 'Quick Sync in detail', 'Quick Sync im Detail')],
    sources: ['docs/quick-sync.md, “Choose a GPU”, “Codec availability”', needs, 'docs/troubleshooting.md, “Logs and a useful report”'],
  },
  {
    id: 'two-cards',
    inline: t('two graphics cards', 'zwei Grafikkarten'),
    name: t('Two graphics cards in one PC', 'Zwei Grafikkarten in einem PC'),
    option: t('Two graphics cards, like many laptops', 'Zwei Grafikkarten, wie viele Laptops'),
    result: 'yes',
    get: t('Rubylight picks one, you can switch', 'Rubylight wählt aus, du kannst wechseln'),
    short: t(
      'Rubylight picks the card for you, AMD or NVIDIA before Intel. You can switch at any time.',
      'Rubylight wählt die Karte von selbst, AMD oder NVIDIA vor Intel. Wechseln kannst du jederzeit.',
    ),
    steps: [
      pc(
        'On the PC with your games, install the drivers of both cards, then Rubylight.',
        'Installiere auf dem PC mit deinen Spielen die Treiber beider Karten und dann Rubylight.',
        { link: rubylight },
      ),
      later(
        t('switch cards', 'Karte wechseln'),
        'To switch, choose the other card in Rubylight under *Settings → Picture → Encoder → Graphics card*. With a GeForce MX up to MX450 or a GT 1030, do this before your first game, so that the chip in your processor streams.',
        'Zum Wechseln wähl in Rubylight die andere Karte unter *Einstellungen → Bild → Encoder → Grafikkarte*. Mit einer GeForce MX bis MX450 oder einer GT 1030 mach das vor deinem ersten Spiel, damit der Chip im Prozessor streamt.',
      ),
    ],
    links: [answer('radeon', 'AMD Radeon', 'AMD Radeon'), answer('nvidia', 'NVIDIA GeForce', 'NVIDIA GeForce')],
    sources: [needs, choosing, 'docs/quick-sync.md, “Choose a GPU”', encoders],
  },
  {
    // Its address is from when a Mac was part of this answer, and stays.
    id: 'mac-linux',
    inline: t('Linux on it', 'Linux'),
    name: t('Linux PC', 'Linux-PC'),
    option: t('Linux or SteamOS instead of Windows', 'Linux oder SteamOS statt Windows'),
    result: 'yes',
    get: t('Your Linux games on every screen', 'Deine Linux-Spiele auf jedem Bildschirm'),
    short: t(
      'One line installs Rubylight on Ubuntu, Debian, Fedora, openSUSE, Arch or SteamOS. Then play your games, or use the whole desktop, on every screen.',
      'Eine Zeile installiert Rubylight auf Ubuntu, Debian, Fedora, openSUSE, Arch oder SteamOS. Danach hast du deine Spiele oder den ganzen Desktop auf jedem Bildschirm.',
    ),
    steps: [
      pc(
        'Copy this line into a terminal on the PC with your games. It finds the package for your Linux and opens Rubylight in your browser.',
        'Kopier diese Zeile auf dem PC mit deinen Spielen in ein Terminal. Sie findet das Paket für dein Linux und öffnet Rubylight im Browser.',
        { copy: linuxHost, link: rubylight },
      ),
    ],
    notes: [
      step(
        'It runs on 64-bit PCs with Ubuntu 24.04, Debian 13, Fedora 40, SteamOS 3.8 or newer, openSUSE Tumbleweed, Arch and their relatives.',
        'Es läuft auf 64-Bit-PCs mit Ubuntu 24.04, Debian 13, Fedora 40, SteamOS 3.8 oder neuer, openSUSE Tumbleweed, Arch und ihren Verwandten.',
      ),
      step(
        'On SteamOS, run the line in Desktop Mode. Rubylight goes into your home folder without a password, and a SteamOS update leaves it alone.',
        'Unter SteamOS führst du die Zeile im Desktopmodus aus. Rubylight kommt ohne Passwort in deinen persönlichen Ordner, und ein Update von SteamOS lässt es in Ruhe.',
        { link: guide('linux-install/#steamos', 'Install on SteamOS', 'Installation unter SteamOS') },
      ),
      step(
        'SteamOS streams Desktop Mode and Game Mode. Game Mode comes in the display’s own resolution, in SDR and without a mouse pointer.',
        'SteamOS streamt den Desktopmodus und den Spielmodus. Der Spielmodus kommt in der Auflösung des Displays, in SDR und ohne Mauszeiger.',
        { link: guide('linux/#game-mode', 'More about Game Mode', 'Mehr zum Spielmodus') },
      ),
      step(
        'With Decky Loader, Rubylight gets a place in the Quick Access menu: start it, pair a device and see who is playing.',
        'Mit Decky Loader kommt Rubylight in den Schnellzugriff: Starte es, kopple ein Gerät und sieh, wer gerade spielt.',
        { link: guide('linux-install/#decky-loader-plugin', 'Install the plugin', 'Das Plugin installieren') },
      ),
      step(
        'New versions install from Nightjar, or in Rubylight under *Settings → This PC → Updates*.',
        'Neue Versionen installierst du aus Nightjar oder in Rubylight unter *Einstellungen → Dieser PC → Updates*.',
      ),
    ],
    links: [guide('linux-install/', 'Install on Linux', 'Installation unter Linux'), guide('linux/', 'Everything about Rubylight on Linux', 'Alles über Rubylight unter Linux')],
    sources: ['docs/linux-install.md, “Install Rubylight on Linux”, “SteamOS”, “Decky Loader plugin”, “Update”', 'docs/linux.md, “First start”, “Game Mode”, “Manage the host from Quick Access”', requirements],
  },
  {
    id: 'mac-pc',
    inline: t('macOS on it', 'macOS'),
    name: t('Mac', 'Mac'),
    option: t('Mac with Apple silicon', 'Mac mit Apple-Chip'),
    result: 'yes',
    get: t('Your Mac games on every screen', 'Deine Mac-Spiele auf jedem Bildschirm'),
    short: t(
      'With Apple silicon and macOS 13 or later, stream games or your desktop. A virtual display fits the size and refresh rate of the screen you play on.',
      'Mit Apple-Chip und macOS ab 13 streamst du Spiele oder deinen Desktop. Ein virtuelles Display passt sich an Größe und Bildrate deines Geräts an.',
    ),
    steps: [
      pc('Drag Rubylight to Applications or use Homebrew.', 'Zieh Rubylight in den Ordner Programme oder nutze Homebrew.', { copy: hostBrew, link: macHost }),
      pc('Open Rubylight and allow screen recording. Allow Accessibility for keyboard and mouse.', 'Öffne Rubylight und erlaube die Bildschirmaufnahme. Für Tastatur und Maus erlaube die Bedienungshilfen.', { link: guide('macos/', 'First start and permissions', 'Erster Start und Berechtigungen') }),
    ],
    links: [guide('macos/#controllers', 'Connect controllers', 'Controller verbinden')],
    sources: ['docs/macos.md'],
  },
  {
    id: 'unknown',
    inline: t('some graphics card', 'irgendeine Grafikkarte'),
    name: t('Which card do you have?', 'Welche Karte hast du?'),
    option: t('I don’t know', 'Weiß ich nicht'),
    result: 'way',
    verdict: t('Find your card in two steps', 'Finde deine Karte in zwei Schritten'),
    get: t('Windows tells you its name', 'Windows verrät dir den Namen'),
    short: t(
      'Windows tells you the name of your card. Look it up here and see what it can do.',
      'Windows verrät dir den Namen. Dann siehst du hier nach, was deine Karte kann.',
    ),
    steps: [
      pc(
        'Right-click the Start button and choose *Task Manager*. If it opens as a small window, click *More details* in it.',
        'Klick mit der rechten Maustaste auf die Start-Schaltfläche und wähl *Task-Manager*. Öffnet er sich als kleines Fenster, klick darin auf *Mehr Details*.',
      ),
      pc(
        'Open *Performance* and choose *GPU* at the bottom of the list. The name is at the top right. Now choose your card in the sentence at the top of this page.',
        'Öffne *Leistung* und wähl unten in der Liste *GPU*. Der Name steht oben rechts. Wähl deine Karte dann oben auf dieser Seite im Satz aus.',
      ),
    ],
    notes: [step('GPU 0 and GPU 1 in the list? Then your PC has two graphics cards.', 'GPU 0 und GPU 1 in der Liste? Dann hat dein PC zwei Grafikkarten.')],
    links: [
      answer('radeon', 'AMD Radeon', 'AMD Radeon'),
      answer('nvidia', 'NVIDIA GeForce', 'NVIDIA GeForce'),
      answer('intel', 'Intel graphics', 'Intel-Grafik'),
      answer('two-cards', 'Two graphics cards', 'Zwei Grafikkarten'),
    ],
    sources: ['microsoft.com, “How to Check Your GPU” (read 22 December 2026)', 'pcwelt.de, “Task-Manager zeigt Detailinfos zur GPU” (read 23 December 2026)'],
  },
]

/* ---- The screen you play on ---- */

/** The PC draws the menu into the picture, so it comes with every app. */
const withMoonlight = (en: string, de: string) =>
  t(
    `With the free Moonlight app, you play ${en}. On a controller, hold L3 and R3, and Rubylight’s own menu opens over the game.`,
    `Mit der kostenlosen App Moonlight spielst du ${de}. Halte am Controller L3 und R3 gedrückt, und über dem Spiel öffnet sich das Menü von Rubylight.`,
  )

export const devices: Device[] = [
  {
    id: 'android-tv',
    screen: 'tv',
    inline: t('my Google TV or Android TV', 'meinem Google TV oder Android TV'),
    name: t('Google TV and Android TV', 'Google TV und Android TV'),
    result: 'yes',
    get: t('Up to 4K, Dolby Vision, surround sound', 'Bis zu 4K, Dolby Vision, Surround-Ton'),
    short: t(
      'With Nightjar you play in up to 4K and Dolby Vision, with surround sound. One press wakes the PC and starts the game.',
      'Mit Nightjar spielst du in bis zu 4K und Dolby Vision, mit Surround-Ton. Ein Knopfdruck weckt den PC und startet das Spiel.',
    ),
    steps: [...onThePc, byDownloader, pair, controller, hdr, surround, wake],
    notes: [
      step(
        'Many TVs also have Nightjar on Google Play. You pay once there, and updates install automatically.',
        'Viele Fernseher bieten Nightjar auch bei Google Play an. Dort zahlst du einmal, und Updates kommen von allein.',
        { link: googlePlay },
      ),
      fromAndroid7,
    ],
    links: [remote],
    sources: [apps, does, formats, turningOn, hdrGuide, waking, pairing],
  },
  {
    id: 'fire-tv',
    screen: 'tv',
    inline: t('my Fire TV', 'meinem Fire TV'),
    name: t('Fire TV with Fire OS', 'Fire TV mit Fire OS'),
    option: t('Fire TV', 'Fire TV'),
    result: 'yes',
    get: t('Up to 4K and HDR', 'Bis zu 4K und HDR'),
    short: t(
      'With Nightjar you play in up to 4K and HDR. It runs on every Fire TV with Fire OS 6 or newer.',
      'Mit Nightjar spielst du in bis zu 4K und HDR. Es läuft auf jedem Fire TV ab Fire OS 6.',
    ),
    steps: [
      ...onThePc,
      step(
        'Open *Settings → My Fire TV → About*, or *Device & Software → About* on a TV with Fire TV built in. It says Fire OS there. Press the first entry seven times, and *Developer options* appears one level up.',
        'Öffne *Einstellungen → Mein Fire TV → Info*, auf Fernsehern mit eingebautem Fire TV *Gerät und Software → Info*. Dort steht Fire OS. Drück siebenmal auf den ersten Eintrag, dann erscheint eine Ebene höher *Entwickleroptionen*.',
        { link: answer('fire-tv-vega', 'It says Vega OS', 'Da steht Vega OS') },
      ),
      step('Install the free app Downloader by AFTVnews from Amazon’s store.', 'Installiere aus Amazons Store die kostenlose App Downloader von AFTVnews.'),
      step(
        'Open *Developer options → Install unknown apps* and turn on *Downloader*.',
        'Öffne *Entwickleroptionen → Unbekannte Apps installieren* und schalte *Downloader* ein.',
      ),
      step('Enter this number in Downloader and install Nightjar.', 'Gib diese Zahl in Downloader ein und installiere Nightjar.', { code: downloader }),
      pair,
      controllerTo('the Fire TV', 'dem Fire TV'),
      hdr,
    ],
    links: [remote],
    sources: [
      apps,
      does,
      turningOn,
      hdrGuide,
      'client/docs/devices.md, “HEVC low-latency compatibility”',
      vega,
      'aftvnews.com, “How to enable Apps from Unknown Sources on an Amazon Fire TV or Fire TV Stick” (read 22 December 2026)',
      'aftvnews.com, “How to find Developer Options on an Amazon Fire TV Stick, Fire TV Cube, or Fire TV Smart TV” (read 22 December 2026)',
      pairing,
    ],
  },
  {
    id: 'fire-tv-vega',
    screen: 'tv',
    inline: t('my Fire TV with Vega OS', 'meinem Fire TV mit Vega OS'),
    name: t('Fire TV with Vega OS', 'Fire TV mit Vega OS'),
    option: t('Fire TV with Vega OS (some new sticks)', 'Fire TV mit Vega OS (manche neuen Sticks)'),
    result: 'yes',
    verdict: t('Yes, with a Google TV stick in the same TV', 'Ja, mit einem Google-TV-Stick am selben Fernseher'),
    get: t('Up to 4K and HDR, with a Google TV stick', 'Bis zu 4K und HDR, mit Google-TV-Stick'),
    short: t(
      'A stick with Google TV brings Nightjar to the same TV, in up to 4K and HDR.',
      'Ein Stick mit Google TV bringt Nightjar auf denselben Fernseher, in bis zu 4K und HDR.',
    ),
    steps: [
      ...onThePc,
      step('Plug a stick or box with Google TV into the same TV.', 'Steck einen Stick oder eine Box mit Google TV an denselben Fernseher.'),
      byDownloader,
      pair,
      controller,
      hdr,
    ],
    notes: [
      step(
        'A Fire TV with Fire OS brings Nightjar along, too: the Stick 4K Plus, the Stick 4K Max or the Cube.',
        'Auch ein Fire TV mit Fire OS bringt Nightjar mit: Stick 4K Plus, Stick 4K Max oder Cube.',
        { link: fireTv },
      ),
    ],
    links: [
      site(
        'https://www.aftvnews.com/these-are-the-fire-tvs-that-dont-support-sideloading-or-downloader-due-to-vega-os-replacing-fire-os/',
        'All Fire TVs with Vega OS, at AFTVnews',
        'Alle Fire TV mit Vega OS, bei AFTVnews (Englisch)',
      ),
    ],
    sources: [vega, apps, does, turningOn, hdrGuide, pairing],
  },
  {
    id: 'lg',
    screen: 'tv',
    inline: t('my LG TV', 'meinem LG-Fernseher'),
    name: t('LG TV', 'LG-Fernseher'),
    result: 'yes',
    get: t('Up to 4K and HDR', 'Bis zu 4K und HDR'),
    short: t(
      'Nightjar runs right on LG TVs from 2018 or later, in up to 4K, and in HDR on those from 2020 or later. One press wakes the PC.',
      'Nightjar läuft direkt auf LG-Fernsehern ab 2018 in bis zu 4K, ab 2020 auch in HDR. Ein Knopfdruck weckt den PC.',
    ),
    steps: [
      ...onThePc,
      step(
        'Install the app Developer Mode from LG’s store and sign in with an LG developer account. Turn on *Dev Mode Status*, let the TV restart and turn on *Key Server*.',
        'Installiere aus LGs Store die App Developer Mode und melde dich mit einem LG-Entwicklerkonto an. Schalte *Dev Mode Status* ein, lass den Fernseher neu starten und schalte *Key Server* ein.',
      ),
      step(
        'On a computer, install webOS Dev Manager and add the TV with its IP address and the passphrase from Developer Mode.',
        'Installiere webOS Dev Manager auf einem Computer und füge den Fernseher hinzu, mit seiner IP-Adresse und der Passphrase aus Developer Mode.',
        { link: site('https://github.com/webosbrew/dev-manager-desktop/releases', 'webOS Dev Manager', 'webOS Dev Manager') },
      ),
      step(
        'Download Nightjar for LG and choose the file in Dev Manager under *Apps → Install*. One file is for every TV.',
        'Lade Nightjar für LG herunter und wähl die Datei im Dev Manager unter *Apps → Install*. Eine Datei passt für jeden Fernseher.',
        { link: downloads },
      ),
      pair,
      controller,
      later(
        t('extend LG’s developer mode', 'LGs Entwicklermodus verlängern'),
        'Let Dev Manager extend LG’s developer mode. It runs for 50 hours at a time.',
        'Lass LGs Entwicklermodus vom Dev Manager verlängern. Er läuft immer 50 Stunden lang.',
      ),
      later(
        t('HDR', 'HDR'),
        'On LG TVs from 2020, check HDR in Nightjar’s settings and turn it on in the game.',
        'Prüf auf LG-Fernsehern ab 2020 die HDR-Einstellung in Nightjar und schalte HDR im Spiel ein.',
      ),
      wake,
    ],
    notes: [
      step(
        'On TVs from 2018 and 2019, begin with H.264, 1080p and 60 fps in Nightjar.',
        'Auf Fernsehern von 2018 und 2019 beginn in Nightjar mit H.264, 1080p und 60 fps.',
      ),
      step(
        'With Homebrew Channel, you install and update Nightjar right on the TV.',
        'Mit Homebrew Channel installierst und aktualisierst du Nightjar direkt auf dem Fernseher.',
        { link: guide('nightjar/webos/#install-with-homebrew-channel-automatic-updates', 'The address for your TV', 'Die Adresse für deinen Fernseher') },
      ),
    ],
    links: [guide('nightjar/webos/', 'The whole guide for LG TVs', 'Die ganze Anleitung für LG-Fernseher')],
    sources: [
      'client/docs/webos.md, “What it does”, “Install with Homebrew Channel (automatic updates)”, “Install with webOS Dev Manager”',
      turningOn,
      hdrGuide,
      waking,
      pairing,
    ],
  },
  {
    id: 'samsung',
    screen: 'tv',
    inline: t('my Samsung TV', 'meinem Samsung-Fernseher'),
    name: t('Samsung TV', 'Samsung-Fernseher'),
    result: 'yes',
    verdict: t('Yes, in the TV’s browser', 'Ja, im Browser des Fernsehers'),
    get: t('In the TV’s browser, without an app', 'Im Browser des Fernsehers, ohne App'),
    short: t(
      'Your games run right in the TV’s browser, without an app. Pick one with the remote and play with a controller.',
      'Deine Spiele laufen direkt im Browser des Fernsehers, ganz ohne App. Such mit der Fernbedienung eins aus und spiel mit dem Controller.',
    ),
    steps: [
      ...onThePc,
      pc(
        'In Rubylight, open *Advanced → Stream in the browser* and press *Turn on*. Rubylight restarts.',
        'Öffne in Rubylight *Erweitert → Im Browser streamen* und drück *Einschalten*. Rubylight startet neu.',
      ),
      step(
        'Open this address in the TV’s browser. YOUR-PC stands for the address Rubylight shows on *Home* under *PC details*.',
        'Öffne diese Adresse im Browser des Fernsehers. DEIN-PC steht für die Adresse, die Rubylight auf *Start* unter *PC-Details* zeigt.',
        { code: t('https://YOUR-PC:47991/play', 'https://DEIN-PC:47991/play') },
      ),
      step(
        'The browser asks once whether you trust the page. It comes from your own PC, so allow it.',
        'Der Browser fragt einmal, ob du der Seite vertraust. Sie kommt von deinem eigenen PC, also lass sie zu.',
      ),
      play(
        'The TV shows a PIN. Type it in at the PC under *Devices*, open the TV’s *Settings* there, set *This device can* to *Play games* and press *Save*.',
        'Der Fernseher zeigt eine PIN. Tippe sie am PC unter *Geräte* ein, öffne dort die *Einstellungen* des Fernsehers, stell *Dieses Gerät darf* auf *Spielen* und drück *Speichern*.',
      ),
      controller,
    ],
    notes: [
      step('Hold Back on the remote for a second, and the menu opens.', 'Halte auf der Fernbedienung Zurück eine Sekunde lang gedrückt, und das Menü öffnet sich.'),
      step(
        'A stick with Google TV brings the whole app to this TV, in 4K and HDR.',
        'Ein Stick mit Google TV bringt die ganze App auf diesen Fernseher, in 4K und HDR.',
        { link: googleTv },
      ),
    ],
    links: [guide('webrtc/#play-in-a-tv-browser', 'Playing in a TV’s browser', 'Spielen im Browser des Fernsehers')],
    sources: ['docs/webrtc.md, “Turn it on”, “Play in a TV browser”', 'docs/everyday-use.md, “Devices and permissions”', 'docs/getting-started.md, “Open the console”'],
  },
  {
    id: 'apple-tv',
    screen: 'tv',
    inline: t('my Apple TV', 'meinem Apple TV'),
    name: t('Apple TV', 'Apple TV'),
    result: 'yes',
    verdict: t('Yes, with Moonlight', 'Ja, mit Moonlight'),
    get: t('Up to 4K and HDR, with Moonlight', 'Bis zu 4K und HDR, mit Moonlight'),
    short: withMoonlight('in up to 4K and HDR', 'in bis zu 4K und HDR'),
    steps: [
      ...onThePc,
      step('Install Moonlight Game Streaming from the App Store.', 'Installiere Moonlight Game Streaming aus dem App Store.', { link: moonlight }),
      pairMoonlight,
      controllerTo('the Apple TV', 'dem Apple TV'),
      hdrInMoonlight,
    ],
    notes: [
      step(
        'Nightjar runs on the Apple TV 4K, too, with tvOS 17 or newer. The guide shows how to install it.',
        'Auch Nightjar läuft auf dem Apple TV 4K, ab tvOS 17. Die Anleitung zeigt, wie du es installierst.',
      ),
    ],
    links: [guide('nightjar/tvos/', 'Nightjar on Apple TV', 'Nightjar auf dem Apple TV')],
    sources: [anyApp, menu, hdrGuide, 'client/docs/tvos.md', store, pairing],
  },
  {
    id: 'other-tv',
    screen: 'tv',
    inline: t('another TV', 'einem anderen Fernseher'),
    name: t('Another TV', 'Ein anderer Fernseher'),
    result: 'yes',
    verdict: t('Yes, with a stick or box', 'Ja, mit einem Stick oder einer Box'),
    get: t('Up to 4K and HDR, with a stick or box', 'Bis zu 4K und HDR, mit Stick oder Box'),
    short: t(
      'A stick or box with Google TV brings Nightjar to any TV with HDMI, in up to 4K and HDR.',
      'Ein Stick oder eine Box mit Google TV bringt Nightjar auf jeden Fernseher mit HDMI, in bis zu 4K und HDR.',
    ),
    steps: [
      ...onThePc,
      step('Plug a stick or box with Google TV into the TV.', 'Steck einen Stick oder eine Box mit Google TV an den Fernseher.'),
      byDownloader,
      pair,
      controller,
      hdr,
    ],
    notes: [
      step(
        'Does the TV’s home screen say Google TV or Android TV? Then Nightjar runs right on it.',
        'Steht auf der Startseite des Fernsehers Google TV oder Android TV? Dann läuft Nightjar direkt darauf.',
        { link: googleTv },
      ),
      step('Does it say Fire TV? Then go this way.', 'Steht dort Fire TV? Dann geht es hier entlang.', { link: fireTv }),
      step('You can play your PC games on an Xbox, too, with the Moonlight app.', 'Auch auf einer Xbox spielst du deine PC-Spiele, mit der App Moonlight.'),
    ],
    links: [answer('samsung', 'In the TV’s browser', 'Im Browser des Fernsehers')],
    sources: [apps, does, anyApp, turningOn, hdrGuide, pairing, 'docs/webrtc.md, “Play in a TV browser”'],
  },
  {
    id: 'steam-deck',
    screen: 'handheld',
    inline: t('my Steam Deck or Linux handheld', 'meinem Steam Deck oder Linux-Handheld'),
    name: t('Steam Deck and Linux handhelds', 'Steam Deck und Linux-Handhelds'),
    result: 'yes',
    get: t('In Game Mode, with gyro and trackpads', 'Im Spielmodus, mit Gyro und Trackpads'),
    short: t(
      'Nightjar sits in your library in Game Mode, and Steam on the PC sees a real Steam Deck, with gyro, trackpads and back buttons.',
      'Nightjar liegt im Spielmodus in deiner Bibliothek, und Steam am PC sieht ein echtes Steam Deck, mit Gyro, Trackpads und Rücktasten.',
    ),
    steps: [
      ...onThePc,
      step('Press the Steam button and choose *Power → Switch to Desktop*.', 'Drück die Steam-Taste und wähl *Ein/Aus → Zum Desktop wechseln*.'),
      step(
        'Open this page in the browser there, copy this command and run it in Konsole.',
        'Öffne dort diese Seite im Browser, kopier diesen Befehl und führ ihn in Konsole aus.',
        { copy: flatpak },
      ),
      step(
        'In Steam, choose *Games → Add a Non-Steam Game to My Library*, check the box next to Nightjar and choose *Add Selected Programs*. Then go back to Game Mode. Nightjar is in your library there, under *Non-Steam*.',
        'Wähl in Steam *Spiele → Steam-fremdes Spiel meiner Bibliothek hinzufügen*, hak Nightjar an und wähl *Ausgewählte Programme hinzufügen*. Dann geh zurück in den Spielmodus. Dort steht Nightjar in deiner Bibliothek bei den Steam-fremden Spielen.',
      ),
      pair,
      later(
        t('gyro and trackpads', 'Gyro und Trackpads'),
        'For gyro, trackpads and back buttons, choose *Options…* in Rubylight’s setup, check *Install USB audio and haptics support* and leave Steam open on the PC.',
        'Für Gyro, Trackpads und Rücktasten klick im Setup von Rubylight auf *Options…*, setz das Häkchen bei *Install USB audio and haptics support* und lass Steam am PC offen.',
      ),
    ],
    notes: [
      step(
        'With Windows 11 23H2 or newer on the PC, the picture fits your screen exactly.',
        'Mit Windows 11 ab 23H2 auf dem PC passt das Bild genau auf deinen Bildschirm.',
      ),
      step(
        'Rubylight installs on SteamOS 3.8 or newer, too, and streams its games to your other screens.',
        'Rubylight gibt es auch für SteamOS ab 3.8. Dann streamst du die Spiele von dort auf deine anderen Bildschirme.',
        { link: answer('mac-linux', 'The steps for Linux and SteamOS', 'Die Schritte für Linux und SteamOS') },
      ),
    ],
    links: [guide('nightjar/steam-deck/', 'The whole guide for the Steam Deck', 'Die ganze Anleitung für das Steam Deck')],
    sources: [
      'client/docs/steam-deck.md, “Install”, “Add a Non-Steam Game”, “Game Mode controls”',
      'docs/configuration.md, “Steam Deck”',
      onDisplays,
      'docs/linux-install.md, “SteamOS”',
      'help.steampowered.com, Steam Deck Desktop FAQ (read 22 December 2026)',
      pairing,
    ],
  },
  {
    id: 'windows-handheld',
    screen: 'handheld',
    inline: t('my Windows handheld', 'meinem Windows-Handheld'),
    name: t('Windows handheld', 'Windows-Handheld'),
    result: 'yes',
    get: t('Full refresh rate, built-in controls', 'Volle Bildwiederholrate, eingebaute Tasten'),
    short: t(
      'You play at your screen’s full refresh rate, with the built-in buttons and sticks. One press wakes the PC and starts the game.',
      'Du spielst mit der vollen Bildwiederholrate deines Bildschirms und den eingebauten Tasten und Sticks. Ein Knopfdruck weckt den PC und startet das Spiel.',
    ),
    steps: [
      ...onThePc,
      step('Download Nightjar for Windows 10 and 11 and run the setup.', 'Lade Nightjar für Windows 10 und 11 herunter und starte das Setup.', { link: downloads }),
      pair,
      wake,
    ],
    notes: [step('Start and Back together open the Control Center over the game.', 'Start und Back zusammen öffnen das Kontrollzentrum über dem Spiel.')],
    links: [guide('nightjar/desktop/#installing', 'Nightjar for Windows', 'Nightjar für Windows')],
    sources: [desktop, 'client/docs/features.md, “Library”, “Interface”', 'client/docs/quick-start.md, “During a stream”', fullRate, waking, pairing],
  },
  {
    id: 'android-handheld',
    screen: 'handheld',
    inline: t('my Android handheld', 'meinem Android-Handheld'),
    name: t('Android handheld', 'Android-Handheld'),
    result: 'yes',
    get: t('Picks up the game from your TV', 'Holt das Spiel vom Fernseher herüber'),
    short: t(
      'On a Retroid Pocket or another Android handheld, you play with the built-in buttons and sticks. “Continue here” brings over the game that is running on the TV.',
      'Auf einem Retroid Pocket oder einem anderen Android-Handheld spielst du mit den eingebauten Tasten und Sticks. „Hier fortsetzen“ holt das Spiel vom Fernseher herüber.',
    ),
    steps: [...onThePc, android, pair],
    notes: [fromAndroid7],
    links: [googlePlay, guide('nightjar/launchers/', 'PC games in ES-DE, Daijisho and Beacon', 'PC-Spiele in ES-DE, Daijisho und Beacon')],
    sources: [apps, 'client/docs/settings.md, “Video”', 'docs/play-together.md, “Your own devices”', 'client/docs/FRONTENDS.md', pairing],
  },
  {
    id: 'android',
    screen: 'phone',
    inline: t('my Android phone or tablet', 'meinem Android-Handy oder -Tablet'),
    name: t('Android phone and tablet', 'Android-Handy und -Tablet'),
    result: 'yes',
    get: t('HDR up to Dolby Vision, touch controls', 'HDR bis Dolby Vision, Bildschirmtasten'),
    short: t(
      'Scan the code on your PC and play: in HDR up to Dolby Vision, with a controller or with buttons right on the screen.',
      'Code am PC scannen und spielen: in HDR bis Dolby Vision, mit Controller oder mit Tasten direkt auf dem Bildschirm.',
    ),
    steps: [
      ...onThePc,
      android,
      play(
        'In Rubylight, open *Devices → Pair a device*. Then open Nightjar on the same network as your PC, choose *Add PC → Scan QR code* and scan the code.',
        'Öffne in Rubylight *Geräte → Gerät koppeln*. Öffne dann Nightjar im selben Netzwerk wie dein PC, wähl *PC hinzufügen → QR-Code scannen* und scann den Code.',
      ),
      play(
        'Connect a controller, or turn on *Settings → Touch & keyboard → On-screen controls* in Nightjar.',
        'Verbinde einen Controller, oder schalte in Nightjar *Einstellungen → Touch & Tastatur → Bildschirmtasten* ein.',
      ),
      hdr,
    ],
    notes: [
      step(
        'With a monitor or TV connected, choose *More → Picture → Video output* in the Control Center. The game moves there, and the phone becomes the touchpad.',
        'Ist ein Monitor oder Fernseher angeschlossen, wähl im Kontrollzentrum *Mehr → Bild → Videoausgabe*. Das Spiel zieht dorthin um, und das Handy wird zum Touchpad.',
      ),
      fromAndroid7,
    ],
    links: [googlePlay, touch],
    sources: [
      apps,
      formats,
      turningOn,
      hdrGuide,
      'docs/getting-started.md, “Open the console”',
      'client/docs/pairing.md, “Pair with a QR code”',
      'client/docs/controls.md, “On-screen controls”, “Tablet zoom and external displays”',
    ],
  },
  {
    id: 'iphone',
    screen: 'phone',
    inline: t('my iPhone or iPad', 'meinem iPhone oder iPad'),
    name: t('iPhone and iPad', 'iPhone und iPad'),
    result: 'yes',
    verdict: t('Yes, with Moonlight', 'Ja, mit Moonlight'),
    get: t('Up to 120 fps and HDR, with Moonlight', 'Bis zu 120 fps und HDR, mit Moonlight'),
    short: withMoonlight('at up to 120 fps and in HDR', 'mit bis zu 120 fps und in HDR'),
    steps: [
      ...onThePc,
      step('Install Moonlight Game Streaming from the App Store.', 'Installiere Moonlight Game Streaming aus dem App Store.', { link: moonlight }),
      pairMoonlight,
      play('Connect a controller and play.', 'Verbinde einen Controller und spiel los.'),
      hdrInMoonlight,
    ],
    notes: [
      step(
        'Nightjar runs here, too, on iOS and iPadOS 16 or newer. The guide shows how to install it.',
        'Auch Nightjar läuft hier, ab iOS und iPadOS 16. Die Anleitung zeigt, wie du es installierst.',
      ),
    ],
    links: [guide('nightjar/ios/', 'Nightjar on iPhone and iPad', 'Nightjar auf iPhone und iPad')],
    sources: [anyApp, menu, hdrGuide, 'client/docs/ios.md, “Install (.ipa sideloading)”', store, pairing],
  },
  {
    id: 'windows',
    screen: 'laptop',
    inline: t('another Windows computer', 'einem anderen Windows-Rechner'),
    name: t('Another Windows computer', 'Ein anderer Windows-Rechner'),
    result: 'yes',
    get: t('HDR up to Dolby Vision, sound up to 7.1.4', 'HDR bis Dolby Vision, Ton bis 7.1.4'),
    short: t(
      'Play in a window or full screen, at your screen’s full refresh rate, with HDR up to Dolby Vision and sound up to 7.1.4.',
      'Spiel im Fenster oder auf dem ganzen Bildschirm, mit seiner vollen Bildwiederholrate, HDR bis Dolby Vision und Ton bis 7.1.4.',
    ),
    steps: [
      ...onThePc,
      step(
        'Download Nightjar for Windows 10 and 11 and run the setup. For an ARM chip, use the file with *arm64* in its name.',
        'Lade Nightjar für Windows 10 und 11 herunter und starte das Setup. Für einen ARM-Chip nimm die Datei mit *arm64* im Namen.',
        { link: downloads },
      ),
      pair,
      hdrOnComputer,
      surround,
    ],
    notes: [fromMoonlight],
    links: [guide('nightjar/desktop/#installing', 'Nightjar for Windows', 'Nightjar für Windows')],
    sources: [apps, desktop, formats, fullRate, turningOn, hdrGuide, moving, pairing],
  },
  {
    id: 'mac',
    screen: 'laptop',
    inline: t('my Mac', 'meinem Mac'),
    name: t('Mac', 'Mac'),
    result: 'yes',
    get: t('Full refresh rate, ProMotion included', 'Volle Bildwiederholrate, mit ProMotion'),
    short: t(
      'Play at your screen’s full refresh rate, ProMotion included. Nightjar runs on Apple and Intel chips, with macOS 13 or newer.',
      'Spiel mit der vollen Bildwiederholrate deines Bildschirms, auch mit ProMotion. Nightjar läuft auf Apple- und Intel-Chips, ab macOS 13.',
    ),
    steps: [
      ...onThePc,
      step(
        'Install Nightjar with Homebrew, or drag it from the DMG file to Applications.',
        'Installiere Nightjar mit Homebrew, oder zieh es aus der DMG-Datei in den Ordner Programme.',
        { copy: 'brew install --cask ramazankara/tap/nightjar', link: downloads },
      ),
      step(
        'Open Nightjar, close the notice with *Done* and choose *System Settings → Privacy & Security → Open Anyway*. Then allow the local network.',
        'Öffne Nightjar, schließ den Hinweis mit *Fertig* und wähl *Systemeinstellungen → Datenschutz & Sicherheit → Dennoch öffnen*. Erlaub danach das lokale Netzwerk.',
      ),
      pair,
    ],
    notes: [
      step(
        'On macOS 13 and 14, Control-click the app and choose *Open*.',
        'Unter macOS 13 und 14 klickst du die App mit gedrückter Control-Taste an und wählst *Öffnen*.',
      ),
      fromMoonlight,
    ],
    links: [guide('nightjar/desktop/#macos', 'Nightjar for macOS', 'Nightjar für macOS')],
    sources: [
      'client/README.md, “Install”, “Picture and sound”, “Requirements”',
      desktop,
      fullRate,
      'support.apple.com/102445 (read 22 December 2026)',
      moving,
      pairing,
    ],
  },
  {
    id: 'linux',
    screen: 'laptop',
    inline: t('my Linux computer', 'meinem Linux-Rechner'),
    name: t('Linux computer', 'Linux-Rechner'),
    result: 'yes',
    get: t('Window or full screen, HDR on KDE Plasma', 'Fenster oder Vollbild, HDR in KDE Plasma'),
    short: t(
      'Play in a window or full screen, in HDR on desktops such as KDE Plasma. Nightjar runs on Ubuntu 22.04, Debian 12, Fedora 36 and newer.',
      'Spiel im Fenster oder auf dem ganzen Bildschirm, auf Desktops wie KDE Plasma auch in HDR. Nightjar läuft ab Ubuntu 22.04, Debian 12 und Fedora 36.',
    ),
    steps: [
      ...onThePc,
      step(
        'With Flatpak, run this command. Or download .deb for Ubuntu and Debian, .rpm for Fedora, or the AppImage.',
        'Mit Flatpak genügt dieser Befehl. Oder lade .deb für Ubuntu und Debian, .rpm für Fedora oder das AppImage herunter.',
        { copy: flatpak, link: downloads },
      ),
      pair,
      hdrOnComputer,
    ],
    notes: [
      step(`${comingEn} With Flatpak, choose the file *Moonlight.conf* there.`, `${comingDe} Mit Flatpak wählst du dort die Datei *Moonlight.conf* aus.`),
      step('With Flatpak and Intel graphics, this lets the hardware do the decoding.', 'Mit Flatpak und Intel-Grafik übernimmt damit die Hardware das Dekodieren.', {
        copy: 'flatpak install --user flathub org.freedesktop.Platform.VAAPI.Intel//25.08',
      }),
    ],
    links: [guide('nightjar/desktop/#installing', 'All packages and commands', 'Alle Pakete und Befehle')],
    sources: [
      apps,
      desktop,
      'docs/getting-started.md, “Install commands and updates”',
      formats,
      turningOn,
      hdrGuide,
      moving,
      "client/docs/steam-deck.md, “What the Flatpak can't do”",
      pairing,
    ],
  },
]

/** The screens in the order of a home: the sofa, the hand, the desk. */
export const places: { id: string; name: Text; screens: Device['screen'][] }[] = [
  { id: 'on-the-tv', name: t('On the TV', 'Am Fernseher'), screens: ['tv'] },
  { id: 'in-your-hand', name: t('In your hand', 'In der Hand'), screens: ['handheld', 'phone'] },
  { id: 'on-a-computer', name: t('On a computer', 'Am Computer'), screens: ['laptop'] },
]

/* ---- Your Windows, your network, your controls ---- */

export const windows: Topic[] = [
  {
    id: 'windows-11',
    name: t('Windows 11, version 23H2 or newer', 'Windows 11 ab Version 23H2'),
    result: 'yes',
    get: t('A screen that fits your device exactly', 'Ein Bildschirm genau passend zum Gerät'),
    short: t(
      'Each device gets its own screen on the PC, in exactly its resolution. The monitors go dark while you play and come back as they were.',
      'Jedes Gerät bekommt am PC einen eigenen Bildschirm, genau in seiner Auflösung. Die Monitore bleiben dunkel, solange du spielst, und sind danach wieder da wie vorher.',
    ),
    steps: [],
    notes: [
      step(
        'To keep them on, choose *Settings → Quick settings → Monitors while streaming → Stay on* in Rubylight.',
        'Sollen sie anbleiben, wähl in Rubylight *Einstellungen → Schnelleinstellungen → Monitore beim Streamen → An lassen*.',
      ),
    ],
    links: [displays],
    sources: [requirements, 'docs/getting-started.md, “Open the console”', onDisplays],
  },
  {
    id: 'windows-10',
    name: t('Windows 10, and Windows 11 before 23H2', 'Windows 10 und Windows 11 vor 23H2'),
    result: 'yes',
    get: t('Your monitor’s picture on your device', 'Das Bild deines Monitors auf deinem Gerät'),
    short: t(
      'Rubylight streams your PC’s monitor. If the monitor offers your device’s resolution, it switches to it while you play and back afterwards.',
      'Rubylight streamt den Monitor am PC. Beherrscht er die Auflösung deines Geräts, wechselt er zum Spielen dorthin und danach zurück.',
    ),
    steps: [],
    notes: [
      step(
        'With two or more monitors on the PC, a button beside *Play* in Nightjar picks the one you see, on computers, iPhone, iPad and Apple TV.',
        'Hat der PC mehrere Monitore, wählst du in Nightjar neben *Spielen* den aus, den du siehst: am Computer, auf iPhone, iPad und Apple TV.',
        { link: guide('configuration/#keyboard-touch-pen-and-cursor', 'More about picking a monitor', 'Mehr zur Wahl des Monitors') },
      ),
      step('Windows shows your version under *Settings → System → About*.', 'Windows zeigt deine Version unter *Einstellungen → System → Info*.'),
    ],
    links: [displays],
    sources: [
      requirements,
      'docs/hardware-matrix.md, “2. Windows”',
      onDisplays,
      'docs/configuration.md, “Keyboard, touch, pen and cursor”',
      'support.microsoft.com, “Which version of Windows operating system am I running?” (read 22 December 2026)',
    ],
  },
  {
    id: 'hdr-greyed-out',
    name: t('HDR in Elden Ring', 'HDR in Elden Ring'),
    result: 'yes',
    get: t('Also Sekiro, Armored Core VI and Atomfall', 'Auch Sekiro, Armored Core VI und Atomfall'),
    short: t(
      'An HDR monitor, TV or dummy plug connected to the PC brings HDR to Elden Ring, Sekiro, Armored Core VI, Atomfall and the Resident Evil 2 and 3 remakes.',
      'Ein Monitor, Fernseher oder Dummy-Stecker mit HDR am PC bringt HDR in Elden Ring, Sekiro, Armored Core VI, Atomfall und die Remakes von Resident Evil 2 und 3.',
    ),
    steps: [
      step('Connect the HDR display to the graphics card and turn it on.', 'Schließ den HDR-Bildschirm an die Grafikkarte an und schalte ihn ein.'),
      step(
        'In Rubylight, open the game under *Games* and press *Play it on* with your display’s name.',
        'Öffne in Rubylight unter *Spiele* das Spiel und drück den Knopf *Auf … spielen* mit dem Namen deines Bildschirms.',
      ),
      step(
        'In Nightjar, check that *Settings → Quick settings → HDR* is set to *Auto (recommended)*. Start the stream and choose fullscreen in the game to use its HDR switch.',
        'Prüf in Nightjar, ob *Einstellungen → Schnelleinstellungen → HDR* auf *Auto (empfohlen)* steht. Starte den Stream und wähl im Spiel Vollbild, damit du HDR einschalten kannst.',
      ),
    ],
    notes: [
      step(
        'When Rubylight spots pale HDR, Nightjar offers *Read as HDR10* under *More → Quick* in the Control Center, and one press brings full colors to this stream.',
        'Erkennt Rubylight blasses HDR, bietet Nightjar im Kontrollzentrum unter *Mehr → Schnell* die Option *Als HDR10 lesen* an. Ein Druck darauf bringt kräftige Farben in diesen Stream.',
      ),
      step(
        'To keep them for the game, press *Read as HDR10* on its page in Rubylight while HDR is on in the game.',
        'Damit sie für das Spiel bleiben, drück auf seiner Seite in Rubylight *Als HDR10 lesen*, solange HDR im Spiel an ist.',
      ),
    ],
    links: [guide('configuration/#codecs-full-chroma-and-hdr', 'More about HDR', 'Mehr zu HDR')],
    sources: ['docs/configuration.md, “Codecs, full chroma and HDR”', 'client/docs/stream-health.md, “Colors of HDR games”', turningOn],
  },
  {
    id: 'workstation-mode',
    name: t('Working on the PC while someone plays on it', 'Am PC arbeiten, während jemand darauf spielt'),
    result: 'yes',
    verdict: t('Yes, on your own Windows desktop', 'Ja, in einem eigenen Windows-Desktop'),
    get: t('Your own Windows desktop on the laptop', 'Dein eigener Windows-Desktop am Laptop'),
    short: t(
      'While someone plays at the PC, you work on it from your laptop, on your own Windows desktop.',
      'Während jemand am PC spielt, arbeitest du vom Laptop aus auf demselben PC, in einem eigenen Windows-Desktop.',
    ),
    steps: [
      step('On the laptop, install Nightjar and pair it with the PC.', 'Installiere auf dem Laptop Nightjar und kopple ihn mit dem PC.', { link: downloads }),
      step(
        'At the PC, open *Second desktop* in Rubylight, choose *Set up* and go through the *PC checks*.',
        'Öffne am PC in Rubylight *Zweiter Desktop*, wähl *Einrichten* und geh die *PC-Prüfungen* durch.',
      ),
      step(
        'Add your programs and choose *Enable & verify second desktop*. If Windows asks for your password, type it in at the PC.',
        'Füge deine Programme hinzu und wähl *Zweiten Desktop aktivieren und prüfen*. Fragt Windows nach deinem Passwort, gib es am PC ein.',
      ),
      step(
        'Under *Device access*, choose *Edit access* for your laptop. Pick *View*, *Control*, *Full access* or *Custom*, then choose *Save access*.',
        'Wähl unter *Gerätezugriff* beim Laptop *Zugriff bearbeiten*. Wähl *Ansehen*, *Steuern*, *Vollzugriff* oder *Benutzerdefiniert* und dann *Zugriff speichern*.',
      ),
      step('On the laptop, open the PC in Nightjar and choose *Second desktop*.', 'Öffne auf dem Laptop den PC in Nightjar und wähl *Zweiter Desktop*.'),
    ],
    notes: [
      step('It works with Windows Pro, Education and Enterprise on the PC.', 'Es läuft mit Windows Pro, Education und Enterprise auf dem PC.'),
      step('Your programs open in the Windows account that is signed in at the PC.', 'Deine Programme öffnen sich im Windows-Konto, das am PC angemeldet ist.'),
    ],
    links: [guide('workstation-mode/', 'The whole guide', 'Die ganze Anleitung')],
    sources: [
      'docs/workstation-mode.md, “Prerequisites”, “Guided setup in the console”, “Manage access and sessions”',
      'docs/everyday-use.md, “Second desktop”',
      'client/README.md, “Second desktop: a Windows desktop of your own”',
      'client/docs/console.md, “Games and Second desktop”',
    ],
  },
  {
    id: 'background-game',
    name: t('Playing on a tablet while you use the PC', 'Auf dem Tablet spielen, während du den PC benutzt'),
    result: 'yes',
    verdict: t('Yes, the game runs in the background', 'Ja, das Spiel läuft im Hintergrund'),
    get: t('A game for them, the PC for you', 'Das Spiel nebenan, der PC für dich'),
    short: t(
      'A game runs in the background for one device, with its own picture, sound and controller. You keep your screen, your sound and your programs.',
      'Ein Spiel läuft im Hintergrund für ein Gerät, mit eigenem Bild, Ton und Controller. Dein Bildschirm, dein Ton und deine Programme bleiben bei dir.',
    ),
    steps: [
      step('Install Nightjar on the device and pair it with the PC.', 'Installiere Nightjar auf dem Gerät und kopple es mit dem PC.', { link: downloads }),
      step(
        'At the PC, open *Second desktop* in Rubylight, choose *Set up*, go through the *PC checks* and add at least one program.',
        'Öffne am PC in Rubylight *Zweiter Desktop*, wähl *Einrichten*, geh die *PC-Prüfungen* durch und füge mindestens ein Programm hinzu.',
      ),
      step(
        'Under *Picture and sound*, turn on *Isolated audio playback* and *Games in the background*, then choose *Enable & verify second desktop*.',
        'Schalte unter *Bild und Ton* die *Isolierte Audiowiedergabe* und *Spiele im Hintergrund* ein und wähl *Zweiten Desktop aktivieren und prüfen*.',
      ),
      step(
        'Add the game to the library with its own *.exe*, and turn on *Stream in the background* for the game or the device.',
        'Füge das Spiel mit seiner eigenen *.exe* zur Bibliothek hinzu und schalte für das Spiel oder das Gerät *Im Hintergrund streamen* ein.',
      ),
      step(
        'Disconnect controllers from the PC, connect one to the device and start the game in Nightjar.',
        'Trenn Controller vom PC, verbinde einen mit dem Gerät und starte das Spiel in Nightjar.',
      ),
    ],
    notes: [
      step(
        'It works with Windows Pro, Education and Enterprise on the PC, for one device at a time.',
        'Es läuft mit Windows Pro, Education und Enterprise auf dem PC, für ein Gerät zur gleichen Zeit.',
      ),
      step(
        'Games with anti-cheat, and those that only start through Steam or another launcher, play in an ordinary stream.',
        'Spiele mit Anti-Cheat und solche, die nur über Steam oder einen anderen Launcher starten, spielst du in einem gewöhnlichen Stream.',
      ),
    ],
    links: [guide('play-together/#background-streaming', 'More about games in the background', 'Mehr zu Spielen im Hintergrund')],
    sources: ['docs/workstation-mode.md, “FAQ”', 'docs/play-together.md, “Background streaming”', 'docs/configuration.md, “Background streaming”'],
  },
]

export const network: Topic[] = [
  {
    id: 'cable',
    name: t('The PC on a cable', 'Der PC am Kabel'),
    result: 'yes',
    get: t('A steady stream, even at 4K and 120 fps', 'Ein ruhiges Bild, auch bei 4K und 120 fps'),
    short: t(
      'A network cable on the PC steadies the stream, especially at 4K and 120 fps. Your device can stay on Wi-Fi.',
      'Ein Netzwerkkabel am PC macht den Stream ruhiger, vor allem bei 4K und 120 fps. Dein Gerät kann im WLAN bleiben.',
    ),
    steps: [],
    sources: [requirements, 'client/docs/quick-start.md', 'client/docs/webos.md, “Troubleshooting”'],
  },
  {
    id: 'wifi',
    name: t('Everything on Wi-Fi', 'Alles im WLAN'),
    result: 'yes',
    verdict: t('Yes, on 5 or 6 GHz', 'Ja, mit 5 oder 6 GHz'),
    get: t('A stream that adapts to your connection', 'Ein Stream, der sich deinem WLAN anpasst'),
    short: t(
      'For a great picture, play close to the router, on 5 or 6 GHz. Rubylight adapts the stream to your connection.',
      'Ein tolles Bild bekommst du nah am Router, mit 5 oder 6 GHz. Rubylight passt den Stream von selbst an die Verbindung an.',
    ),
    steps: [],
    notes: [
      step(
        'Auto chooses a starting bitrate using the measured connection when available, then adjusts it as you play.',
        'Wenn ein Messwert vorliegt, wählt „Auto“ die Startbitrate anhand deiner Verbindung und passt sie beim Spielen weiter an.',
      ),
      step(
        'Nightjar tells you when Auto lowers the bitrate to smooth out stutters. You can undo a trial change under *More → Picture → Diagnostics* on Android.',
        'Nightjar zeigt dir, wenn „Auto“ bei Ruckeln die Bitrate senkt. Auf Android kannst du eine Änderung auf Probe unter *Mehr → Bild → Diagnose* zurücknehmen.',
      ),
    ],
    links: [guide('picture-and-smoothness/#an-unsteady-network', 'How the stream stays steady', 'So bleibt der Stream ruhig')],
    sources: [
      'client/docs/stream-health.md, “What Auto changes”, “What it names”, “Wi-Fi facts”',
      'client/docs/PARITY-MATRIX.md, “PyroWave, 1080p60, 400 Mbps, 75 s per engine”',
      'docs/picture-and-smoothness.md, “An unsteady network”',
    ],
  },
  {
    id: 'away',
    name: t('Away from home', 'Unterwegs'),
    result: 'yes',
    verdict: t('Yes, over the internet', 'Ja, über das Internet'),
    get: t('Your games come along, encrypted', 'Deine Spiele kommen mit, verschlüsselt'),
    short: t(
      'Your PC stays at home, and your games come along: over Tailscale, or with Nightjar straight to the PC, encrypted and without an open port.',
      'Dein PC bleibt zu Hause, deine Spiele kommen mit: über Tailscale, oder mit Nightjar direkt zum PC, verschlüsselt und ohne offenen Port.',
    ),
    steps: [
      step('Pair the device at home and play there once.', 'Kopple das Gerät zu Hause und spiel dort einmal.'),
      step(
        'Install Tailscale on the PC and on the device, and sign in to the same account on both.',
        'Installiere Tailscale auf dem PC und auf dem Gerät und melde dich auf beiden mit demselben Konto an.',
        { link: site('https://tailscale.com/download', 'Tailscale', 'Tailscale') },
      ),
      step(
        'In the app on your device, add the PC once more, this time with the address Tailscale shows for it.',
        'Füge den PC in der App auf deinem Gerät noch einmal hinzu, diesmal mit der Adresse, die Tailscale für ihn anzeigt.',
      ),
      step(
        'Leave the PC on when you go. Once you’re away, turn on Tailscale on the device and start your game.',
        'Lass den PC an, wenn du gehst. Unterwegs schaltest du auf dem Gerät Tailscale ein und startest dein Spiel.',
      ),
    ],
    notes: [
      step(
        'Without Tailscale: turn on *Settings → Network → Discovery and internet → Play over the internet* in Rubylight, restart it and open Nightjar once at home.',
        'Ohne Tailscale: Schalte in Rubylight *Einstellungen → Netzwerk → Erkennung und Internet → Über das Internet spielen* ein, starte es neu und öffne Nightjar einmal zu Hause.',
      ),
      step(
        'With *Play over the internet* on in both apps, Tailscale and ZeroTier also run right inside them: join the same network under *Private networks* in Rubylight and in Nightjar.',
        'Ist *Über das Internet spielen* in beiden Apps an, laufen Tailscale und ZeroTier auch direkt darin: Tritt in Rubylight und in Nightjar unter *Private Netzwerke* demselben Netzwerk bei.',
        { link: guide('internet-play/#private-networks', 'Private networks, step by step', 'Private Netzwerke, Schritt für Schritt') },
      ),
      step(
        'Already away? Over the built-in Tailscale, you pair from there: choose *Add PC* in Nightjar and enter the PC’s Tailscale name or address.',
        'Schon unterwegs? Über das eingebaute Tailscale koppelst du auch von dort: Wähl in Nightjar *PC hinzufügen* und gib den Tailscale-Namen oder die Adresse des PCs ein.',
      ),
    ],
    links: [guide('play-anywhere/', 'Every way to play away from home', 'Alle Wege, unterwegs zu spielen')],
    sources: [
      'docs/play-anywhere.md, “Tailscale or another VPN”, “Play over the internet”',
      'docs/internet-play.md, “Private networks”',
      'client/docs/pairing.md, “Find the PC”',
      'client/docs/faq.md, “Can I stream outside my home network?”',
    ],
  },
]

export const controls: Topic[] = [
  {
    id: 'controller',
    name: t('Controller', 'Controller'),
    result: 'yes',
    get: t('DualSense, Switch Pro and Xbox', 'DualSense, Switch Pro und Xbox'),
    short: t(
      'Connect it to the device you play on. The game sees the matching one: a DualSense with adaptive triggers, a Switch Pro Controller or an Xbox controller.',
      'Verbinde ihn mit dem Gerät, auf dem du spielst. Das Spiel sieht den passenden: einen DualSense mit adaptiven Triggern, einen Switch Pro Controller oder einen Xbox-Controller.',
    ),
    steps: [],
    links: [guide('controllers/', 'More about controllers', 'Mehr zu Controllern')],
    sources: ['docs/controllers.md, “Controller types”'],
  },
  {
    id: 'touch',
    name: t('Fingers on the screen', 'Finger auf dem Bildschirm'),
    result: 'yes',
    get: t('Buttons and sticks where you want them', 'Tasten und Sticks, wo du sie haben willst'),
    short: t(
      'Nightjar puts buttons and sticks over the picture, wherever you like them. On Android, turn them on under *Settings → Touch & keyboard → On-screen controls*.',
      'Nightjar legt Tasten und Sticks über das Bild, genau dort, wo du sie haben willst. Unter Android schaltest du sie unter *Einstellungen → Touch & Tastatur → Bildschirmtasten* ein.',
    ),
    steps: [],
    links: [touch],
    sources: ['client/docs/controls.md, “On-screen controls”'],
  },
  {
    id: 'keyboard',
    name: t('Mouse and keyboard', 'Maus und Tastatur'),
    result: 'yes',
    get: t('Right in the game, just like at the PC', 'Direkt im Spiel, genau wie am PC'),
    short: t(
      'Connect them to the device you play on, and they work as if they were plugged into the PC.',
      'Schließ sie an das Gerät an, auf dem du spielst. Im Spiel reagieren sie, als steckten sie direkt am PC.',
    ),
    steps: [],
    links: [guide('controllers/#keyboard-mouse-touch-and-pen', 'More about mouse and keyboard', 'Mehr zu Maus und Tastatur')],
    sources: ['docs/controllers.md, “Keyboard, mouse, touch and pen”', 'docs/virtual-mouse.md, “Setup”'],
  },
  {
    id: 'remote',
    name: t('The TV’s remote', 'Die Fernbedienung'),
    result: 'yes',
    verdict: t('Yes, for everything around the game', 'Ja, für alles rund ums Spiel'),
    get: t('Pick a game, wake the PC, set the picture', 'Spiel wählen, PC wecken, Bild einstellen'),
    short: t(
      'It controls all of Nightjar: choose a game, wake the PC, change the picture. In the game, the arrows and OK work as the arrow keys and Enter.',
      'Damit bedienst du ganz Nightjar: Spiel aussuchen, PC wecken, Bild einstellen. Im Spiel sind Pfeile und OK die Pfeiltasten und die Eingabetaste.',
    ),
    steps: [],
    notes: [wake],
    links: [remote],
    sources: ['client/docs/controls.md, “TV and Fire TV remotes”', waking],
  },
]

/** Everything with an anchor on /works/. */
export const topics: Topic[] = [...cards, ...devices, ...windows, ...network, ...controls]

/** A text without the stars around words from a screen. */
export const plain = (text: string) => text.replaceAll('*', '')

/** A text in which no line ends in the middle of „Google-TV-Stick“. */
export const unbroken = (text: string) => text.replaceAll('-', '-\u2060')
