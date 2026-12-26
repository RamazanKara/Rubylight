/** Everything Rubylight and Nightjar can do, in the words of somebody who plays. /features/ shows all of it, the other
 *  pages take theirs from here by id, so a feature has one name and one description everywhere.
 *
 *  Every line says what one gets. Where something runs stands in `on`, how to turn it on stands in the guide it leads to.
 *  Sources: docs/features.md, client/docs/features.md, client/docs/CLIENT-PARITY.md and the guide each entry names. */

import type { Text } from './text.ts'

/** The systems Nightjar runs on, and the browser player. */
export const systems = ['android', 'ios', 'windows', 'mac', 'linux', 'appletv', 'lg', 'browser'] as const
export type System = (typeof systems)[number]
/** any: the PC does it, for everything that plays from it, Moonlight and the browser included. apps: the same for Nightjar
 *  and Moonlight. nightjar: Nightjar on every system. */
export type Where = 'any' | 'apps' | 'nightjar' | readonly System[]

const computers = ['windows', 'mac', 'linux'] as const
const both = ['android', ...computers] as const
const mobile = ['android', 'ios'] as const

/** `best` are the features the area is told with on /features/, the strongest first; the others follow in a dense list. */
export const areas = [
  {
    id: 'picture',
    name: { en: 'Picture', de: 'Bild' },
    lead: { en: 'As sharp and as smooth as your screen can show it.', de: 'So scharf und flüssig, wie dein Bildschirm es zeigen kann.' },
    best: ['hdr', 'own-screen', 'frame-warp', 'device-frames', 'refresh-rate'],
  },
  {
    id: 'sound',
    name: { en: 'Sound', de: 'Ton' },
    lead: { en: 'From the soundbar in the living room to headphones at night.', de: 'Von der Soundbar im Wohnzimmer bis zum Kopfhörer in der Nacht.' },
    best: ['surround', 'microphone', 'headphones', 'night-mode'],
  },
  {
    id: 'controls',
    name: { en: 'Controls', de: 'Steuerung' },
    lead: { en: 'Controller, touch, mouse, pen, or your phone in mid-air.', de: 'Controller, Touch, Maus, Stift oder dein Handy in der Luft.' },
    best: ['dualsense', 'gyro', 'touch-controls', 'controllers'],
  },
  {
    id: 'games',
    name: { en: 'Your games', de: 'Deine Spiele' },
    lead: { en: 'Everything you have installed, with its cover, one press away.', de: 'Alles, was du installiert hast, mit Cover und nur einen Knopfdruck entfernt.' },
    best: ['library', 'curtain', 'steam-accounts', 'linux-pc'],
  },
  {
    id: 'playing',
    name: { en: 'While you play', de: 'Beim Spielen' },
    lead: { en: 'Settings, clips and help open right over the game.', de: 'Einstellungen, Clips und Hilfe öffnen sich direkt über dem Spiel.' },
    best: ['continue-here', 'control-center', 'clips', 'suspend', 'stream-doctor'],
  },
  {
    id: 'together',
    name: { en: 'Together', de: 'Zusammen' },
    lead: { en: 'One PC is enough for everybody.', de: 'Ein PC reicht für alle.' },
    best: ['background-game', 'invite', 'split-screen', 'browser-guests', 'join'],
  },
  {
    id: 'away',
    name: { en: 'Away from home', de: 'Unterwegs' },
    lead: { en: 'Your PC stays at home. Your games come along.', de: 'Dein PC bleibt zu Hause. Deine Spiele kommen mit.' },
    best: ['internet', 'reconnect', 'roaming', 'adaptive-bitrate'],
  },
  {
    id: 'work',
    name: { en: 'More than games', de: 'Mehr als Spiele' },
    lead: { en: 'Your gaming PC is good for work, too.', de: 'Dein Spiele-PC taugt auch zum Arbeiten.' },
    best: ['workstation', 'files', 'assistant', 'extra-monitor'],
  },
  {
    id: 'yours',
    name: { en: 'In your hands', de: 'In deiner Hand' },
    lead: { en: 'What happens on your PC is up to you.', de: 'Was auf deinem PC passiert, bestimmst du.' },
    best: ['no-account', 'backup', 'pin-lock', 'take-over', 'device-rights'],
  },
] as const satisfies { id: string; name: Text; lead: Text; best: readonly string[] }[]
export type Area = (typeof areas)[number]['id']

export interface Feature {
  /** Also the anchor on /features/, so it never changes once it is published. */
  id: string
  area: Area
  name: Text
  text: Text
  on: Where
  /** The system it takes on the PC, if not every one will do. */
  pc?: 'windows' | 'windows11' | 'editions' | 'linux'
  /** The guide behind /docs/, with its heading. */
  guide: string
  /** The version that brought it, for the mark "New in ...". Only the current one is shown. */
  since?: string
}

