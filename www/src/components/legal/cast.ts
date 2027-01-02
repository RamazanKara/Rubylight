/** Who made what: the cast of the credits page in both languages. It sums up NOTICE, rust/THIRD_PARTY.md and
 *  client/docs/index.md ("License and credits"), which stay the full record. A new port gets its line there first. */

import type { Lang } from '@/i18n/routes.ts'

/** The same in both languages, or one text for each. */
export type Text = string | Record<Lang, string>

/** One name with its work. The address is the work's, or the person's when there is no work to name. */
type Line = readonly [who: Text, address: string, work?: Text]

interface Credit {
  role: Text
  by: readonly Line[]
  note?: Text
}

export interface Group {
  id: string
  title: Text
  /** What this group is, when its title alone doesn't say it. */
  line?: Text
  credits: readonly Credit[]
}

export const read = (text: Text, lang: Lang) => (typeof text === 'string' ? text : text[lang])

const github = (path: string) => `https://github.com/${path}`
const and = (name: string): Text => ({ en: `${name} and contributors`, de: `${name} und Mitwirkende` })

export const cast: readonly Group[] = [
  {
    id: 'guests',
    title: { en: 'Guest stars', de: 'Gastrollen' },
    line: { en: 'Their code is in Rubylight and Nightjar. The names lead to their pages on GitHub.', de: 'Ihr Code steckt in Rubylight und Nightjar. Die Namen führen zu ihren Seiten bei GitHub.' },
    credits: [
      { role: { en: 'Mac host', de: 'Mac-Host' }, by: [['Karan Misra', github('kidoman')]] },
      { role: { en: 'Linux host', de: 'Linux-Host' }, by: [['Joar Fogler', github('JorreFog')], ['ouryuk', github('ouryuk')]] },
      { role: { en: 'Steam Controller input and reconnects', de: 'Eingaben und Wiederverbindung beim Steam Controller' }, by: [['Jonathan LoBue', github('jlobue10')]] },
      { role: { en: 'Browsing games on TV and navigating by touch', de: 'Spiele auf dem Fernseher durchsuchen und per Touch navigieren' }, by: [['freender', github('freender')]] },
      { role: { en: 'Physical display modes and scroll speed in Nightjar', de: 'Anzeigemodi physischer Monitore und Scrollgeschwindigkeit in Nightjar' }, by: [['Randy Kim', github('rhkim1292')]] },
      { role: { en: 'Game list limits by source and device', de: 'Spiellisten nach Quelle und Gerät begrenzen' }, by: [['Don', github('donny110')]] },
      { role: { en: 'DualSense USB haptics on Android TV', de: 'DualSense-Haptik über USB auf Android TV' }, by: [['mightymietz', github('mightymietz')]] },
      { role: { en: 'Bluetooth controller vibration where Android offers none', de: 'Vibration für Bluetooth-Controller, wo Android keine anbietet' }, by: [['Skakrolik', github('Skakrolik')]] },
      { role: { en: 'Right Joy-Con button mapping', de: 'Tastenbelegung des rechten Joy-Con' }, by: [['eve-ai-dev', github('Heeervas')]] },
      { role: { en: 'Android game shortcuts and launcher favourites', de: 'Spielverknüpfungen und Launcher-Favoriten auf Android' }, by: [['Arshad', github('nisegami')]] },
      { role: { en: 'Right-click with the Magic Remote', de: 'Rechtsklick mit der Magic Remote' }, by: [['Schllek', github('Schllek')]] },
      { role: { en: 'Direct NDL submission, 5.1 Opus passthrough, video pacing and display phase lock on LG TVs', de: 'Direkte NDL-Übergabe, 5.1-Opus-Passthrough, Videosteuerung und Bildsynchronisation auf LG-Fernsehern' }, by: [['Kamil Postrożny', github('KamilPostrozny')]] },
      { role: { en: 'Siri, Shortcuts, HDR white level and Control Center buttons on iPhone and iPad', de: 'Siri, Kurzbefehle, HDR-Weißpegel und Tasten im Kontrollzentrum auf iPhone und iPad' }, by: [['JustAnotherPU', github('JustAnotherPU')]] },
      { role: { en: 'Controller layouts by PC and game, Top Shelf prototype, remote mouse controls and decoder details', de: 'Controller-Belegung je PC und Spiel, Top-Shelf-Prototyp, Maus per Fernbedienung und Decoder-Anzeige' }, by: [['NickMagic25', github('NickMagic25')]] },
      { role: { en: 'Nightjar on Apple TV', de: 'Nightjar auf dem Apple TV' }, by: [['Wan Arif', github('zerofltexx')]] },
      { role: { en: '120 Hz on Apple TV', de: '120 Hz auf dem Apple TV' }, by: [['Slowie', github('dwojc6')]] },
      { role: { en: 'iPhone Duo and folding screens', de: 'iPhone Duo und faltbare Displays' }, by: [['Cliwen21', github('cliwen21')]] },
      { role: { en: 'Checking the Apple versions', de: 'Prüfung der Apple-Versionen' }, by: [['Karan Misra', github('kidoman')]] },
      { role: { en: 'Nightjar on LG TVs', de: 'Nightjar auf LG-Fernsehern' }, by: [['NanashiGIT', github('NanashiGIT')]] },
      { role: { en: 'LG TVs, from the package to the quit button', de: 'LG-Fernseher, vom Paket bis zum Beenden' }, by: [['harleybong', github('harleybong')]] },
      { role: { en: 'HEVC straight to the screen on the Raspberry Pi 5', de: 'HEVC direkt auf den Bildschirm am Raspberry Pi 5' }, by: [['ouryuk', github('ouryuk')]] },
      { role: { en: 'Signing in to Windows from the sofa', de: 'Bei Windows anmelden, vom Sofa aus' }, by: [['sparky3387', github('sparky3387')]] },
      { role: { en: 'USB devices and quick updates on the Mac', de: 'USB-Geräte und schnelle Updates auf dem Mac' }, by: [['jtsorlinis', github('jtsorlinis')]] },
      { role: { en: 'Steady text on a quiet PyroWave desktop', de: 'Ruhiger Text auf dem Desktop mit PyroWave' }, by: [['JackRushante', github('JackRushante')]] },
      { role: { en: 'This website, told to machines', de: 'Diese Website, für Maschinen erzählt' }, by: [['stemyk8-ops', github('stemyk8-ops')]] },
      { role: { en: 'Sharded Steam app cache lookup', de: 'Aufgeteilter Steam-App-Cache' }, by: [['AymanYac', github('AymanYac')]] },
      {
        role: { en: 'And also', de: 'Und außerdem' },
        by: ['justin-delano', 'umbertomarotta', 'griff12', 'kobimx', 'fpanizza1', 'MarcAlmirallBertran', 'chakib-belgaid', 'madesho', 'Sapd', 'karsyboy', 'bclarke123', 'JordanBourgault', 'n8jadams', 'jevonlipsey', 'buldezir', 'mayankvijay123', 'morka842', 'johonathan', 'hood', 'lennybakkalian'].map((name) => [name, github(name)] as const),
      },
    ],
  },
  {
    id: 'picture',
    title: { en: 'Picture', de: 'Bild' },
    credits: [
      { role: { en: 'The PC’s virtual display', de: 'Das virtuelle Display am PC' }, by: [['Enrico Bühler', github('punktfunk/punktfunk'), 'Punktfunk']] },
      { role: { en: 'Low delay on AMD cards, HDR10+, HDR Vivid', de: 'Wenig Verzögerung auf AMD-Karten, HDR10+, HDR Vivid' }, by: [[and('qiin2333'), github('AlkaidLab/foundation-sunshine'), 'Foundation Sunshine']] },
      { role: 'Dolby Vision', by: [['quietvoid', github('quietvoid/dovi_tool'), 'dovi_tool']] },
      {
        role: { en: 'A picture codec for fast networks', de: 'Ein Bildformat für schnelle Netzwerke' },
        by: [
          ['Themaister', github('Themaister/pyrowave'), 'PyroWave'],
          ['Themaister', github('Themaister/Granite'), 'Granite'],
        ],
      },
      { role: { en: 'PyroWave for Moonlight', de: 'PyroWave für Moonlight' }, by: [['joemossjr16', github('joemossjr16'), { en: 'Protocol and clients', de: 'Protokoll und Clients' }]] },
      {
        role: { en: 'Sharper pictures from fewer pixels', de: 'Schärfere Bilder aus weniger Pixeln' },
        by: [
          ['AMD', github('GPUOpen-Effects/FidelityFX-FSR'), 'FidelityFX Super Resolution 1'],
          ['Qualcomm', github('SnapdragonGameStudios/snapdragon-gsr'), 'Snapdragon Game Super Resolution 1'],
        ],
      },
      { role: { en: 'Steady pictures on Android', de: 'Ruhige Bilder auf Android' }, by: [['MoreOrLessSoftware', github('MoreOrLessSoftware/moonlight-android'), 'Moonlight X']] },
      {
        role: { en: 'Quick decoding on Android', de: 'Flottes Dekodieren auf Android' },
        by: [
          ['ClassicOldSong', github('ClassicOldSong/moonlight-android'), 'Artemis'],
          ['derflacco', github('derflacco/moonlight-android'), 'moonlight-noir'],
          ['Billy Laws', github('bylaws/libadrenotools'), 'libadrenotools'],
        ],
      },
      { role: { en: 'Variable refresh on computers', de: 'Variable Bildwiederholrate auf Computern' }, by: [['Nonary', github('Nonary/moonlight-qt'), 'moonlight-qt']] },
      {
        role: { en: 'Video where the right chip is missing', de: 'Video, wo der passende Chip fehlt' },
        by: [
          [{ en: 'VideoLAN, the dav1d authors and Internet Security Research Group', de: 'VideoLAN, die Autoren von dav1d und Internet Security Research Group' }, github('memorysafety/rav1d'), 'rav1d'],
          [{ en: 'struktur AG and Dirk Farin', de: 'struktur AG und Dirk Farin' }, github('strukturag/libde265'), 'libde265'],
          [{ en: 'Cisco and Ralf Biedert', de: 'Cisco und Ralf Biedert' }, github('ralfbiedert/openh264-rs'), 'OpenH264'],
        ],
      },
      {
        role: { en: 'Vulkan, also on a Mac', de: 'Vulkan, auch auf dem Mac' },
        by: [
          ['zeux', github('zeux/volk'), 'volk'],
          [{ en: 'LunarG and the Mesa contributors', de: 'LunarG und die Mitwirkenden von Mesa' }, 'https://docs.mesa3d.org/drivers/kosmickrisp.html', 'KosmicKrisp'],
          ['The Khronos Group', github('KhronosGroup/Vulkan-Loader'), { en: 'Vulkan loader and SPIRV-Tools', de: 'Vulkan-Loader und SPIRV-Tools' }],
        ],
      },
      { role: { en: 'Encoding on Intel graphics', de: 'Kodieren auf Intel-Grafik' }, by: [['Intel', github('intel/libvpl'), 'Video Processing Library']] },
    ],
  },
  {
    id: 'sound',
    title: { en: 'Sound', de: 'Ton' },
    credits: [
      { role: { en: 'Surround sound for headphones', de: 'Raumklang für Kopfhörer' }, by: [[{ en: 'The University of York’s AudioLab', de: 'Das AudioLab der University of York' }, 'https://zenodo.org/records/10886409', 'SADIE II']] },
      { role: { en: 'A microphone without echo', de: 'Ein Mikrofon ohne Echo' }, by: [[{ en: 'The WebRTC authors and dignifiedquire', de: 'Die Autoren von WebRTC und dignifiedquire' }, github('dignifiedquire/sonora'), 'sonora']] },
      { role: 'Dolby Digital', by: [[{ en: 'The FFmpeg developers', de: 'Die Entwickler von FFmpeg' }, 'https://ffmpeg.org/', 'FFmpeg']] },
      { role: { en: 'Vibration made from sound', de: 'Vibration aus dem Ton' }, by: [['AlkaidLab', github('AlkaidLab/moonlight-audio-haptics'), 'moonlight-audio-haptics']] },
    ],
  },
  {
    id: 'controllers',
    title: { en: 'Controllers', de: 'Controller' },
    credits: [
      { role: { en: 'The virtual controllers', de: 'Die virtuellen Controller' }, by: [['Chase Payne', github('Nonary/libvirtualgamepad'), 'libvirtualgamepad']] },
      {
        role: { en: 'The fine touch of a DualSense', de: 'Das feine Gefühl eines DualSense' },
        by: [
          [{ en: 'The HIDMaestro contributors', de: 'Die Mitwirkenden von HIDMaestro' }, github('hifihedgehog/HIDMaestro'), 'HIDMaestro'],
          ['mrFunkill', github('mrFunkill/decky-dualsense-wired'), 'decky-dualsense-wired'],
        ],
      },
      {
        role: { en: 'An Xbox controller that needs no focus', de: 'Ein Xbox-Controller, der keinen Fokus braucht' },
        by: [
          [{ en: 'The HIDMaestro contributors', de: 'Die Mitwirkenden von HIDMaestro' }, github('hifihedgehog/HIDMaestro'), 'HIDMaestro'],
          ['Enrico Bühler', github('punktfunk/punktfunk'), 'Punktfunk'],
          ['Benjamin Höglinger', github('nefarius/XInputHooker'), 'XInputHooker'],
          ['MiroKaku', github('MiroKaku/Musa.Veil'), 'Musa.Veil'],
        ],
      },
      { role: { en: 'The Steam Controller', de: 'Der Steam Controller' }, by: [['jlobue10', github('jlobue10')]] },
      { role: { en: 'The Steam Deck’s controls', de: 'Die Steuerung des Steam Deck' }, by: [['ShadowBlip', github('ShadowBlip/InputPlumber'), 'InputPlumber']] },
      {
        role: { en: 'The Switch 2 Pro Controller', de: 'Der Switch 2 Pro Controller' },
        by: [
          ['Alia5', github('Alia5/VIIPER'), 'VIIPER'],
          [and('Luiz Filipe Bandeira'), github('eqnx-emu/Solstice'), 'Solstice'],
          [and('Sam Lantinga'), github('libsdl-org/SDL'), 'SDL'],
        ],
      },
      { role: { en: 'Motion for emulators', de: 'Bewegung für Emulatoren' }, by: [[{ en: 'Jays2Kings, Ryochan7 and schmaldeo', de: 'Jays2Kings, Ryochan7 und schmaldeo' }, github('schmaldeo/DS4Windows'), 'DS4Windows']] },
      { role: { en: 'Aiming by tilting', de: 'Zielen durch Kippen' }, by: [['jvanderv42', github('jvanderv42/nightjar'), { en: 'A Nightjar of their own', de: 'Ein eigenes Nightjar' }]] },
      { role: { en: 'A mouse that knows when to let go', de: 'Eine Maus, die weiß, wann sie loslässt' }, by: [['jtsorlinis', github('Nonary/moonlight-qt/pull/30'), 'moonlight-qt']] },
      { role: { en: 'The virtual touchpad', de: 'Das virtuelle Touchpad' }, by: [['Bingxing Wang', github('imbushuo/mac-precision-touchpad'), 'mac-precision-touchpad']] },
      { role: { en: 'USB devices through the network', de: 'USB-Geräte durchs Netzwerk' }, by: [['Vadym Hrynchyshyn', github('vadimgrn/usbip-win2'), 'usbip-win2']] },
    ],
  },
  {
    id: 'connection',
    title: { en: 'Connection', de: 'Verbindung' },
    credits: [
      {
        role: { en: 'The line between PC and device', de: 'Die Leitung zwischen PC und Gerät' },
        by: [
          ['Lee Salzman', github('lsalzman/enet'), 'ENet'],
          ['jabuwu', github('jabuwu/rusty_enet'), 'rusty_enet'],
        ],
      },
      { role: { en: 'Pairing, encryption and mending gaps', de: 'Koppeln, Verschlüsseln, Lücken flicken' }, by: [['Enrico Bühler', github('punktfunk/punktfunk'), 'Punktfunk']] },
      { role: { en: 'One clipboard for both', de: 'Eine Zwischenablage für beide' }, by: [[and('qiin2333'), github('qiin2333/moonlight-vplus'), 'Moonlight V+']] },
      { role: { en: 'Many helpful things in the computer app', de: 'Viel Nützliches in der App für Computer' }, by: [[and('qiin2333'), github('qiin2333/moonlight-qt'), 'Moonlight V+ PC']] },
    ],
  },
  {
    id: 'together',
    title: { en: 'Side by side', de: 'Nebeneinander' },
    credits: [
      { role: { en: 'A second desktop in the background', de: 'Ein zweiter Desktop im Hintergrund' }, by: [[{ en: 'mattxslv and ocr1n', de: 'mattxslv und ocr1n' }, github('mattxslv/annex'), 'Annex']] },
      {
        role: { en: 'Several players, one PC', de: 'Mehrere Spieler, ein PC' },
        by: [
          ['SplitScreen.Me', github('SplitScreen-Me/splitscreenme-nucleus'), 'Nucleus Co-op'],
          ['Ilyaki', github('Ilyaki'), 'ProtoInput'],
        ],
        note: { en: 'You download both yourself. Rubylight neither bundles nor downloads them.', de: 'Beides lädst du selbst herunter. Rubylight liefert es nicht mit und holt es auch nicht.' },
      },
    ],
  },
  {
    id: 'props',
    title: { en: 'Props and lettering', de: 'Requisite und Schrift' },
    credits: [
      { role: { en: 'Covers', de: 'Cover' }, by: [['SteamGridDB', 'https://www.steamgriddb.com/']] },
      { role: { en: 'Game facts', de: 'Spielinfos' }, by: [['IGDB.com', 'https://www.igdb.com/']], note: { en: 'Both with your own keys.', de: 'Beides mit deinen eigenen Schlüsseln.' } },
      { role: { en: 'The search in the help pages', de: 'Die Suche in den Hilfeseiten' }, by: [['Pagefind', github('Pagefind/pagefind')]] },
      { role: { en: 'Every letter you are reading', de: 'Jeder Buchstabe, den du hier liest' }, by: [['The Figtree Project Authors', github('erikdkennedy/figtree'), 'Figtree']] },
    ],
  },
]