export const features: Feature[] = [
  /* ---- Picture ---- */
  {
    id: 'hdr',
    area: 'picture',
    name: { en: 'Up to 8K, in HDR', de: 'Bis zu 8K, in HDR' },
    text: {
      en: 'From a phone to an 8K screen, with the bright highlights and rich colors of HDR. Nightjar picks AV1, HEVC or H.264, whichever suits your PC and your device best.',
      de: 'Vom Handy bis zum 8K-Bildschirm, mit strahlenden Lichtern und satten Farben. Nightjar wählt AV1, HEVC oder H.264, je nachdem, was am besten zu PC und Gerät passt.',
    },
    on: 'apps',
    guide: 'getting-started/#choose-your-stream-format',
  },
  {
    id: 'own-screen',
    area: 'picture',
    name: { en: 'A screen in your device’s shape', de: 'Ein Bildschirm in der Form deines Geräts' },
    text: {
      en: 'The PC creates a display in exactly your device’s resolution, with a refresh rate to match: ultrawide, handheld, or a phone held upright.',
      de: 'Der PC legt ein Display in genau der Auflösung deines Geräts an, mit passender Bildwiederholrate: ultrabreit, für den Handheld oder für das Handy im Hochformat.',
    },
    on: 'apps',
    guide: 'picture-and-smoothness/#displays',
    pc: 'windows11',
  },
  {
    id: 'linux-own-screen',
    area: 'picture',
    name: { en: 'A screen just for the game, on Linux', de: 'Unter Linux hat das Spiel seinen eigenen Bildschirm' },
    text: {
      en: 'Switch on Gamescope for a game on your Linux PC, and it runs in your device’s resolution and frame rate, with sound of its own. Your desktop stays out of the stream.',
      de: 'Schalte auf deinem Linux-PC für ein Spiel Gamescope ein, und es läuft in Auflösung und Bildrate deines Geräts, mit eigenem Ton. Dein Desktop bleibt aus dem Stream heraus.',
    },
    on: 'apps',
    guide: 'linux/#gamescope',
    pc: 'linux',
    since: '8.1',
  },
  {
    id: 'monitors-back',
    area: 'picture',
    name: { en: 'Dark monitors while you play', de: 'Dunkle Monitore, solange du spielst' },
    text: {
      en: 'The moment you play somewhere else, the PC’s monitors go dark. Afterwards they come back arranged, rotated and scaled as before.',
      de: 'Sobald du woanders spielst, werden die Monitore am PC dunkel. Danach sind sie wieder da, angeordnet, gedreht und skaliert wie vorher.',
    },
    on: 'any',
    guide: 'picture-and-smoothness/#displays',
    pc: 'windows11',
  },
  {
    id: 'refresh-rate',
    area: 'picture',
    name: { en: 'Up to 500 frames per second', de: 'Bis zu 500 Bilder pro Sekunde' },
    text: {
      en: 'Nightjar starts with your screen’s own refresh rate, be it 60, 144 or 240 Hz, and you can set any number up to 500.',
      de: 'Nightjar startet mit der Bildwiederholrate deines Bildschirms, ob 60, 144 oder 240 Hz, und du kannst jede Zahl bis 500 einstellen.',
    },
    on: 'nightjar',
    guide: 'nightjar/video-and-latency/#refresh-rate-and-vrr',
  },
  {
    id: 'dolby-vision',
    area: 'picture',
    name: { en: 'HDR up to Dolby Vision', de: 'HDR bis Dolby Vision' },
    text: {
      en: 'HDR10, HLG and Dolby Vision, and HDR10+ on Android. The PC measures the brightness of every scene, and your screen adjusts to each one.',
      de: 'HDR10, HLG und Dolby Vision, auf Android auch HDR10+. Der PC misst die Helligkeit jeder Szene, und dein Bildschirm stellt sich auf jede ein.',
    },
    on: ['android', 'windows'],
    guide: 'nightjar/video-and-latency/#hdr-formats',
  },
  {
    id: 'hdr-rescue',
    area: 'picture',
    name: { en: 'HDR the way the game meant it', de: 'HDR, wie das Spiel es gemeint hat' },
    text: {
      en: 'Nightjar recognizes the HDR of Elden Ring and others, even where Windows takes it for an ordinary picture. One press brings out the full colors.',
      de: 'Nightjar erkennt das HDR von Elden Ring und anderen Spielen, auch wo Windows es für ein gewöhnliches Bild hält. Ein Knopfdruck holt die vollen Farben hervor.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/stream-health/#colors-of-hdr-games',
    since: '8.1',
  },
  {
    id: 'frame-warp',
    area: 'picture',
    name: { en: 'Turn the camera, see it at once', de: 'Kamera drehen, sofort sehen' },
    text: {
      en: 'Frame Warp shows your turn at your screen’s very next refresh. Crosshair and HUD stay where they are.',
      de: 'Frame Warp zeigt deine Drehung schon beim nächsten Bildwechsel. Fadenkreuz und Anzeigen bleiben, wo sie sind.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/video-and-latency/#frame-warp',
  },
  {
    id: 'device-frames',
    area: 'picture',
    name: { en: '60 fps, smoother on 120 Hz', de: '60 fps, flüssiger auf 120 Hz' },
    text: {
      en: 'Turn on frame generation in Nightjar to fill the gaps between pictures. It uses more battery and can make mistakes in fast scenes. Your controls respond just as before.',
      de: 'Schalte die Zwischenbilder in Nightjar ein, damit Bewegungen flüssiger wirken. Das kostet Akku und kann in schnellen Szenen Bildfehler zeigen. Die Steuerung reagiert wie zuvor.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/video-and-latency/#frame-generation-on-this-device',
    since: '8.1',
  },
  {
    id: 'browser-sharpening',
    area: 'picture',
    name: { en: 'Sharper picture in the browser', de: 'Schärferes Bild im Browser' },
    text: {
      en: 'Playing a 1080p stream on a 4K screen? In browsers with WebGPU, turn on sharpening in the stream menu to bring out fine detail. Guests can switch it on in their bar too.',
      de: 'Du spielst in 1080p auf einem 4K-Bildschirm? In Browsern mit WebGPU kannst du im Stream-Menü feine Details nachschärfen. Gäste können das auch in ihrer Leiste einschalten.',
    },
    on: ['browser'],
    guide: 'webrtc/#sharper-picture',
    since: '8.1',
  },
  {
    id: 'real-vrr',
    area: 'picture',
    name: { en: 'In the game’s own rhythm', de: 'Im Rhythmus des Spiels' },
    text: {
      en: 'With G-Sync, FreeSync, HDMI VRR or Adaptive-Sync, your screen shows each picture in step with the game.',
      de: 'Mit G-Sync, FreeSync, HDMI VRR oder Adaptive-Sync zeigt dein Bildschirm jedes Bild genau im Takt des Spiels.',
    },
    on: both,
    guide: 'nightjar/real-vrr/',
  },
  {
    id: 'phase-lock',
    area: 'picture',
    name: { en: 'Pictures that arrive on the dot', de: 'Bilder, die pünktlich ankommen' },
    text: {
      en: 'Rubylight times each picture to arrive just before your screen refreshes, so you see it right away.',
      de: 'Rubylight schickt jedes Bild so los, dass es kurz vor dem nächsten Bildwechsel ankommt und du es sofort siehst.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'picture-and-smoothness/#smooth-motion',
  },
  {
    id: 'busy-card',
    area: 'picture',
    name: { en: 'Smooth beside a heavy game', de: 'Flüssig neben einem hungrigen Spiel' },
    text: {
      en: 'The game may use all of your NVIDIA or Radeon graphics card: the stream has a lane of its own on it, and its pictures no longer wait behind the game.',
      de: 'Das Spiel darf deine Grafikkarte von NVIDIA oder Radeon ganz auslasten: Der Stream hat auf ihr eine eigene Spur, und seine Bilder warten nicht mehr hinter dem Spiel.',
    },
    on: 'any',
    guide: 'configuration/#graphics-card-and-capture-method',
    pc: 'windows11',
    since: '8.1',
  },
  {
    id: 'tv-wifi',
    area: 'picture',
    name: { en: 'Smooth over Wi-Fi on your TV', de: 'Flüssig im WLAN am Fernseher' },
    text: {
      en: 'Your TV concentrates on the stream: on Android 13 and newer, it stops looking for other devices while you play. On a TCL TV, 54 pauses a minute became 3.',
      de: 'Dein Fernseher konzentriert sich auf den Stream: Mit Android 13 oder neuer hört er auf, beim Spielen nach anderen Geräten zu suchen. Auf einem TCL wurden aus 54 Pausen pro Minute 3.',
    },
    on: ['android'],
    guide: 'nightjar/stream-health/#a-tv-that-listens-for-other-devices',
    since: '8.1',
  },
  {
    id: 'even-motion',
    area: 'picture',
    name: { en: 'Even motion on fast screens', de: 'Gleichmäßige Bewegung auf schnellen Bildschirmen' },
    text: {
      en: 'At 60 fps on 120, 180 or 240 Hz, every picture stays on screen for the same length of time.',
      de: 'Bei 60 Bildern pro Sekunde auf 120, 180 oder 240 Hz bleibt jedes Bild gleich lange stehen.',
    },
    on: ['android', 'windows', 'linux'],
    guide: 'nightjar/video-and-latency/#refresh-rate-and-vrr',
  },
  {
    id: 'balanced-motion',
    area: 'picture',
    name: { en: 'Even motion from the first start', de: 'Von Anfang an gleichmäßig' },
    text: {
      en: 'On Android phones and TVs, Nightjar now starts with “Balanced”, and motion is more even. If you already play with it, Nightjar asks you once.',
      de: 'Auf Android-Handys und Fernsehern startet Nightjar jetzt mit „Ausgewogen“, und Bewegungen laufen gleichmäßiger. Spielst du schon damit, fragt Nightjar dich einmal.',
    },
    on: ['android'],
    guide: 'nightjar/video-and-latency/#refresh-rate-and-vrr',
    since: '8.1',
  },
  {
    id: 'ultra-low-latency',
    area: 'picture',
    name: { en: 'Ultra low latency', de: 'Ultraniedrige Latenz' },
    text: {
      en: 'Every millisecond counts? This new choice shows each picture as soon as it can. In our measurements on Android at 120 fps, that was about 4 ms sooner.',
      de: 'Jede Millisekunde zählt? Diese neue Wahl zeigt jedes Bild, sobald es geht. In unseren Messungen auf Android mit 120 fps war das etwa 4 ms früher.',
    },
    on: ['android', 'windows', 'linux'],
    guide: 'nightjar/video-and-latency/#what-ultra-low-latency-leaves-out',
    since: '8.1',
  },
  {
    id: 'thirty-fps',
    area: 'picture',
    name: { en: 'Even motion at 30 fps, too', de: 'Gleichmäßig auch bei 30 fps' },
    text: {
      en: 'With “Balanced”, a game at 30 fps keeps its own steady rhythm on an Android phone or TV with 60 Hz.',
      de: 'Mit „Ausgewogen“ behält ein Spiel mit 30 fps auf einem Android-Handy oder Fernseher mit 60 Hz seinen ruhigen Takt.',
    },
    on: ['android'],
    guide: 'nightjar/video-and-latency/#refresh-rate-and-vrr',
    since: '8.1',
  },
  {
    id: 'sharp-text',
    area: 'picture',
    name: { en: 'Small text stays sharp', de: 'Kleine Schrift bleibt scharf' },
    text: {
      en: 'Full color resolution (4:4:4) keeps colored text and thin lines crisp, in menus and on the desktop alike.',
      de: 'Volle Farbauflösung (4:4:4) hält farbige Schrift und feine Linien klar, in Menüs wie auf dem Desktop.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/video-and-latency/#hdr-and-color',
  },
  {
    id: 'ten-bit',
    area: 'picture',
    name: { en: 'Skies without stripes', de: 'Himmel ohne Streifen' },
    text: {
      en: '10-bit color smooths the gradients in skies and fog, even in games without HDR.',
      de: '10-Bit-Farben glätten die Verläufe in Himmel und Nebel, auch in Spielen ohne HDR.',
    },
    on: 'nightjar',
    guide: 'nightjar/video-and-latency/#hdr-and-color',
  },
  {
    id: 'rtx',
    area: 'picture',
    name: { en: 'RTX HDR and RTX Video', de: 'RTX HDR und RTX Video' },
    text: {
      en: 'A GeForce RTX card gives HDR to games that have none, and cleans up and sharpens the picture before it leaves the PC.',
      de: 'Eine GeForce RTX bringt HDR auch in Spiele, die keins haben, und bereinigt und schärft das Bild, bevor es den PC verlässt.',
    },
    on: 'apps',
    guide: 'configuration/#rtx-hdr-and-rtx-video-enhancement',
    pc: 'windows',
  },
  {
    id: 'upscaling',
    area: 'picture',
    name: { en: 'Sharper on big screens', de: 'Schärfer auf großen Bildschirmen' },
    text: {
      en: 'When the stream is smaller than your screen, Nightjar enlarges it and keeps the edges sharp, with FSR, Snapdragon GSR, MetalFX or your graphics card’s own upscaler.',
      de: 'Ist der Stream kleiner als dein Bildschirm, vergrößert Nightjar ihn und hält die Kanten scharf, mit FSR, Snapdragon GSR, MetalFX oder der Hochskalierung deiner Grafikkarte.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/video-and-latency/#upscaling',
  },
  {
    id: 'pyrowave',
    area: 'picture',
    name: { en: 'PyroWave for fast home networks', de: 'PyroWave für schnelle Heimnetze' },
    text: {
      en: 'A video format built for speed: up to 8 Gbps, with full color in HDR.',
      de: 'Ein Videoformat, das für Tempo gemacht ist: bis zu 8 Gbit/s, mit vollen Farben in HDR.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'configuration/#pyrowave',
  },
  {
    id: 'pyrowave-mac',
    area: 'picture',
    name: { en: 'PyroWave, quick on a Mac', de: 'PyroWave, flott auf dem Mac' },
    text: {
      en: 'On Macs with Apple silicon, the graphics chip decodes PyroWave so pictures reach the screen sooner.',
      de: 'Auf Macs mit Apple-Chip decodiert der Grafikchip PyroWave, damit die Bilder früher auf dem Bildschirm ankommen.',
    },
    on: ['mac'],
    guide: 'nightjar/desktop/#macos',
    since: '8.1',
  },
  {
    id: 'magnifier',
    area: 'picture',
    name: { en: 'A magnifying glass for the minimap', de: 'Eine Lupe für die Minimap' },
    text: { en: 'A small window over the game shows any part of it larger.', de: 'Ein kleines Fenster über dem Spiel zeigt eine Stelle davon größer.' },
    on: [...both, 'ios'],
    guide: 'nightjar/controls/#magnifier',
    since: '8.1',
  },
  {
    id: 'zoom',
    area: 'picture',
    name: { en: 'Small text, up close', de: 'Kleine Schrift, ganz nah' },
    text: {
      en: 'Zoom in with two fingers while you play, and slide to the spot you need.',
      de: 'Zieh das Bild mit zwei Fingern größer und schieb es zu der Stelle, die du brauchst, mitten im Spiel.',
    },
    on: mobile,
    guide: 'nightjar/controls/#tablet-zoom-and-external-displays',
  },
  {
    id: 'calibration',
    area: 'picture',
    name: { en: 'Colors made for your screen', de: 'Farben, die zu deinem Bildschirm passen' },
    text: {
      en: 'Calibrate HDR in three steps, or load a color table (.cube) and compare with one press.',
      de: 'Kalibriere HDR in drei Schritten, oder lade eine Farbtabelle (.cube) und vergleiche per Knopfdruck.',
    },
    on: [...both, 'ios'],
    guide: 'nightjar/video-and-latency/#client-side-3d-lut-calibration',
  },
  {
    id: 'second-screen',
    area: 'picture',
    name: { en: 'A picture for the second screen, too', de: 'Auch der zweite Bildschirm bekommt sein Bild' },
    text: {
      en: 'A handheld with two screens or a computer with two monitors gets a stream for each, in its own resolution.',
      de: 'Ein Handheld mit zwei Bildschirmen oder ein Computer mit zwei Monitoren bekommt für jeden einen Stream in dessen Auflösung.',
    },
    on: both,
    guide: 'nightjar/settings/#other-streaming-settings',
  },
  {
    id: 'foldables',
    area: 'picture',
    name: { en: 'Unfold it, and the game follows', de: 'Klapp es auf, und das Spiel macht mit' },
    text: {
      en: 'Open or close a foldable while you play, and the PC’s screen takes the new shape without a new connection.',
      de: 'Klapp dein Foldable beim Spielen auf oder zu, und der Bildschirm am PC nimmt die neue Form an, ohne neu zu verbinden.',
    },
    on: ['android'],
    guide: 'nightjar/video-and-latency/#foldables',
    since: '8.1',
  },
  {
    id: 'iphone-duo',
    area: 'picture',
    name: { en: 'Half open on the table', de: 'Halb aufgeklappt auf dem Tisch' },
    text: {
      en: 'Set your iPhone Duo down half open: the game runs above the fold, and the on-screen controls sit below it.',
      de: 'Stell ein iPhone Duo halb aufgeklappt hin: Über dem Falz läuft das Spiel, darunter liegen die Bildschirmtasten.',
    },
    on: ['ios'],
    guide: 'nightjar/ios/#what-it-does',
  },
  {
    id: 'external-monitor',
    area: 'picture',
    name: { en: 'Big picture from a small phone', de: 'Großes Bild vom kleinen Handy' },
    text: {
      en: 'Connect a monitor or TV to your phone or tablet and move the game there. The phone becomes the touchpad.',
      de: 'Schließ einen Monitor oder Fernseher an dein Handy oder Tablet an und hol das Spiel dorthin. Das Handy wird zum Touchpad.',
    },
    on: mobile,
    guide: 'nightjar/controls/#tablet-zoom-and-external-displays',
  },
  {
    id: 'presets',
    area: 'picture',
    name: { en: 'Choose a preset and play', de: 'Vorgabe wählen und losspielen' },
    text: {
      en: 'Lowest latency, Balanced or Reference quality: for everything, for one device or for one game.',
      de: 'Niedrigste Latenz, Ausgewogen oder Referenzqualität: für alles, für ein Gerät oder für ein Spiel.',
    },
    on: 'any',
    guide: 'configuration/#stream-presets',
  },

  /* ---- Sound ---- */
  {
    id: 'surround',
    area: 'sound',
    name: { en: 'Surround up to 7.1.4', de: 'Surround bis 7.1.4' },
    text: {
      en: 'Hear what is beside, behind and above you. “Audio passthrough” brings it to your speakers lossless; on Android, 5.1 also reaches your receiver as Dolby Digital Plus.',
      de: 'Hör, was neben, hinter und über dir passiert. „Audio-Passthrough“ bringt den Ton verlustfrei zu deinen Lautsprechern; auf Android geht 5.1 auch als Dolby Digital Plus an den Receiver.',
    },
    on: ['android', 'windows'],
    guide: 'nightjar/video-and-latency/#sound',
  },
  {
    id: 'surround-check',
    area: 'sound',
    name: { en: 'Nightjar notices when surround turns into stereo', de: 'Nightjar merkt, wenn aus Surround Stereo wird' },
    text: {
      en: 'You chose 5.1 or 7.1, but the output plays stereo? Turn off “Hide connection warnings”, and Nightjar tells you so.',
      de: 'Du hast 5.1 oder 7.1 gewählt, aber die Ausgabe spielt Stereo? Schalte „Verbindungswarnungen ausblenden“ aus, und Nightjar sagt es dir.',
    },
    on: both,
    guide: 'nightjar/video-and-latency/#surround-and-a-subwoofer',
    since: '8.1',
  },
  {
    id: 'headphones',
    area: 'sound',
    name: { en: 'Surround on headphones', de: 'Surround im Kopfhörer' },
    text: {
      en: 'You hear where every sound comes from. On Android it even follows your head, with headphones that track it.',
      de: 'Du hörst, woher jedes Geräusch kommt. Auf Android folgt es sogar deinem Kopf, wenn der Kopfhörer seine Bewegung meldet.',
    },
    on: 'any',
    guide: 'nightjar/video-and-latency/#spatial-sound',
  },
  {
    id: 'night-mode',
    area: 'sound',
    name: { en: 'Night mode', de: 'Nachtmodus' },
    text: {
      en: 'Loud scenes get quieter and quiet ones louder, so the rest of the house can sleep.',
      de: 'Laute Szenen werden leiser und leise lauter, damit der Rest des Hauses schlafen kann.',
    },
    on: 'any',
    guide: 'configuration/#surround-night-mode-and-headphone-surround',
  },
  {
    id: 'microphone',
    area: 'sound',
    name: { en: 'Join the voice chat', de: 'Beim Sprachchat mitreden' },
    text: {
      en: 'The microphone in your phone, headset or laptop works on the PC as if it were plugged in there.',
      de: 'Das Mikrofon von Handy, Headset oder Laptop funktioniert am PC, als wäre es dort eingesteckt.',
    },
    on: [...both, 'ios'],
    guide: 'microphone/',
  },
  {
    id: 'phone-microphone',
    area: 'sound',
    name: { en: 'Your phone as the PC’s microphone', de: 'Dein Handy als Mikrofon für den PC' },
    text: {
      en: 'You play at your desk, and your phone carries your voice into the chat, without a stream.',
      de: 'Du spielst am Schreibtisch, und dein Handy bringt deine Stimme in den Chat, ganz ohne Stream.',
    },
    on: [...both, 'ios'],
    guide: 'nightjar/console/#microphone-only',
  },
  {
    id: 'party-mix',
    area: 'sound',
    name: { en: 'Everybody sets their own mix', de: 'Jeder mischt seinen eigenen Ton' },
    text: {
      en: 'Each player balances game and voices, turns individual guests up or down, and lets the game get quieter when somebody talks.',
      de: 'Jeder stellt für sich ein, wie laut Spiel und Stimmen sind, regelt einzelne Gäste und lässt das Spiel leiser werden, wenn jemand spricht.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'play-together/#couch-party-audio',
  },
  {
    id: 'game-sound',
    area: 'sound',
    name: { en: 'The game and nothing else', de: 'Nur das Spiel, sonst nichts' },
    text: { en: 'Stream just the game’s sound. Messages and music stay on the PC.', de: 'Übertrage nur den Ton des Spiels. Nachrichten und Musik bleiben am PC.' },
    on: 'any',
    guide: 'configuration/#game-only-audio',
  },
  {
    id: 'both-rooms',
    area: 'sound',
    name: { en: 'Sound in two rooms', de: 'Ton in zwei Zimmern' },
    text: { en: 'A game can play through the PC’s own speakers at the same time.', de: 'Ein Spiel kann zugleich über die Lautsprecher am PC laufen.' },
    on: 'any',
    guide: 'everyday-use/#start-leave-and-end-a-game',
  },
  {
    id: 'sound-to-rumble',
    area: 'sound',
    name: { en: 'Feel what you hear', de: 'Spüren, was du hörst' },
    text: {
      en: 'Bass and explosions become vibration in your phone or controller, even in games that never vibrate.',
      de: 'Bässe und Explosionen werden zu Vibration in deinem Handy oder Controller, auch in Spielen, die selbst nie vibrieren.',
    },
    on: mobile,
    guide: 'nightjar/settings/#audio',
  },
  {
    id: 'calm-sound',
    area: 'sound',
    name: { en: 'Calm sound on restless Wi-Fi', de: 'Ruhiger Ton bei unruhigem WLAN' },
    text: {
      en: 'Music and voices play on evenly: Nightjar learns how late sound arrives on your network and keeps just enough of it ready.',
      de: 'Musik und Stimmen laufen ruhig weiter: Nightjar lernt, wie spät der Ton in deinem Netz ankommt, und hält gerade genug davon bereit.',
    },
    on: [...computers, 'ios', 'appletv', 'lg'],
    guide: 'nightjar/video-and-latency/#sound',
    since: '8.1',
  },

  /* ---- Controls ---- */
  {
    id: 'controllers',
    area: 'controls',
    name: { en: 'Up to 16 controllers', de: 'Bis zu 16 Controller' },
    text: {
      en: 'Xbox, PlayStation, Switch Pro, Switch 2 Pro, Steam Deck and Steam Controller. Which kind the game sees is up to you.',
      de: 'Xbox, PlayStation, Switch Pro, Switch 2 Pro, Steam Deck und Steam Controller. Welche Sorte das Spiel sieht, bestimmst du.',
    },
    on: 'any',
    guide: 'controllers/',
  },
  {
    id: 'more-rumble',
    area: 'controls',
    name: { en: 'Wired controllers that vibrate', de: 'Vibration auch am Kabel' },
    text: {
      en: 'Many wired Xbox controllers stay still on Android phones and TVs. Nightjar makes them vibrate, and the Razer Kishi Ultra even gets the haptics of a DualSense.',
      de: 'Viele Xbox-Controller am Kabel bleiben an Android-Handys und Fernsehern stumm. Nightjar lässt sie vibrieren, und der Razer Kishi Ultra bekommt sogar die Haptik eines DualSense.',
    },
    on: ['android'],
    guide: 'nightjar/controls/#controllers-and-buttons',
    since: '8.1',
  },
  {
    id: 'dualsense',
    area: 'controls',
    name: { en: 'Everything a DualSense can do', de: 'Alles, was ein DualSense kann' },
    text: {
      en: 'Triggers that push back, the light bar, fine haptics, and even the speaker in the controller.',
      de: 'Trigger, die sich wehren, die Lichtleiste, feine Haptik und sogar der Lautsprecher im Controller.',
    },
    on: both,
    guide: 'dualsense-haptics/',
  },
  {
    id: 'dualsense-apple',
    area: 'controls',
    name: { en: 'Triggers that push back, on iPhone too', de: 'Trigger, die sich wehren, auch am iPhone' },
    text: {
      en: 'On iPhone, iPad and Apple TV, your DualSense’s triggers push back, give like a gun’s trigger and vibrate, just as the game wants.',
      de: 'Auf iPhone, iPad und Apple TV leisten die Trigger deines DualSense Widerstand, geben nach wie ein Abzug und vibrieren, ganz wie das Spiel es will.',
    },
    on: ['ios', 'appletv'],
    guide: 'nightjar/ios/#what-it-does',
    since: '8.1',
  },
  {
    id: 'steam-deck',
    area: 'controls',
    name: { en: 'Your Steam Deck stays a Steam Deck', de: 'Dein Steam Deck bleibt ein Steam Deck' },
    text: {
      en: 'Steam on the PC sees a Deck and uses your Deck layouts, with the gyro and the back buttons.',
      de: 'Steam am PC erkennt ein Deck und nimmt deine Deck-Layouts, mit Gyro und Rücktasten.',
    },
    on: ['linux'],
    guide: 'configuration/#steam-deck',
  },
  {
    id: 'gyro',
    area: 'controls',
    name: { en: 'Aim by moving', de: 'Zielen per Bewegung' },
    text: {
      en: 'With the gyro in your controller, or with your phone’s when the two are mounted together. Always, or while you hold a button.',
      de: 'Mit dem Gyro im Controller oder mit dem deines Handys, wenn du beide zusammenklemmst. Immer oder solange du eine Taste hältst.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/controls/#your-phone-as-the-gyro',
  },
  {
    id: 'remap',
    area: 'controls',
    name: { en: 'Make every button do what you want', de: 'Jede Taste neu belegen' },
    text: {
      en: 'Give buttons, sticks and triggers new tasks, set the dead zones, and see right away what changes.',
      de: 'Gib Tasten, Sticks und Triggern neue Aufgaben, stell die Totzonen ein und sieh sofort, was sich ändert.',
    },
    on: 'nightjar',
    guide: 'nightjar/controls/#controllers-and-buttons',
  },
  {
    id: 'touch-controls',
    area: 'controls',
    name: { en: 'Touch controls, built your way', de: 'Bildschirmtasten, wie du sie willst' },
    text: {
      en: 'Move, resize and mirror them, hide what you don’t need, and keep one layout for landscape and one for portrait.',
      de: 'Verschieb, vergrößere und spiegle sie, blende aus, was du nicht brauchst, und behalte je ein Layout für Quer- und Hochformat.',
    },
    on: mobile,
    guide: 'nightjar/controls/#on-screen-controls',
  },
  {
    id: 'touch-zones',
    area: 'controls',
    name: { en: 'Touch zones for shooters', de: 'Touch-Zonen für Shooter' },
    text: {
      en: 'Put your left thumb down anywhere on the left to walk, look around with the right one, aim by turning the phone, and keep a layout for each game.',
      de: 'Setz den linken Daumen irgendwo links auf und lauf los, sieh dich mit dem rechten um, ziel durch Drehen des Handys, und behalte ein Layout für jedes Spiel.',
    },
    on: ['android'],
    guide: 'nightjar/controls/#on-screen-controls',
  },
  {
    id: 'browser-touch',
    area: 'controls',
    name: { en: 'Sticks and buttons in the browser', de: 'Sticks und Tasten im Browser' },
    text: {
      en: 'On a phone or tablet they sit right on top of the picture, ready to play.',
      de: 'Auf Handy und Tablet liegen sie direkt über dem Bild, und du spielst los.',
    },
    on: ['browser'],
    guide: 'webrtc/#play-in-a-tv-browser',
    since: '8.1',
  },
  {
    id: 'quick-wheel',
    area: 'controls',
    name: { en: 'Eight shortcuts under your thumb', de: 'Acht Kürzel unter dem Daumen' },
    text: {
      en: 'Hold Start and flick the stick: screenshot, keyboard, save a clip, Alt+Tab. You choose what goes where.',
      de: 'Halte Start gedrückt und kipp den Stick: Bildschirmfoto, Tastatur, Clip speichern, Alt+Tab. Was wo liegt, bestimmst du.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/controls/#hold-start-radial-wheel',
  },
  {
    id: 'pad-shortcuts',
    area: 'controls',
    name: { en: 'Keyboard shortcuts on the controller', de: 'Tastenkürzel auf dem Controller' },
    text: { en: 'Put any shortcut on a combination such as Select + X.', de: 'Leg ein beliebiges Kürzel auf eine Kombination wie Select + X.' },
    on: [...both, 'ios'],
    guide: 'nightjar/controls/#custom-keyboard-shortcuts',
    since: '8.1',
  },
  {
    id: 'pointer',
    area: 'controls',
    name: { en: 'A mouse pointer that keeps up', de: 'Ein Mauszeiger, der mitkommt' },
    text: {
      en: 'Your device draws the PC’s pointer itself, as fast as its screen, and Nightjar knows when a game wants the mouse.',
      de: 'Dein Gerät zeichnet den Zeiger des PCs selbst, so schnell wie sein Bildschirm, und Nightjar erkennt, wann ein Spiel die Maus will.',
    },
    on: [...both, 'ios', 'browser'],
    guide: 'nightjar/controls/#mouse-modes',
  },
  {
    id: 'pc-keyboard',
    area: 'controls',
    name: { en: 'A whole PC keyboard on the TV', de: 'Eine ganze PC-Tastatur am Fernseher' },
    text: {
      en: 'Esc, F1 to F12, Alt+Tab and the Windows key, with a controller, a remote, a mouse or a finger.',
      de: 'Esc, F1 bis F12, Alt+Tab und die Windows-Taste, mit Controller, Fernbedienung, Maus oder Finger.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/controls/#pc-keyboard',
  },
  {
    id: 'system-keys',
    area: 'controls',
    name: { en: 'Alt+Tab, here or on the PC', de: 'Alt+Tab, hier oder am PC' },
    text: {
      en: 'One shortcut decides while you play where Alt+Tab, the Windows key and the like go: to the game, or to the device in front of you.',
      de: 'Ein Kürzel entscheidet mitten im Spiel, wohin Alt+Tab, die Windows-Taste und Ähnliches gehen: ins Spiel oder an das Gerät vor dir.',
    },
    on: both,
    guide: 'nightjar/controls/#system-keys-here-or-on-the-pc',
    since: '8.1',
  },
  {
    id: 'keyboard-follows',
    area: 'controls',
    name: { en: 'The keyboard comes when you need it', de: 'Die Tastatur kommt, wenn du sie brauchst' },
    text: {
      en: 'Choose a text field in the picture, and a keyboard opens on your device. Leave the field, and it goes away again.',
      de: 'Wähl im Bild ein Textfeld, und auf deinem Gerät geht eine Tastatur auf. Verlässt du das Feld, geht sie wieder zu.',
    },
    on: [...both, 'ios', 'lg'],
    guide: 'nightjar/controls/#keyboard-follows-text-fields',
  },
  {
    id: 'pen-and-touchpad',
    area: 'controls',
    name: { en: 'Pen and touchpad, as you know them', de: 'Stift und Touchpad, wie du sie kennst' },
    text: {
      en: 'Draw with pressure and tilt, and swipe with three or four fingers as on a laptop.',
      de: 'Zeichne mit Druck und Neigung, und wisch mit drei oder vier Fingern wie am Laptop.',
    },
    on: both,
    guide: 'nightjar/controls/#mouse-and-keyboard',
  },
  {
    id: 'apple-pencil',
    area: 'controls',
    name: { en: 'Your Pencil draws on the PC', de: 'Dein Pencil zeichnet am PC' },
    text: {
      en: 'On an iPad, you draw in the PC’s programs with your Apple Pencil, pressure and tilt included.',
      de: 'Auf dem iPad zeichnest du mit dem Apple Pencil in den Programmen am PC, mit Druck und Neigung.',
    },
    on: ['ios'],
    guide: 'nightjar/ios/#what-it-does',
  },
  {
    id: 'steady-input',
    area: 'controls',
    name: { en: 'Every press arrives', de: 'Jeder Tastendruck kommt an' },
    text: {
      en: 'Each packet also carries the presses before it, so every single one counts, even over busy Wi-Fi.',
      de: 'Jedes Paket bringt auch die Tastendrücke davor noch einmal mit. So zählt jeder einzelne, auch im vollen WLAN.',
    },
    on: 'nightjar',
    guide: 'control-messages/#0x5554-numbered-input',
    since: '8.1',
  },
  {
    id: 'own-lane',
    area: 'controls',
    name: { en: 'A lane of its own for the controls', de: 'Eine eigene Spur für die Steuerung' },
    text: {
      en: 'Sticks, gyro and mouse travel on their own and never wait for anything else.',
      de: 'Sticks, Gyro und Maus reisen auf eigenem Weg und warten nie auf etwas anderes.',
    },
    on: 'nightjar',
    guide: 'control-messages/#0x5554-numbered-input',
  },
  {
    id: 'without-focus',
    area: 'controls',
    name: { en: 'The controller stays with the game', de: 'Der Controller bleibt beim Spiel' },
    text: {
      en: 'Somebody plays on the tablet while you write an email at the PC. Choose “Xbox 360 (works without focus)” for it, and its controller stays with the game, whichever window is in front.',
      de: 'Jemand spielt auf dem Tablet, du schreibst am PC eine E-Mail. Wähl dafür „Xbox 360 (funktioniert ohne Fokus)“, und sein Controller bleibt beim Spiel, egal welches Fenster vorn ist.',
    },
    on: 'any',
    guide: 'configuration/#controllers',
    since: '8.1',
  },
  {
    id: 'controller-only',
    area: 'controls',
    name: { en: 'Your phone as the controller', de: 'Dein Handy als Controller' },
    text: {
      en: 'Send controller, keyboard and mouse to the PC, and leave the picture on its monitor.',
      de: 'Schick Controller, Tastatur und Maus an den PC, und lass das Bild auf seinem Monitor.',
    },
    on: 'nightjar',
    guide: 'nightjar/controls/#input-only-on-any-pc',
  },
  {
    id: 'usb',
    area: 'controls',
    name: { en: 'Plug it in here, use it there', de: 'Hier eingesteckt, dort benutzt' },
    text: {
      en: 'Plug a drawing tablet or another USB device into your laptop or phone, and it shows up on the PC as if it were plugged in there.',
      de: 'Steck ein Zeichentablett oder ein anderes USB-Gerät an deinen Laptop oder dein Handy, und es taucht am PC auf, als steckte es dort.',
    },
    on: both,
    guide: 'usb-forwarding/',
  },
  {
    id: 'emulators',
    area: 'controls',
    name: { en: 'Motion controls for emulators', de: 'Bewegungssteuerung für Emulatoren' },
    text: {
      en: 'Cemu, Dolphin and Citra read the gyro and the buttons of up to four streamed controllers.',
      de: 'Cemu, Dolphin und Citra lesen Gyro und Tasten von bis zu vier gestreamten Controllern.',
    },
    on: 'apps',
    guide: 'configuration/#motion-server-for-emulators-dsu',
  },

  /* ---- Your games ---- */
  {
    id: 'library',
    area: 'games',
    name: { en: 'Your launchers, one library', de: 'Deine Launcher, eine Bibliothek' },
    text: {
      en: 'Your games from Steam, Epic Games, GOG, Xbox, EA app, Ubisoft Connect, Battle.net and the Microsoft Store show up automatically. Playnite and ROM folders join in with a few clicks.',
      de: 'Deine Spiele aus Steam, Epic Games, GOG, Xbox, EA app, Ubisoft Connect, Battle.net und dem Microsoft Store sind von selbst da. Playnite und ROM-Ordner kommen mit ein paar Klicks dazu.',
    },
    on: 'any',
    guide: 'everyday-use/#games-and-apps',
  },
  {
    id: 'linux-pc',
    area: 'games',
    name: { en: 'Your Linux PC streams, too', de: 'Auch dein Linux-PC streamt' },
    text: {
      en: 'One line installs Rubylight on Ubuntu, Debian, Fedora, openSUSE, Arch or SteamOS. Then your games, or the whole desktop, are on every screen. New versions install right from Nightjar.',
      de: 'Eine Zeile installiert Rubylight auf Ubuntu, Debian, Fedora, openSUSE, Arch oder SteamOS. Danach sind deine Spiele oder dein Desktop auf jedem Bildschirm. Updates startest du aus Nightjar.',
    },
    on: 'any',
    guide: 'linux-install/',
    pc: 'linux',
    since: '8.1',
  },
  {
    id: 'steamos',
    area: 'games',
    name: { en: 'SteamOS streams, too', de: 'Auch SteamOS streamt' },
    text: {
      en: 'From SteamOS 3.8 on, one line installs Rubylight without a password, and a system update leaves it alone. Game Mode and Desktop Mode then come to your other screens.',
      de: 'Ab SteamOS 3.8 installiert eine Zeile Rubylight ganz ohne Passwort, und ein Systemupdate lässt es in Ruhe. Spielmodus und Desktopmodus kommen dann auf deine anderen Bildschirme.',
    },
    on: 'any',
    guide: 'linux-install/#steamos',
    pc: 'linux',
    since: '8.1',
  },
  {
    id: 'last-game',
    area: 'games',
    name: { en: 'Your last game is waiting', de: 'Dein letztes Spiel wartet schon' },
    text: { en: 'Open Nightjar and press once. If the PC is asleep, it wakes up first.', de: 'Öffne Nightjar und drück einmal. Schläft der PC, wacht er vorher auf.' },
    on: 'nightjar',
    guide: 'nightjar/console/#home',
  },
  {
    id: 'all-pcs',
    area: 'games',
    name: { en: 'All your PCs in one place', de: 'Alle deine PCs an einem Ort' },
    text: {
      en: 'The library holds the games of all your paired PCs, including the ones that run Sunshine, Apollo or Vibepollo.',
      de: 'In der Bibliothek stehen die Spiele aller gekoppelten PCs, auch der PCs mit Sunshine, Apollo oder Vibepollo.',
    },
    on: 'nightjar',
    guide: 'nightjar/console/#home',
  },
  {
    id: 'collections',
    area: 'games',
    name: { en: 'Your collections come along', de: 'Deine Sammlungen kommen mit' },
    text: { en: 'Steam collections and Playnite categories become rows of their own.', de: 'Aus Steam-Sammlungen und Playnite-Kategorien werden eigene Reihen.' },
    on: 'nightjar',
    guide: 'nightjar/console/#view',
  },
  {
    id: 'per-game',
    area: 'games',
    name: { en: 'Settings for every game', de: 'Einstellungen für jedes Spiel' },
    text: {
      en: 'Bitrate, frame limit, display and controller: per game, per device, or for one game on one device.',
      de: 'Bitrate, Bildratenlimit, Display und Controller: pro Spiel, pro Gerät oder für ein Spiel auf einem Gerät.',
    },
    on: 'any',
    guide: 'configuration/#settings-for-one-app-or-device',
  },
  {
    id: 'game-files',
    area: 'games',
    name: { en: '4K on the TV, 1080p on the handheld', de: '4K am Fernseher, 1080p auf dem Handheld' },
    text: {
      en: 'Show Rubylight a game’s settings file, and it keeps one for each device and swaps them when you start.',
      de: 'Zeig Rubylight die Einstellungsdatei eines Spiels, und es behält für jedes Gerät eine eigene und tauscht sie beim Start aus.',
    },
    on: 'any',
    guide: 'configuration/#game-settings-per-device',
  },
  {
    id: 'driver-profiles',
    area: 'games',
    name: { en: 'A driver profile for each game', de: 'Ein Treiberprofil für jedes Spiel' },
    text: {
      en: 'Competitive, Smoothness or Quality: your Radeon or GeForce driver switches over when the game starts, and back when you stop.',
      de: 'Für den Wettkampf, für flüssige Bilder oder für mehr Qualität: Der Treiber deiner Radeon oder GeForce stellt sich um, wenn das Spiel startet, und danach zurück.',
    },
    on: 'any',
    guide: 'configuration/#radeon-settings-per-game',
    pc: 'windows',
  },
  {
    id: 'steam-accounts',
    area: 'games',
    name: { en: 'Everybody plays on their own Steam account', de: 'Jeder spielt mit seinem eigenen Steam-Konto' },
    text: {
      en: 'Choose an account for a device, and its Steam games start signed in with it. Afterwards, Steam goes back to yours.',
      de: 'Wähl für ein Gerät ein Konto, und seine Steam-Spiele starten damit. Danach meldet sich Steam wieder mit deinem an.',
    },
    on: 'any',
    guide: 'configuration/#steam-account-per-device',
    since: '8.1',
  },
  {
    id: 'curtain',
    area: 'games',
    name: { en: 'The cover instead of the desktop', de: 'Das Cover statt des Desktops' },
    text: {
      en: 'While a game starts, you see its art instead of store windows and splash screens.',
      de: 'Während ein Spiel startet, siehst du sein Cover statt Store- und Ladefenstern.',
    },
    on: 'nightjar',
    guide: 'configuration/#launch-curtain',
  },
  {
    id: 'choose-cover',
    area: 'games',
    name: { en: 'The cover you like best', de: 'Das Cover, das dir am besten gefällt' },
    text: {
      en: 'Give any game another picture: one of the many on SteamGridDB, with your own free key, or one of your own photos.',
      de: 'Gib jedem Spiel ein anderes Bild: eins der vielen von SteamGridDB, mit deinem eigenen kostenlosen Schlüssel, oder eins deiner Fotos.',
    },
    on: [...both, 'ios'],
    guide: 'nightjar/console/#artwork-and-game-info',
    since: '8.1',
  },
  {
    id: 'shortcuts',
    area: 'games',
    name: { en: 'Straight from the home screen', de: 'Direkt vom Startbildschirm' },
    text: {
      en: 'Put a game on your phone’s home screen, on the Windows desktop, in the Linux app menu or on an NFC tag.',
      de: 'Leg ein Spiel auf den Startbildschirm deines Handys, den Windows-Desktop, ins Linux-Menü oder auf einen NFC-Tag.',
    },
    on: ['android', 'ios', 'windows', 'linux'],
    guide: 'nightjar/launchers/#links-to-a-game',
  },
  {
    id: 'device-search',
    area: 'games',
    name: { en: 'Your games in your device’s own search', de: 'Deine Spiele in der Suche deines Geräts' },
    text: {
      en: 'Android TV’s own search and Spotlight on the iPhone find the games on your PC, and one press opens them in Nightjar.',
      de: 'Die Suche von Android TV und Spotlight auf dem iPhone finden die Spiele auf deinem PC und öffnen sie direkt in Nightjar.',
    },
    on: mobile,
    guide: 'nightjar/settings/#app',
    since: '8.1',
  },
  {
    id: 'front-ends',
    area: 'games',
    name: { en: 'Play from the launcher you already use', de: 'Spielen aus dem Launcher, den du schon nutzt' },
    text: {
      en: 'Games start from ES-DE, Daijisho, Pegasus and Beacon, and from the Steam Deck’s Quick Access menu.',
      de: 'Spiele starten aus ES-DE, Daijisho, Pegasus und Beacon und aus dem Schnellzugriff des Steam Decks.',
    },
    on: ['android', 'windows', 'linux'],
    guide: 'nightjar/launchers/',
  },
  {
    id: 'decky',
    area: 'games',
    name: { en: 'PC games in your Deck’s library', de: 'PC-Spiele in der Bibliothek deines Decks' },
    text: {
      en: 'Nightjar’s Decky plugin puts PC games into your Steam library with their artwork, and shows live numbers while you play.',
      de: 'Nightjars Decky-Plugin legt PC-Spiele mit Bild in deine Steam-Bibliothek und zeigt dir beim Spielen live die Messwerte.',
    },
    on: ['linux'],
    guide: 'nightjar/steam-deck/#decky-loader-plugin',
    since: '8.1',
  },
  {
    // client/docs/FRONTENDS.md, "Without a desktop (Linux)"
    id: 'streaming-box',
    area: 'games',
    name: { en: 'A mini PC as your streaming box', de: 'Ein Mini-PC als Streaming-Box' },
    text: {
      en: 'Nightjar fills the TV without any desktop around it: a small Linux computer starts straight into your games, in HDR and with VRR.',
      de: 'Nightjar füllt den Fernseher ganz ohne Desktop drumherum: Ein kleiner Linux-Rechner startet direkt in deine Spiele, mit HDR und VRR.',
    },
    on: ['linux'],
    guide: 'nightjar/launchers/#without-a-desktop-linux',
  },
  {
    id: 'game-updates',
    area: 'games',
    name: { en: 'See updates before you press Play', de: 'Updates sehen, bevor du startest' },
    text: {
      en: 'Nightjar shows when a Steam game still has an update to download, how large it is and how far it has come.',
      de: 'Nightjar zeigt, wenn ein Steam-Spiel noch ein Update laden muss, wie groß es ist und wie weit es schon ist.',
    },
    on: 'nightjar',
    guide: 'native-api/#updates-of-games-libraryupdates',
    since: '8.1',
  },
  {
    id: 'hub-sync',
    area: 'games',
    name: { en: 'The same on all your devices', de: 'Auf allen Geräten gleich' },
    text: {
      en: 'Covers and play times come from your PC, so every device shows the same library, even while the PC sleeps.',
      de: 'Cover und Spielzeiten kommen von deinem PC: Jedes Gerät zeigt dieselbe Bibliothek, auch wenn der PC schläft.',
    },
    on: 'nightjar',
    guide: 'nightjar/console/#home',
  },

  /* ---- While you play ---- */
  {
    id: 'quick-start',
    area: 'playing',
    name: { en: 'Half a second from Play to picture', de: 'Eine halbe Sekunde bis zum ersten Bild' },
    text: {
      en: 'On our handheld over Wi-Fi, the first picture of a running game arrived 0.53 seconds after pressing “Play”.',
      de: 'Auf unserem Handheld im WLAN war das erste Bild eines laufenden Spiels 0,53 Sekunden nach „Spielen“ da.',
    },
    on: 'nightjar',
    guide: 'everyday-use/#start-leave-and-end-a-game',
    since: '8.1',
  },
  {
    id: 'continue-here',
    area: 'playing',
    name: { en: 'Continue here', de: 'Hier fortsetzen' },
    text: {
      en: 'Press it on another device, and the game moves over. On the PC it keeps running the whole time.',
      de: 'Drück das auf einem anderen Gerät, und das Spiel zieht um. Auf dem PC läuft es die ganze Zeit weiter.',
    },
    on: 'nightjar',
    guide: 'play-together/#your-own-devices',
  },
  {
    id: 'any-browser',
    area: 'playing',
    name: { en: 'Play in any browser', de: 'In jedem Browser spielen' },
    text: {
      en: 'Open your PC’s address on a borrowed laptop, a Samsung TV or an Xbox, let it in at the PC, and play.',
      de: 'Öffne die Adresse deines PCs auf einem geliehenen Laptop, einem Samsung-Fernseher oder einer Xbox, lass das Gerät am PC herein und spiel.',
    },
    on: ['browser'],
    guide: 'webrtc/#play-in-a-tv-browser',
  },
  {
    id: 'control-center',
    area: 'playing',
    name: { en: 'The Control Center', de: 'Das Kontrollzentrum' },
    text: {
      en: 'Picture, sound, clips, guests and power, right over the running game. The same eight sections on every device.',
      de: 'Bild, Ton, Clips, Gäste und Ein/Aus, direkt über dem laufenden Spiel. Überall dieselben acht Bereiche.',
    },
    on: 'nightjar',
    guide: 'nightjar/controls/#the-control-center',
  },
  {
    id: 'clips',
    area: 'playing',
    name: { en: 'Keep what just happened', de: 'Festhalten, was gerade passiert ist' },
    text: {
      en: 'Save up to the last two minutes as a clip, or record as long as you like. Fetch it to your phone to watch and share it.',
      de: 'Speichere die letzten Momente als Clip, bis zu zwei Minuten lang, oder nimm auf, solange du willst. Zum Ansehen und Teilen holst du ihn dir aufs Handy.',
    },
    on: 'nightjar',
    guide: 'configuration/#stream-dvr-and-clips',
  },
  {
    id: 'suspend',
    area: 'playing',
    name: { en: 'Stop a game where it stands', de: 'Ein Spiel mittendrin anhalten' },
    text: {
      en: 'Pause a single-player game in the middle of a fight, and continue later, on this device or another.',
      de: 'Pausiere ein Einzelspieler-Spiel mitten im Kampf, und spiel später weiter, auf diesem oder einem anderen Gerät.',
    },
    on: 'nightjar',
    guide: 'configuration/#quick-suspend',
  },
  {
    id: 'couch-menu',
    area: 'playing',
    name: { en: 'A menu over the game, even in Moonlight', de: 'Ein Menü über dem Spiel, sogar in Moonlight' },
    text: {
      en: 'Hold L3 + R3, and Rubylight draws its menu into the picture: night mode, clips, presets, quit.',
      de: 'Halte L3 und R3 gedrückt, und Rubylight zeichnet sein Menü ins Bild: Nachtmodus, Clips, Vorgaben, Beenden.',
    },
    on: 'apps',
    guide: 'configuration/#couch-menu',
  },
  {
    id: 'stream-doctor',
    area: 'playing',
    name: { en: 'One press to a smoother stream', de: 'Ein Knopfdruck, und es läuft flüssiger' },
    text: {
      en: 'Nightjar finds what held the picture up, shows you the number behind it and offers the right fix. You can undo it at any time.',
      de: 'Nightjar findet heraus, was das Bild aufgehalten hat, zeigt dir die Zahl dahinter und bietet die passende Lösung an. Zurücknehmen kannst du sie jederzeit.',
    },
    on: 'nightjar',
    guide: 'nightjar/stream-health/',
  },
  {
    id: 'stream-tips',
    area: 'playing',
    name: { en: 'Tips from your own streams', de: 'Tipps aus deinen eigenen Streams' },
    text: {
      en: 'After a few evenings, Nightjar suggests a setting that runs better on your device, and checks whether it helped.',
      de: 'Nach ein paar Abenden schlägt Nightjar eine Einstellung vor, die auf deinem Gerät besser läuft, und prüft, ob sie geholfen hat.',
    },
    on: 'nightjar',
    guide: 'nightjar/stream-health/#stream-tips',
    since: '8.1',
  },
  {
    id: 'live-changes',
    area: 'playing',
    name: { en: 'Change it while you play', de: 'Ändern, während du spielst' },
    text: {
      en: 'Resolution, frame rate and bitrate change without a new connection, by hand or automatically.',
      de: 'Auflösung, Bildrate und Bitrate änderst du ohne neue Verbindung, oder sie passen sich von selbst an.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/recovery-and-quality/#choosing-automatic-quality',
  },
  {
    id: 'more-frames',
    area: 'playing',
    name: { en: 'More frames than the game draws', de: 'Mehr Bilder, als das Spiel zeichnet' },
    text: {
      en: 'Lossless Scaling on your PC fills in the frames between. Switch it on in Nightjar while you play, and the PC remembers it for each game.',
      de: 'Lossless Scaling auf deinem PC ergänzt die Bilder dazwischen. Schalte es beim Spielen in Nightjar ein, und der PC merkt es sich für jedes Spiel.',
    },
    on: 'any',
    guide: 'picture-and-smoothness/#smooth-motion',
    pc: 'windows',
    since: '8.1',
  },
  {
    id: 'nvidia-limit',
    area: 'playing',
    name: { en: 'The right frame limit on NVIDIA', de: 'Das passende Bildlimit für NVIDIA' },
    text: {
      en: 'Rubylight sets the limit in your NVIDIA driver to the stream’s frame rate and puts yours back afterwards. No extra program to install.',
      de: 'Rubylight stellt das Limit in deinem NVIDIA-Treiber auf die Bildrate des Streams und danach wieder auf deins. Ganz ohne Zusatzprogramm.',
    },
    on: 'any',
    guide: 'configuration/#the-nvidia-drivers-limit',
    pc: 'windows',
    since: '8.1',
  },
  {
    id: 'driver-live',
    area: 'playing',
    name: { en: 'The graphics driver, from the couch', de: 'Der Grafiktreiber vom Sofa aus' },
    text: {
      en: 'Switch Anti-Lag, Radeon Chill or NVIDIA’s Low Latency Mode while you play. When you are done, the PC puts everything back.',
      de: 'Stell Anti-Lag, Radeon Chill oder NVIDIAs Low Latency Mode um, während du spielst. Danach stellt der PC alles wieder zurück.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'configuration/#radeon-settings-with-restore',
    pc: 'windows',
  },
  {
    id: 'overlay',
    area: 'playing',
    name: { en: 'Live numbers over the game', de: 'Live-Werte über dem Spiel' },
    text: {
      en: 'Frame rate, delay, temperatures and battery, in small print and in the corner you like. Make it larger whenever you want.',
      de: 'Bildrate, Verzögerung, Temperaturen und Akku, klein und in der Ecke, die dir passt. Größer geht es jederzeit.',
    },
    on: [...both, 'ios'],
    guide: 'nightjar/video-and-latency/#performance-overlay',
  },
  {
    id: 'switch-monitors',
    area: 'playing',
    name: { en: 'Jump between monitors', de: 'Zwischen Monitoren springen' },
    text: {
      en: 'With the PC’s monitors left on, Ctrl + Alt + Shift + F1 to F12 jumps from one to the next, without a break.',
      de: 'Bleiben die Monitore am PC an, springst du mit Strg + Alt + Umschalt + F1 bis F12 von einem zum anderen, ohne Unterbrechung.',
    },
    on: 'apps',
    guide: 'configuration/#keyboard-touch-pen-and-cursor',
  },
  {
    id: 'power',
    area: 'playing',
    name: { en: 'The PC’s power button on the couch', de: 'Der Einschaltknopf auf dem Sofa' },
    text: {
      en: 'Wake the PC, restart it or put it to sleep, all from your device.',
      de: 'Weck den PC, starte ihn neu oder schick ihn schlafen, alles von deinem Gerät aus.',
    },
    on: 'nightjar',
    guide: 'nightjar/console/#the-pcs-power-and-host-updates',
  },
  {
    id: 'small-window',
    area: 'playing',
    name: { en: 'In a corner while you chat', de: 'In der Ecke, während du chattest' },
    text: {
      en: 'The game shrinks into a small window on your phone while you answer a message.',
      de: 'Das Spiel schrumpft auf dem Handy in ein kleines Fenster, und du beantwortest zwischendurch eine Nachricht.',
    },
    on: ['android'],
    guide: 'nightjar/settings/#other-streaming-settings',
  },

  /* ---- Together ---- */
  {
    id: 'background-game',
    area: 'together',
    name: { en: 'They play, and the PC stays yours', de: 'Andere spielen, und der PC bleibt deiner' },
    text: {
      en: 'A game from your PC runs in the background for the tablet in the next room, with its own picture, sound and controller. Your screen, your sound and your programs stay with you.',
      de: 'Ein Spiel deines PCs läuft im Hintergrund für das Tablet nebenan, mit eigenem Bild, Ton und Controller. Dein Bildschirm, dein Ton und deine Programme bleiben bei dir.',
    },
    on: 'nightjar',
    guide: 'play-together/#background-streaming',
    pc: 'editions',
    since: '8.1',
  },
  {
    id: 'invite',
    area: 'together',
    name: { en: 'Bring a friend in with a link', de: 'Hol einen Freund per Link dazu' },
    text: {
      en: 'They open it in Nightjar, you let them in, and you are both in the game. They see that game, not your library. No PIN, and nothing to set up on the router.',
      de: 'Er öffnet ihn in Nightjar, du lässt ihn rein, und ihr seid beide im Spiel. Er sieht dieses Spiel, nicht deine Bibliothek. Ohne PIN und ohne etwas am Router einzustellen.',
    },
    on: [...both, 'ios'],
    guide: 'multiclient/#invite-a-friend-over-the-internet',
  },
  {
    id: 'browser-guests',
    area: 'together',
    name: { en: 'Friends without an app', de: 'Freunde ganz ohne App' },
    text: {
      en: 'Up to four join in their browser, to watch or to play with controller, keyboard and mouse.',
      de: 'Bis zu vier sind im Browser dabei, zum Zusehen oder zum Mitspielen mit Controller, Tastatur und Maus.',
    },
    on: ['browser'],
    guide: 'browser-guests/',
  },
  {
    id: 'join',
    area: 'together',
    name: { en: 'Join from the next room', de: 'Aus dem Nebenzimmer mitspielen' },
    text: {
      en: 'A second device enters the running game with one press, with the same picture and its own controller.',
      de: 'Ein zweites Gerät steigt per Knopfdruck ins laufende Spiel ein, mit demselben Bild und eigenem Controller.',
    },
    on: 'apps',
    guide: 'multiclient/#joining',
  },
  {
    id: 'split-screen',
    area: 'together',
    name: { en: 'Split screen, unsplit', de: 'Geteilter Bildschirm, ungeteilt' },
    text: {
      en: 'With Nucleus Co-op, up to four players each get a whole picture, their own sound and their own controller.',
      de: 'Mit Nucleus Co-op bekommen bis zu vier Spieler je ein ganzes Bild, eigenen Ton und einen eigenen Controller.',
    },
    on: 'any',
    guide: 'nucleus-coop/',
    pc: 'windows',
  },
  {
    id: 'two-pcs',
    area: 'together',
    name: { en: 'Two PCs, one screen', de: 'Zwei PCs, ein Bildschirm' },
    text: {
      en: 'A friend’s PC joins yours, and you play side by side: each with your own game, your own controllers and your own sound.',
      de: 'Der PC eines Freundes kommt dazu, und ihr spielt nebeneinander: jeder sein eigenes Spiel, mit eigenen Controllern und eigenem Ton.',
    },
    on: both,
    guide: 'play-together/#split-screen-with-two-pcs',
    since: '8.1',
  },
  {
    id: 'guest-rights',
    area: 'together',
    name: { en: 'You decide what guests may do', de: 'Du bestimmst, was Gäste dürfen' },
    text: {
      en: 'Watch, join in, or use keyboard and mouse as well: you hand it out and take it back while you play.',
      de: 'Zusehen, mitspielen oder auch Tastatur und Maus: Du gibst es weiter und nimmst es zurück, während du spielst.',
    },
    on: 'nightjar',
    guide: 'multiclient/#what-a-guest-may-do',
  },

  /* ---- Away from home ---- */
  {
    id: 'internet',
    area: 'away',
    name: { en: 'Straight to your PC from anywhere', de: 'Von überall direkt zu deinem PC' },
    text: {
      en: '“Play over the internet” finds a direct, encrypted way to your PC, without a VPN and without an open port.',
      de: '„Über das Internet spielen“ findet einen direkten, verschlüsselten Weg zu deinem PC, ohne VPN und ohne offenen Port.',
    },
    on: 'nightjar',
    guide: 'internet-play/',
  },
  {
    id: 'reconnect',
    area: 'away',
    name: { en: 'Back in the game automatically', de: 'Von allein zurück im Spiel' },
    text: {
      en: 'After a tunnel or a dead spot, Nightjar brings you back on its own, and the PC holds the game and its screen ready for you.',
      de: 'Nach einem Tunnel oder Funkloch bringt Nightjar dich von allein zurück, und der PC hält das Spiel und seinen Bildschirm für dich bereit.',
    },
    on: 'nightjar',
    guide: 'nightjar/recovery-and-quality/#recovering-a-connection',
    since: '8.1',
  },
  {
    id: 'card-hangs',
    area: 'away',
    name: { en: 'The game stumbles, the stream goes on', de: 'Das Spiel stolpert, der Stream geht weiter' },
    text: {
      en: 'When a game hangs the graphics card, Rubylight gives the card time to recover, and the picture usually comes back on its own.',
      de: 'Bringt ein Spiel die Grafikkarte zum Hängen, lässt Rubylight ihr Zeit, sich zu fangen, und das Bild kommt meist von allein zurück.',
    },
    on: 'any',
    guide: 'troubleshooting/#the-pcs-graphics-driver-stopped-responding',
    since: '8.1',
  },
  {
    id: 'roaming',
    area: 'away',
    name: { en: 'From Wi-Fi to mobile data', de: 'Vom WLAN ins Mobilfunknetz' },
    text: { en: 'Choose “Any network”, walk out the door, and the stream comes along.', de: 'Wähl „Jedes Netzwerk“, geh aus dem Haus, und der Stream geht mit.' },
    on: [...both, 'ios'],
    guide: 'nightjar/recovery-and-quality/#when-the-network-changes',
  },
  {
    id: 'spare-packets',
    area: 'away',
    name: { en: 'Lost packets, replaced on the spot', de: 'Verlorene Pakete, sofort ersetzt' },
    text: {
      en: 'Spare packets travel along and fill the gaps, before you notice any.',
      de: 'Ersatzpakete reisen mit und füllen die Lücken, bevor du etwas davon merkst.',
    },
    on: 'apps',
    guide: 'configuration/#error-correction-chosen-by-the-device',
  },
  {
    id: 'adaptive-bitrate',
    area: 'away',
    name: { en: 'A picture that fits the connection', de: 'Ein Bild, das zur Leitung passt' },
    text: {
      en: 'The bitrate follows your connection all the time, so you see the best picture that fits through it.',
      de: 'Die Bitrate folgt deiner Leitung die ganze Zeit, und du siehst immer das beste Bild, das hindurchpasst.',
    },
    on: 'any',
    guide: 'configuration/#lower-bitrate-when-the-link-cannot-carry-it',
  },
  {
    id: 'bridge',
    area: 'away',
    name: { en: 'The motion goes on', de: 'Die Bewegung geht weiter' },
    text: {
      en: 'Turn on “Smooth over lost frames”, and the picture keeps moving with the game’s camera while the network catches its breath.',
      de: 'Schalte „Verlorene Bilder überbrücken“ ein, und das Bild bewegt sich mit der Kamera des Spiels weiter, während das Netz Luft holt.',
    },
    on: [...both, 'ios', 'appletv'],
    guide: 'nightjar/video-and-latency/#smooth-over-lost-frames',
  },
  {
    id: 'wake-from-away',
    area: 'away',
    name: { en: 'Wake the PC from afar', de: 'Den PC aus der Ferne wecken' },
    text: {
      en: 'A small computer that is always on at home wakes your gaming PC when you ask it to.',
      de: 'Ein kleiner Rechner, der zu Hause immer läuft, weckt deinen Spiele-PC, wenn du es willst.',
    },
    on: [...both, 'ios'],
    guide: 'internet-play/#away-wake-relay',
  },
  {
    id: 'network-profiles',
    area: 'away',
    name: { en: 'A profile for every network', de: 'Ein Profil für jedes Netz' },
    text: {
      en: 'Nightjar picks the right one for home Wi-Fi, other Wi-Fi and mobile data, and a bitrate cap stretches your data plan.',
      de: 'Nightjar wählt von selbst das passende für WLAN zu Hause, anderes WLAN und Mobilfunk, und eine Obergrenze für die Bitrate schont dein Datenvolumen.',
    },
    on: ['android', 'windows', 'linux'],
    guide: 'nightjar/settings/#named-profiles-and-game-settings',
  },

  /* ---- More than games ---- */
  {
    id: 'workstation',
    area: 'work',
    name: { en: 'One PC, two people', de: 'Ein PC, zwei Leute' },
    text: {
      en: 'Somebody plays at the PC while you work on it from your laptop, on your own Windows desktop.',
      de: 'Jemand spielt am PC, während du vom Laptop aus darauf arbeitest, in einem eigenen Windows-Desktop.',
    },
    on: [...both, 'browser'],
    guide: 'workstation-mode/',
    pc: 'editions',
  },
  {
    id: 'linux-work',
    area: 'work',
    name: { en: 'A private desktop on your Linux PC', de: 'Ein privater Desktop auf deinem Linux-PC' },
    text: {
      en: 'Somebody uses the PC while you work on it from your laptop, on a desktop with its own apps, keyboard, mouse, clipboard and sound. Leave, and your apps keep running.',
      de: 'Jemand benutzt den PC, und du arbeitest vom Laptop aus auf einem Desktop mit eigenen Apps, eigener Tastatur, Maus, Zwischenablage und eigenem Ton. Gehst du, laufen deine Apps weiter.',
    },
    on: both,
    guide: 'linux/#work',
    pc: 'linux',
    since: '8.1',
  },
  {
    id: 'work-resolution',
    area: 'work',
    name: { en: 'Work at up to 4K and 120 fps', de: 'Arbeiten mit bis zu 4K und 120 fps' },
    text: {
      en: 'On Windows and Linux, Work starts at 1080p and 60 fps. Choose a size or let Work match your screen when the windows fit. Slower PCs may send fewer pictures.',
      de: 'Unter Windows und Linux startet Work mit 1080p und 60 fps. Wähle die Größe selbst oder lass Work sie an den Bildschirm anpassen, wenn alles passt. Langsamere PCs senden weniger Bilder.',
    },
    on: both,
    guide: 'workstation-mode/',
    since: '8.1',
  },
  {
    id: 'app-windows',
    area: 'work',
    name: { en: 'Single programs, as windows', de: 'Einzelne Programme als Fenster' },
    text: {
      en: 'Open the PC’s editor or terminal beside your laptop’s own windows. They move smoothly and stay where you put them. Or use the whole desktop.',
      de: 'Öffne Editor oder Terminal des PCs neben den Fenstern deines Laptops. Sie laufen flüssig und bleiben, wo du sie hinlegst. Oder nimm den ganzen Desktop.',
    },
    on: both,
    guide: 'workstation-mode/#manage-access-and-sessions',
  },
  {
    id: 'one-window',
    area: 'work',
    name: { en: 'Just the window, not the whole screen', de: 'Nur das Fenster, nicht der ganze Bildschirm' },
    text: {
      en: 'Stream the window of a single program. Rubylight follows it from monitor to monitor, and mouse and touch land where they should.',
      de: 'Übertrage das Fenster eines einzelnen Programms. Rubylight folgt ihm von Monitor zu Monitor, und Maus und Finger treffen genau.',
    },
    on: 'any',
    guide: 'configuration/#the-apps-window-in-place-of-a-display',
  },
  {
    id: 'come-back',
    area: 'work',
    name: { en: 'Close the laptop, continue later', de: 'Laptop zu, später weiter' },
    text: {
      en: 'Your programs stay open on the PC, and you pick them up again from this device or another.',
      de: 'Deine Programme bleiben auf dem PC offen, und du machst auf diesem oder einem anderen Gerät weiter.',
    },
    on: [...both, 'browser'],
    guide: 'workstation-mode/#move-between-devices',
  },
  {
    id: 'extra-monitor',
    area: 'work',
    name: { en: 'Your tablet as an extra monitor', de: 'Dein Tablet als zusätzlicher Monitor' },
    text: {
      en: 'Put it beside the PC, and Windows 11 gets one more screen for the chat, the map or a guide. It stays where you arranged it.',
      de: 'Stell es neben den PC, und Windows 11 hat einen Bildschirm mehr für den Chat, die Karte oder einen Guide. Er bleibt, wo du ihn angeordnet hast.',
    },
    on: 'apps',
    guide: 'nightjar/controls/#display-arrangement-and-administration',
  },
  {
    id: 'clipboard',
    area: 'work',
    name: { en: 'Copy here, paste there', de: 'Hier kopieren, dort einfügen' },
    text: { en: 'Text and images go both ways between your PC and your device.', de: 'Text und Bilder gehen in beide Richtungen, zwischen deinem PC und deinem Gerät.' },
    on: [...both, 'ios'],
    guide: 'nightjar/sharing/#clipboard',
  },
  {
    id: 'files',
    area: 'work',
    name: { en: 'Files in both directions', de: 'Dateien in beide Richtungen' },
    text: {
      en: 'Send them from Android’s share menu, fetch them from the PC, or browse the folders you share.',
      de: 'Schick sie über das Teilen-Menü von Android, hol sie vom PC, oder blättere in den Ordnern, die du freigibst.',
    },
    on: [...both, 'ios'],
    guide: 'nightjar/sharing/#files',
  },
  {
    id: 'assistant',
    area: 'work',
    name: { en: 'An AI assistant at the PC', de: 'Ein KI-Assistent am PC' },
    text: {
      en: 'Claude, Codex or Cursor can see and use it once you approve. Move the mouse, and your hand wins.',
      de: 'Claude, Codex oder Cursor können ihn sehen und bedienen, sobald du zustimmst. Beweg die Maus, und deine Hand gewinnt.',
    },
    on: 'any',
    guide: 'mcp-computer-use/',
  },

  /* ---- In your hands ---- */
  {
    id: 'pairing',
    area: 'yours',
    name: { en: 'Paired in a moment', de: 'Im Handumdrehen gekoppelt' },
    text: {
      en: 'Scan a code with Nightjar, or type in the four digits your device shows. A paired phone can let the TV in.',
      de: 'Scann einen Code mit Nightjar, oder tippe die vier Ziffern ein, die dein Gerät zeigt. Ein gekoppeltes Handy kann den Fernseher hereinlassen.',
    },
    on: 'any',
    guide: 'getting-started/#pair-a-device-and-start-desktop',
  },
  {
    id: 'settings-page',
    area: 'yours',
    name: { en: 'Set it up from your phone', de: 'Vom Handy aus eingerichtet' },
    text: {
      en: 'Rubylight’s settings open in the browser, now in 15 languages, with a search that finds everything.',
      de: 'Die Einstellungen von Rubylight öffnen sich im Browser, jetzt in 15 Sprachen, auch auf Deutsch, mit einer Suche, die alles findet.',
    },
    on: 'any',
    guide: 'everyday-use/#the-console',
    since: '8.1',
  },
  {
    id: 'take-over',
    area: 'yours',
    name: { en: 'Bring everything with you', de: 'Bring alles mit' },
    text: {
      en: 'Coming from Sunshine, Apollo or Vibepollo? Your settings, games and paired devices come along.',
      de: 'Du kommst von Sunshine, Apollo oder Vibepollo? Einstellungen, Spiele und gekoppelte Geräte kommen mit.',
    },
    on: 'any',
    guide: 'getting-started/#coming-from-another-host',
    pc: 'windows',
  },
  {
    id: 'from-moonlight',
    area: 'yours',
    name: { en: 'From Moonlight without pairing again', de: 'Von Moonlight ohne neues Koppeln' },
    text: { en: 'Nightjar on a computer brings over the PCs you paired there.', de: 'Nightjar am Computer übernimmt die PCs, die du dort gekoppelt hast.' },
    on: computers,
    guide: 'nightjar/pairing/#from-moonlight',
    since: '8.1',
  },
  {
    id: 'device-rights',
    area: 'yours',
    name: { en: 'Each device may do what you allow', de: 'Jedes Gerät darf, was du erlaubst' },
    text: {
      en: 'The kids’ tablet plays, the TV starts games, and your laptop does everything.',
      de: 'Das Tablet der Kinder spielt, der Fernseher startet Spiele, und dein Laptop darf alles.',
    },
    on: 'any',
    guide: 'everyday-use/#devices-and-permissions',
  },
  {
    id: 'lock-after',
    area: 'yours',
    name: { en: 'Locked when you leave', de: 'Abgeschlossen, wenn du gehst' },
    text: {
      en: 'Let the PC lock itself once the last device is gone. Next time, you sign in right from the couch.',
      de: 'Auf Wunsch sperrt sich der PC, sobald das letzte Gerät weg ist. Beim nächsten Mal meldest du dich einfach vom Sofa aus an.',
    },
    on: 'any',
    guide: 'configuration/#lock-pc-after-streaming',
  },
  {
    id: 'privacy-curtain',
    area: 'yours',
    name: { en: 'Nobody at the PC sees what you do', de: 'Am PC liest niemand mit' },
    text: {
      en: 'A black screen or a picture of your choice covers the PC’s monitors, while your stream goes on underneath.',
      de: 'Ein schwarzes Bild oder eins deiner Wahl verdeckt die Monitore am PC, und dein Stream läuft darunter weiter.',
    },
    on: 'any',
    guide: 'configuration/#this-pc',
  },
  {
    id: 'sleep-after',
    area: 'yours',
    name: { en: 'The PC goes to sleep on its own', de: 'Der PC geht von selbst schlafen' },
    text: {
      en: 'Set a time, and it drifts off when nobody has played or used it for that long. Your device wakes it up again.',
      de: 'Stell eine Zeit ein, und er schläft ein, wenn so lange niemand gespielt oder davor gesessen hat. Dein Gerät weckt ihn wieder auf.',
    },
    on: 'any',
    guide: 'configuration/#sleep-pc-and-sleep-after-idle',
  },
  {
    id: 'stream-details',
    area: 'yours',
    name: { en: 'See what the stream is doing', de: 'Sehen, was der Stream macht' },
    text: {
      en: 'Charts for delay, bitrate and every step on the PC, live, and your streams of the last 90 days.',
      de: 'Kurven für Verzögerung, Bitrate und jeden Schritt auf dem PC, live, dazu deine Streams der letzten 90 Tage.',
    },
    on: 'any',
    guide: 'everyday-use/#check-a-live-stream',
  },
  {
    id: 'card-check',
    area: 'yours',
    name: { en: 'Know what your card can do', de: 'Wissen, was deine Karte kann' },
    text: {
      en: 'The graphics card check tries H.264, HEVC and AV1 up to 4K in about a minute and shows how fast your card is with each.',
      de: 'Der Grafikkartentest probiert H.264, HEVC und AV1 bis 4K in etwa einer Minute aus und zeigt, wie schnell deine Karte damit ist.',
    },
    on: 'any',
    guide: 'troubleshooting/#logs-and-a-useful-report',
    since: '8.1',
  },
  {
    id: 'ai-troubleshooting',
    area: 'yours',
    name: { en: 'Let your own AI tune the stream', de: 'Lass deine eigene KI den Stream einstellen' },
    text: {
      en: 'Your assistant reads the measurements and suggests a setting. You press Apply.',
      de: 'Dein Assistent liest die Messwerte und schlägt eine Einstellung vor. Auf „Anwenden“ drückst du.',
    },
    on: 'any',
    guide: 'ai-troubleshooting/',
    since: '8.1',
  },
  {
    id: 'updates',
    area: 'yours',
    name: { en: 'Updates when it suits you', de: 'Updates, wann es dir passt' },
    text: {
      en: 'Rubylight checks each one, waits until nobody plays, and keeps the version you have until the new one runs.',
      de: 'Rubylight prüft jedes, wartet, bis niemand spielt, und behält deine Version, bis die neue läuft.',
    },
    on: 'any',
    guide: 'configuration/#updates',
  },
  {
    id: 'backup',
    area: 'yours',
    name: { en: 'Everything in one file', de: 'Alles in einer Datei' },
    text: {
      en: 'Save settings, library and covers, and your paired devices too if you like, and bring it all back on a new PC.',
      de: 'Sichere Einstellungen, Bibliothek und Cover, auf Wunsch samt deinen gekoppelten Geräten, und hol alles auf einem neuen PC zurück.',
    },
    on: 'any',
    guide: 'configuration/#settings-backup-and-restore',
  },
  {
    id: 'new-device',
    area: 'yours',
    name: { en: 'A new device, set up like the old one', de: 'Das neue Gerät, eingerichtet wie das alte' },
    text: {
      en: 'Nightjar’s settings and profiles fit into one file, locked with your password.',
      de: 'Nightjars Einstellungen und Profile passen in eine Datei, geschützt mit deinem Passwort.',
    },
    on: both,
    guide: 'nightjar/settings/#app-1',
  },
  {
    id: 'pin-lock',
    area: 'yours',
    name: { en: 'A lock for small hands', de: 'Eine Sperre für kleine Hände' },
    text: { en: 'A PIN protects the whole app or every stream.', de: 'Eine PIN schützt die ganze App oder jeden Stream.' },
    on: [...both, 'ios'],
    guide: 'nightjar/settings/#app',
  },
  {
    id: 'commands',
    area: 'yours',
    name: { en: 'Your own commands', de: 'Deine eigenen Befehle' },
    text: {
      en: 'Put your PC’s scripts and programs into the menu over the game, or run them when a device connects.',
      de: 'Leg Skripte und Programme deines PCs ins Menü über dem Spiel, oder starte sie, wenn sich ein Gerät verbindet.',
    },
    on: 'any',
    guide: 'configuration/#stream-menu-commands',
  },
  {
    id: 'webhooks',
    area: 'yours',
    name: { en: 'For your smart home', de: 'Für dein Smarthome' },
    text: {
      en: 'Signed webhooks and an HTTP API tell it when a game starts, so the living room can go dark.',
      de: 'Signierte Webhooks und eine HTTP-API sagen ihm, wann ein Spiel startet, und im Wohnzimmer wird es dunkel.',
    },
    on: 'any',
    guide: 'webhooks/',
  },
  {
    id: 'easy-to-read',
    area: 'yours',
    name: { en: 'Easy to read for everybody', de: 'Gut lesbar für alle' },
    text: {
      en: 'Larger text, high contrast, less motion and screen readers, by day, by night and in OLED black.',
      de: 'Größere Schrift, hoher Kontrast, weniger Bewegung und Screenreader, bei Tag, bei Nacht und in OLED-Schwarz.',
    },
    on: [...both, 'ios'],
    guide: 'nightjar/console/#accessibility-on-android',
  },
  {
    id: 'no-account',
    area: 'yours',
    name: { en: 'Free, open source, no sign-up', de: 'Kostenlos, quelloffen, ohne Registrierung' },
    text: {
      en: 'No ads, no tracking, and no server of ours between you and your games.',
      de: 'Keine Werbung, kein Tracking und kein Server von uns zwischen dir und deinen Spielen.',
    },
    on: 'any',
    guide: 'privacy/',
  },
]

const byId = new Map(features.map((feature) => [feature.id, feature]))

/** The feature with this id. A page that names one that doesn't exist stops the build. */
export function feature(id: string): Feature {
  const found = byId.get(id)
  if (!found) throw new Error(`There is no feature “${id}” in data/features.ts`)
  return found
}
