/** The words of /download/ and /de/download/. <b> marks what stands on a screen. Version numbers never stand here: they
 *  come from data/releases.ts. Sources: docs/getting-started.md, client/README.md (Install), client/docs/webos.md,
 *  ios.md, tvos.md and steam-deck.md, client/protocol/desktop/README.md (Installing). */

import { links } from '../../data/links.ts'
import type { SceneName } from '../../data/scenes.ts'
import type { Lang } from '../../i18n/routes.ts'

/** The number that leads to the newest nightjar.apk in the app Downloader by AFTVnews. */
export const downloader = '3815143'
/** SHA-256 of the certificate that signs nightjar.apk (client/docs/building.md). */
export const fingerprint = '312ed322c7c29d1aec4fae4a3979ebcb557af44d821d7f4746c0968548eb630b'
/** The Linux host's installer, which nginx.conf passes on to packaging/linux/install.sh. */
export const linuxHost = 'curl -fsSL https://rubylight.de/install.sh | sh'
export const flatpak = 'flatpak install --user --from https://ramazankara.github.io/nightjar/flatpak/nightjar.flatpakref'
export const hostBrew = 'brew install --cask ramazankara/tap/rubylight'
export const homebrew = 'brew install --cask ramazankara/tap/nightjar'
export const deckyUrl = `${links.clientReleases}/latest/download/nightjar-decky.zip`
/** The plugin for the PC with the games (docs/linux-install.md, “Decky Loader plugin”). */
export const hostDeckyUrl = `${links.hostReleases}/latest/download/rubylight-decky.zip`
/** What Homebrew Channel wants, for TVs from 2020 and for those from 2018 and 2019. */
export const lgList = 'https://ramazankara.github.io/nightjar/webos/repo.json'

/** What stands on the slip for one kind of device. `phone` and `getPhone` are for a narrow screen. */
export interface HereText {
  title: string
  phone?: string
  get: string
  getPhone?: string
  /** A line below the button. */
  line?: string
  steps: { title: string; text: string }[]
  /** Another way, and the link to it. */
  more?: string
  link?: string
}
export type HereKind = 'android' | 'iphone' | 'mac' | 'windows' | 'linux' | 'deck' | 'tv' | 'lg' | 'samsung' | 'any'

const en = {
  title: 'Downloads for Rubylight and Nightjar',
  description: 'All downloads for streaming PC games with Rubylight and Nightjar: Windows, Android, Fire TV, Google TV, LG TV, Linux, Steam Deck, Mac and iPhone.',
  heading: 'Which device is it for?',
  lead: 'Rubylight goes on the PC or Mac with your games, Nightjar on the device you play on. Every file here is free.',

  pc: {
    title: 'On the PC or Mac with your games',
    get: 'Rubylight for Windows',
    steps: 'Every step with pictures',
    elsewhere: 'Open this address on that PC:',
    linux: 'Copy this line into a terminal, and Rubylight opens in your browser.',
    more: 'More about it',
    arm: 'Open this address there, on a PC with an Intel or AMD processor:',
  },
  play: {
    title: 'On the device you play on',
    choose: 'Choose a device',
    text: 'Phone, TV, handheld or computer: Nightjar has a file for each.',
    windows: 'Want to play on this PC?',
    windowsGet: 'Nightjar for Windows',
    /** The heading for each kind of device, a word about the file, and the link to all there is for it on this page. */
    on: {
      android: { title: 'On this device', text: 'Open the file and allow the installation.', more: 'More about it, and Google Play' },
      iphone: { title: 'On your iPhone or iPad', more: 'Nightjar as a file' },
      mac: { title: 'On this Mac', text: 'The first time, macOS asks for your OK.', more: 'How to open it' },
      windows: { title: 'On this PC', text: 'You play on this PC, your games are on another one.' },
      linux: { title: 'On this computer', more: 'All files for Linux' },
      deck: { title: 'On this Steam Deck', text: 'Paste the line into Konsole, in Desktop Mode.', more: 'More about it' },
      tv: { title: 'On this TV', text: 'Get the free Downloader app by AFTVnews and enter this code:', more: 'How to install it' },
      lg: { title: 'On this TV', more: 'The addresses and files' },
      samsung: { title: 'On this TV' },
    } as Partial<Record<HereKind, { title: string; text?: string; more?: string }>>,
  },

  /** The way to play on the device this is read on (here.ts), the same on /nightjar/, /pc/ and /download/. */
  here: {
    then: 'Then',
    coming: 'It’s on its way. Then:',
    all: 'All devices',
    on: {
      android: {
        title: 'Play on this device',
        phone: 'Play on this phone',
        get: 'Get Nightjar on this device',
        getPhone: 'Get Nightjar on this phone',
        steps: [
          { title: 'Open the file', text: 'Your browser shows <b>nightjar.apk</b> as soon as it’s there.' },
          { title: 'Say yes once', text: 'Android asks whether your browser may install apps. Allow it and tap <b>Install</b>.' },
          { title: 'Pair your PC', text: 'Nightjar finds it on your home network. Type the PIN at the PC, or scan the code Rubylight shows there.' },
        ],
        more: 'Prefer Google Play? You pay once, and updates install automatically.',
        link: 'Nightjar on Google Play',
      },
      iphone: {
        title: 'Play on this iPhone',
        get: 'Get Moonlight from the App Store',
        getPhone: 'Moonlight in the App Store',
        line: 'Free, and it works with Rubylight right away.',
        steps: [
          { title: 'Allow Local Network', text: 'Moonlight asks at the first start, and your PC shows up on its own.' },
          { title: 'Tap your PC', text: 'Moonlight shows a PIN.' },
          { title: 'Type the PIN at the PC', text: 'It goes on Rubylight’s settings page, under <b>Devices</b>. Choose <b>Approve</b> and play.' },
        ],
        more: 'Prefer Nightjar? AltStore, SideStore and Sideloadly install it from a file.',
        link: 'Nightjar as a file',
      },
      mac: {
        title: 'Play on this Mac',
        get: 'Get Nightjar for this Mac',
        steps: [
          { title: 'Drag Nightjar to Applications', text: 'Open the file, and both are right there.' },
          { title: 'Say yes once', text: 'The first time, macOS asks for your OK: choose <b>Open Anyway</b> under <b>System Settings → Privacy & Security</b>.' },
          { title: 'Pair your PC', text: 'Nightjar finds it on your home network and shows a PIN. Type it at the PC.' },
        ],
        more: 'Homebrew can install it, too.',
        link: 'The line for it',
      },
      windows: {
        title: 'Play on this PC',
        get: 'Get Nightjar for Windows',
        steps: [
          { title: 'Open the file', text: 'It installs without administrator rights.' },
          { title: 'Pair the PC or Mac with your games', text: 'Nightjar finds it on your home network and shows a PIN. Type it there.' },
          { title: 'Choose a game', text: 'They’re all there, with their covers.' },
        ],
        more: 'Is this the PC with your games?',
        link: 'Then get Rubylight',
      },
      linux: {
        title: 'Play on this computer',
        get: 'Get Nightjar for Linux',
        line: 'A Flatpak for Intel, AMD and ARM. Its updates arrive together with those of your other apps.',
        steps: [
          { title: 'Paste the line in a terminal', text: 'The first time, a part of it comes from Flathub.' },
          { title: 'Open Nightjar', text: 'It’s among your other apps.' },
          { title: 'Pair your PC', text: 'Nightjar finds it on your home network and shows a PIN. Type it at the PC.' },
        ],
        more: 'Prefer a package or an AppImage?',
        link: 'All files for Linux',
      },
      deck: {
        title: 'Play on this Steam Deck',
        get: 'Get Nightjar for Steam Deck',
        line: 'Updates arrive in Discover, together with those of your other apps.',
        steps: [
          { title: 'Switch to Desktop Mode', text: 'Steam button, <b>Power</b>, <b>Switch to Desktop</b>.' },
          { title: 'Paste the line into Konsole', text: 'It installs Nightjar as a Flatpak.' },
          { title: 'Add Nightjar to Steam', text: 'As a Non-Steam game, it’s in your library in Game Mode, too.' },
        ],
        more: 'Every step, and the panel for the Quick Access menu:',
        link: 'Nightjar on Steam Deck',
      },
      tv: {
        title: 'Play on this TV',
        get: 'Get Nightjar on this TV',
        line: 'This code leads the Downloader app to the newest Nightjar.',
        steps: [
          { title: 'Get the Downloader app', text: 'It’s by AFTVnews, free in the TV’s own store.' },
          { title: 'Enter the code', text: 'Allow Downloader to install apps when the TV asks.' },
          { title: 'Pair your PC', text: 'Nightjar finds it on your home network and shows a PIN. Type it at the PC.' },
        ],
        more: 'With the names of all menus:',
        link: 'Every step',
      },
      lg: {
        title: 'Play on this TV',
        get: 'Nightjar for LG TVs',
        line: 'For TVs from 2018 or later.',
        steps: [
          { title: 'Turn on Developer Mode', text: 'Install <b>Developer Mode</b> from the LG Content Store and turn on <b>Dev Mode Status</b> and <b>Key Server</b>.' },
          { title: 'Send Nightjar over from a computer', text: 'webOS Dev Manager puts the .ipk on the TV, under <b>Apps → Install</b>.' },
          { title: 'Pair your PC', text: 'Nightjar finds it on your home network and shows a PIN. Type it at the PC.' },
        ],
      },
      samsung: {
        title: 'Play on this TV',
        get: 'Play in the TV’s browser',
        line: 'With Rubylight, your games run right in the TV’s own browser.',
        steps: [
          { title: 'Turn it on at the PC', text: 'In Rubylight, it’s <b>Advanced → Stream in the browser</b>.' },
          { title: 'Open the address on the TV', text: 'The page with every step has it ready for you.' },
          { title: 'Choose a game', text: 'With the remote. Then play with a controller.' },
        ],
      },
      any: {
        title: 'Play on the screen you like',
        get: 'Choose your device',
        line: 'Phones, tablets, handhelds, TVs and computers.',
        steps: [
          { title: 'Get Nightjar', text: 'There’s one for every device.' },
          { title: 'Pair your PC', text: 'Nightjar finds it on your home network and shows a PIN. Type it at the PC.' },
          { title: 'Choose a game', text: 'They’re all there, with their covers.' },
        ],
      },
    } as Record<HereKind, HereText>,
  },

  shelf: {
    label: 'All devices',
    names: {
      rubylight: 'PC or Mac',
      android: 'Android',
      tv: 'Fire TV, Google TV',
      lg: 'LG TV',
      windows: 'Windows',
      linux: 'Steam Deck, Linux',
      mac: 'Mac',
      iphone: 'iPhone, iPad',
    },
  },

  /** What follows the download, as three rooms with the real thing in them (data/scenes.ts). `to` is its step on /pc/. */
  next: {
    title: 'From here, it’s three steps.',
    rooms: [
      { scene: 'start-install', to: 'setup', name: 'Install Rubylight', text: 'Open the file. The defaults fit.' },
      { scene: 'start-scan', to: 'pair', name: 'Scan the code', text: 'On a TV or computer, a PIN does it.' },
      { scene: 'games', to: 'play', name: 'Choose a game', text: 'They’re all there, with their covers.' },
    ] as { scene: SceneName; to: string; name: string; text: string }[],
  },

  labels: {
    version: 'Version',
    last: 'the last one with this file',
    install: 'Install',
    first: 'First start',
    updates: 'Updates',
    easy: 'Easiest',
    x64: 'Intel, AMD',
    arm: 'ARM',
    steps: 'Step by step',
  },

  rubylight: {
    lead: 'For the PC or Mac with your games.',
    needs: 'Windows 10 and 11, with Radeon, GeForce or Intel graphics',
    works: 'Find your card',
    get: 'Rubylight for Windows',
    install: 'Open the file and let setup do the rest.',
    updates: 'A new version comes out every week, and Rubylight tells you about it. When it’s installed is up to you: <b>Settings → This PC → Updates</b>. For experienced players, <b>Beta releases</b> there offers new builds in between.',
    others: 'Updates, portable version and NVIDIA components',
    portable: {
      title: 'Portable version',
      text: 'Unpack the whole ZIP and open <b>Start Rubylight.exe</b>: it runs without an installation and streams your monitor. If Sunshine, Apollo or Vibepollo is running, close it first. Virtual displays and controllers come with the setup.',
    },
    nvidia: {
      title: 'NVIDIA components',
      text: 'For RTX HDR and RTX Video. Rubylight also fetches them for you, under <b>Settings → Picture → Integrations → NVIDIA components → Download</b>.',
    },
    mac: {
      needs: 'Apple silicon and macOS 13 or later',
      guide: 'Stream from a Mac',
      credit: 'built Rubylight for Mac.',
      get: 'Rubylight for Mac',
      rest: 'First start and updates',
      install: 'Open the disk image, drag Rubylight to <b>Applications</b> and open it there. Or use Homebrew.',
      first: 'If macOS stops Rubylight on first launch, click <b>Done</b>. For a download you trust, go to <b>System Settings → Privacy & Security</b> and click <b>Open Anyway</b>. Rubylight then opens in your browser, which warns once, because the page comes from your own Mac: in Safari, choose <b>Show Details</b>, then <b>visit this website</b>.',
      updates: 'Choose <b>Check for updates</b> in the menu bar or run <code>brew upgrade --cask --greedy rubylight</code>.',
    },
    linux: {
      needs: 'Ubuntu, Debian, Fedora, openSUSE, Arch, SteamOS and their relatives, with Radeon, GeForce or Intel graphics',
      guide: 'Step by step',
      install: 'Copy this line into a terminal, on SteamOS in Desktop Mode. It finds the package for your Linux and opens Rubylight in your browser.',
      updates: 'As on Windows: in <b>Settings → This PC → Updates</b> or from Nightjar. The same line works again, too.',
      decky: 'Updates, and Rubylight in the Quick Access menu',
      deckyText:
        'In Decky, turn on <b>Developer mode</b>, choose <b>Install Plugin from URL</b> and enter this address. In Game Mode, open <b>Decky → Rubylight</b> and sign in as on Rubylight’s settings page. There you start and stop Rubylight, pair devices and see who is playing.',
    },
  },

  nightjar: { lead: 'For the device you play on. It works with Sunshine, Apollo and Vibepollo, too.' },

  android: {
    name: 'Android',
    needs: 'Phones, tablets and handhelds with Android 7.1 or newer',
    get: 'Download nightjar.apk',
    rest: 'Updates and Google Play',
    install: 'Open the file on your device and allow the installation. It’s one file for all devices.',
    updates: 'Nightjar tells you about a new version and asks before it installs it. For Obtainium, use this address:',
    play: 'Prefer Google Play? You pay once there, and the store installs and updates Nightjar for you.',
    playLink: 'Nightjar on Google Play',
  },
  tv: {
    name: 'Fire TV and Google TV',
    needs: 'TVs, sticks and boxes with Android TV or Google TV on Android 7.1 or newer, or a Fire TV with Fire OS 6 or newer',
    rest: 'Fire TV, Google Play and updates',
    install: 'On the TV, get the free <b>Downloader</b> app by AFTVnews, allow it to install apps, and enter this code:',
    same: 'It leads to the same nightjar.apk that phones use.',
    vega: 'Nightjar runs on Fire OS 6 and newer. <b>Settings → My Fire TV → About</b> shows you yours.',
    play: 'Many TVs also have Nightjar on Google Play. You pay once there, and updates install automatically.',
    updates: 'Nightjar tells you about a new version and asks before it installs it.',
  },
  lg: {
    name: 'LG TV',
    needs: 'TVs from 2018 or later, with webOS 4 or newer',
    rest: 'Homebrew Channel and updates',
    channel: 'Is it on your TV already? Open <b>Settings → Repositories</b> there, add this address and install Nightjar from the list.',
    file: { title: 'For every LG TV from 2018 on', text: 'webOS 4 or newer' },
    install:
      'Install the .ipk from a computer, with LG’s Developer Mode and webOS Dev Manager. Every 50 hours, one click on <b>Renew session</b> there keeps the mode going.',
    updates: 'With Dev Manager, you install the new file like the first one. Homebrew Channel lists each new version.',
  },
  windows: {
    name: 'Windows',
    needs: 'Windows 10 or 11, for a PC, laptop or handheld you play on',
    get: 'Nightjar for Windows',
    install: 'Run the file. It installs without administrator rights.',
    updates: '<b>Update now</b> in Nightjar fetches a new version, checks it and installs it.',
    others: 'Updates, ARM processors, or without installation',
    setup: { title: 'Installer', text: 'With an entry in the Start menu, and <b>Update now</b>.' },
    zip: { title: 'ZIP', text: 'Unpack it and start <b>nightjar.exe</b>. For a new version, Nightjar links to the download.' },
  },
  linux: {
    name: 'Steam Deck and Linux',
    needs: 'Intel, AMD or ARM, for example with SteamOS, Ubuntu 22.04, Debian 12, Fedora 36 or newer',
    install: 'The Flatpak is one line in a terminal. The first time, a part of it comes from Flathub:',
    deck: 'On the Steam Deck, do this in Desktop Mode. Then add Nightjar to Steam as a Non-Steam game.',
    updates: 'The Flatpak updates together with your other apps, for example in Discover.',
    others: 'Updates, and the files as .deb, .rpm, AppImage or .tar.gz',
    deb: { title: '.deb', text: 'Debian 12, Ubuntu 22.04 and newer. Nightjar links to new versions.' },
    rpm: { title: '.rpm', text: 'Fedora 36 and newer. Nightjar links to new versions.' },
    appimage: { title: 'AppImage', text: 'Make it executable and start it. It updates itself with <b>Update now</b>.' },
    tar: { title: '.tar.gz', text: 'Unpack it and start <b>./nightjar</b>.' },
    flatpak: { title: '.flatpak', text: 'The Flatpak as a single file. The line above also brings the updates.' },
    arch: 'On Arch Linux and CachyOS, a volunteer looks after <b>nightjar-desktop-bin</b> in the AUR.',
    decky: 'Games in the Quick Access menu, with Decky Loader',
    deckyText: 'In Decky, turn on <b>Developer mode</b>, choose <b>Install Plugin from URL</b> and enter this address. The same address also brings new versions.',
  },
  mac: {
    name: 'Mac',
    needs: 'macOS 13 or newer, with an Apple or Intel processor',
    get: 'Nightjar for Mac',
    rest: 'First start and updates',
    install: 'Open the file and drag Nightjar to <b>Applications</b>. Or let Homebrew do it:',
    first:
      'The first time, macOS asks for your OK. Close its window with <b>Done</b>, open <b>System Settings → Privacy & Security</b> and choose <b>Open Anyway</b>. On macOS 13 and 14, Control-click Nightjar and choose <b>Open</b>.',
    updates: '<b>Update now</b> in Nightjar, or <code>brew upgrade --cask nightjar</code>',
  },
  iphone: {
    name: 'iPhone and iPad',
    needs: 'iOS or iPadOS 16 or newer',
    easy: 'Free, and it works with Rubylight right away.',
    self: 'Install Nightjar with AltStore, SideStore, Sideloadly or Xcode. When it starts, allow <b>Local Network</b>, and it finds your PC.',
    get: 'Nightjar as an .ipa',
    rest: 'Nightjar as a file',
    updates: 'Nightjar tells you about a new version. You install it like the first one.',
  },
  appletv: {
    name: 'Apple TV',
    needs: 'Apple TV 4K with tvOS 17 or newer',
    easy: 'Free, and it works with Rubylight right away.',
    self: 'Pair the Apple TV with your computer over the network. Then install Nightjar with Sideloadly, for example.',
    get: 'Nightjar as an .ipa',
    rest: 'Nightjar as a file',
    updates: 'Nightjar tells you about a new version. You install it like the first one.',
  },
  samsung: { name: 'Samsung TV', text: 'With Rubylight, you play in the TV’s own browser. You turn that on once, at the PC.', link: 'How that works' },

  check: {
    title: 'Check your download',
    lead: 'The files are on GitHub, and your browser gets them from there. Here’s how to make sure yours is the original.',
    windows: 'The name in Windows',
    windowsText:
      'Right-click the setup file of Rubylight or Nightjar and choose <b>Properties → Digital Signatures</b>. The name there is <b>Open Source Developer Ramazan Kara</b>.',
    sum: 'The checksum',
    sumText: 'Open a terminal in the folder with the file and paste the line for your system. The result is the one beside the file’s name in our list.',
    list: 'List for',
    android: 'The certificate of nightjar.apk',
    androidText: 'If you check apps by the certificate they are signed with, this is ours (SHA-256):',
    stores: 'The right places',
    storesText: 'You get the original here, on GitHub and, for Nightjar, on Google Play.',
  },
  source: {
    title: 'The source code',
    lead: 'Both are free software under the GNU GPL, version 3. This is the code these versions were made from.',
    apple: 'for Mac, iPhone and iPad',
    licence: 'Read the license',
    older: 'Older versions',
    news: 'What’s new',
  },
}

type DownloadText = typeof en

const de: DownloadText = {
  title: 'Downloads für Rubylight und Nightjar',
  description: 'Alle Downloads, um PC-Spiele mit Rubylight und Nightjar zu streamen: Windows, Android, Fire TV, Google TV, LG-TV, Linux, Steam Deck, Mac und iPhone.',
  heading: 'Für welches Gerät?',
  lead: 'Rubylight kommt auf den PC oder Mac mit deinen Spielen, Nightjar auf das Gerät, auf dem du spielst. Alle Dateien hier sind kostenlos.',

  pc: {
    title: 'Auf den PC oder Mac mit deinen Spielen',
    get: 'Rubylight für Windows',
    steps: 'Jeder Schritt mit Bildern',
    elsewhere: 'Öffne auf diesem PC die Adresse:',
    linux: 'Kopier diese Zeile in ein Terminal, und Rubylight öffnet sich im Browser.',
    more: 'Mehr dazu',
    arm: 'Öffne die Adresse dort, auf einem PC mit einem Prozessor von Intel oder AMD:',
  },
  play: {
    title: 'Auf das Gerät, auf dem du spielst',
    choose: 'Gerät aussuchen',
    text: 'Handy, Fernseher, Handheld oder Computer: Nightjar hat für jedes eine Datei.',
    windows: 'Du willst an diesem PC spielen?',
    windowsGet: 'Nightjar für Windows',
    on: {
      android: { title: 'Auf dieses Gerät', text: 'Öffne die Datei und erlaube die Installation.', more: 'Mehr dazu, auch zu Google Play' },
      iphone: { title: 'Auf dein iPhone oder iPad', more: 'Nightjar als Datei' },
      mac: { title: 'Auf diesen Mac', text: 'Beim ersten Start fragt macOS einmal nach.', more: 'So öffnest du es' },
      windows: { title: 'Auf diesen PC', text: 'Du spielst an diesem PC, deine Spiele sind auf einem anderen.' },
      linux: { title: 'Auf diesen Computer', more: 'Alle Dateien für Linux' },
      deck: { title: 'Auf dieses Steam Deck', text: 'Füge die Zeile im Desktopmodus in Konsole ein.', more: 'Mehr dazu' },
      tv: { title: 'Auf diesen Fernseher', text: 'Hol dir die kostenlose App Downloader von AFTVnews und gib diesen Code ein:', more: 'So installierst du es' },
      lg: { title: 'Auf diesen Fernseher', more: 'Die Adressen und Dateien' },
      samsung: { title: 'Auf diesem Fernseher' },
    },
  },

  here: {
    then: 'Danach',
    coming: 'Kommt schon. Danach:',
    all: 'Alle Geräte',
    on: {
      android: {
        title: 'Spiel auf diesem Gerät',
        phone: 'Spiel auf diesem Handy',
        get: 'Nightjar auf dieses Gerät laden',
        getPhone: 'Nightjar auf dieses Handy laden',
        steps: [
          { title: 'Öffne die Datei', text: 'Dein Browser zeigt <b>nightjar.apk</b> an, sobald sie da ist.' },
          { title: 'Sag einmal Ja', text: 'Android fragt, ob dein Browser Apps installieren darf. Erlaube es und tippe auf <b>Installieren</b>.' },
          { title: 'Kopple deinen PC', text: 'Nightjar findet ihn in deinem Heimnetz. Gib die PIN am PC ein oder scanne den Code, den Rubylight dort zeigt.' },
        ],
        more: 'Lieber über Google Play? Du zahlst einmal, und Updates kommen von allein.',
        link: 'Nightjar bei Google Play',
      },
      iphone: {
        title: 'Spiel auf diesem iPhone',
        get: 'Moonlight aus dem App Store holen',
        getPhone: 'Moonlight im App Store',
        line: 'Kostenlos und sofort startklar mit Rubylight.',
        steps: [
          { title: 'Erlaube „Lokales Netzwerk“', text: 'Moonlight fragt beim ersten Start danach, und dein PC taucht von selbst auf.' },
          { title: 'Tippe auf deinen PC', text: 'Moonlight zeigt eine PIN.' },
          { title: 'Gib die PIN am PC ein', text: 'Sie kommt auf die Einstellungsseite von Rubylight, unter <b>Geräte</b>. Klick auf <b>Zulassen</b> und spiel los.' },
        ],
        more: 'Lieber Nightjar? AltStore, SideStore und Sideloadly installieren es aus einer Datei.',
        link: 'Nightjar als Datei',
      },
      mac: {
        title: 'Spiel auf diesem Mac',
        get: 'Nightjar für diesen Mac laden',
        steps: [
          { title: 'Zieh Nightjar in „Programme“', text: 'Öffne die Datei, und beides liegt vor dir.' },
          {
            title: 'Sag einmal Ja',
            text: 'Beim ersten Start fragt macOS nach: Wähl unter <b>Systemeinstellungen → Datenschutz & Sicherheit</b> die Taste <b>Dennoch öffnen</b>.',
          },
          { title: 'Kopple deinen PC', text: 'Nightjar findet ihn in deinem Heimnetz und zeigt eine PIN. Gib sie am PC ein.' },
        ],
        more: 'Homebrew kann es auch installieren.',
        link: 'Die Zeile dafür',
      },
      windows: {
        title: 'Spiel auf diesem PC',
        get: 'Nightjar für Windows laden',
        steps: [
          { title: 'Öffne die Datei', text: 'Es geht ohne Administratorrechte.' },
          { title: 'Kopple den PC oder Mac mit deinen Spielen', text: 'Nightjar findet ihn in deinem Heimnetz und zeigt eine PIN. Gib sie dort ein.' },
          { title: 'Wähl ein Spiel', text: 'Sie sind alle da, mit ihren Covern.' },
        ],
        more: 'Deine Spiele sind auf diesem PC?',
        link: 'Dann hol dir Rubylight',
      },
      linux: {
        title: 'Spiel auf diesem Computer',
        get: 'Nightjar für Linux holen',
        line: 'Ein Flatpak für Intel, AMD und ARM. Updates kommen zusammen mit denen deiner anderen Apps.',
        steps: [
          { title: 'Füge die Zeile in ein Terminal ein', text: 'Beim ersten Mal kommt ein Teil davon von Flathub.' },
          { title: 'Öffne Nightjar', text: 'Es steht bei deinen anderen Apps.' },
          { title: 'Kopple deinen PC', text: 'Nightjar findet ihn in deinem Heimnetz und zeigt eine PIN. Gib sie am PC ein.' },
        ],
        more: 'Lieber als Paket oder AppImage?',
        link: 'Alle Dateien für Linux',
      },
      deck: {
        title: 'Spiel auf diesem Steam Deck',
        get: 'Nightjar für Steam Deck holen',
        line: 'Updates kommen in Discover, zusammen mit denen deiner anderen Apps.',
        steps: [
          { title: 'Wechsle in den Desktopmodus', text: 'Steam-Taste, <b>Ein/Aus</b>, <b>Zum Desktop wechseln</b>.' },
          { title: 'Füge die Zeile in Konsole ein', text: 'Sie installiert Nightjar als Flatpak.' },
          { title: 'Füge Nightjar zu Steam hinzu', text: 'Als Steam-fremdes Spiel steht es auch im Spielmodus in deiner Bibliothek.' },
        ],
        more: 'Jeder Schritt und die Erweiterung für den Schnellzugriff:',
        link: 'Nightjar auf dem Steam Deck',
      },
      tv: {
        title: 'Spiel auf diesem Fernseher',
        get: 'Nightjar auf diesen Fernseher holen',
        line: 'Dieser Code führt die App Downloader zum neuesten Nightjar.',
        steps: [
          { title: 'Hol dir die App Downloader', text: 'Sie ist von AFTVnews und kostenlos im Store des Fernsehers.' },
          { title: 'Gib den Code ein', text: 'Erlaube Downloader, Apps zu installieren, wenn der Fernseher fragt.' },
          { title: 'Kopple deinen PC', text: 'Nightjar findet ihn in deinem Heimnetz und zeigt eine PIN. Gib sie am PC ein.' },
        ],
        more: 'Mit den Namen aller Menüs:',
        link: 'Jeder Schritt',
      },
      lg: {
        title: 'Spiel auf diesem Fernseher',
        get: 'Nightjar für LG-Fernseher',
        line: 'Für Fernseher ab 2018.',
        steps: [
          {
            title: 'Schalte den Entwicklermodus ein',
            text: 'Installiere <b>Developer Mode</b> aus dem LG Content Store und schalte <b>Dev Mode Status</b> und <b>Key Server</b> ein.',
          },
          { title: 'Schick Nightjar vom Computer herüber', text: 'webOS Dev Manager bringt die .ipk auf den Fernseher, unter <b>Apps → Install</b>.' },
          { title: 'Kopple deinen PC', text: 'Nightjar findet ihn in deinem Heimnetz und zeigt eine PIN. Gib sie am PC ein.' },
        ],
      },
      samsung: {
        title: 'Spiel auf diesem Fernseher',
        get: 'Im Browser des Fernsehers spielen',
        line: 'Mit Rubylight laufen deine Spiele direkt im Browser des Fernsehers.',
        steps: [
          { title: 'Schalte es am PC ein', text: 'In Rubylight unter <b>Erweitert → Im Browser streamen</b>.' },
          { title: 'Öffne die Adresse am Fernseher', text: 'Auf der Seite mit allen Schritten steht sie für dich bereit.' },
          { title: 'Wähl ein Spiel', text: 'Mit der Fernbedienung. Dann spielst du mit einem Controller.' },
        ],
      },
      any: {
        title: 'Spiel, wo du willst',
        get: 'Such dein Gerät aus',
        line: 'Handys, Tablets, Handhelds, Fernseher und Computer.',
        steps: [
          { title: 'Hol dir Nightjar', text: 'Es gibt eins für jedes Gerät.' },
          { title: 'Kopple deinen PC', text: 'Nightjar findet ihn in deinem Heimnetz und zeigt eine PIN. Gib sie am PC ein.' },
          { title: 'Wähl ein Spiel', text: 'Sie sind alle da, mit ihren Covern.' },
        ],
      },
    } as Record<HereKind, HereText>,
  },

  shelf: {
    label: 'Alle Geräte',
    names: {
      rubylight: 'PC oder Mac',
      android: 'Android',
      tv: 'Fire TV, Google TV',
      lg: 'LG-Fernseher',
      windows: 'Windows',
      linux: 'Steam Deck, Linux',
      mac: 'Mac',
      iphone: 'iPhone, iPad',
    },
  },

  next: {
    title: 'Ab hier sind es drei Schritte.',
    rooms: [
      { scene: 'start-install', to: 'setup', name: 'Rubylight installieren', text: 'Öffne die Datei. Die Vorgaben passen.' },
      { scene: 'start-scan', to: 'pair', name: 'Code scannen', text: 'Am Fernseher oder Computer geht es mit einer PIN.' },
      { scene: 'games', to: 'play', name: 'Spiel aussuchen', text: 'Alle sind schon da, mit ihren Covern.' },
    ],
  },

  labels: {
    version: 'Version',
    last: 'die letzte mit dieser Datei',
    install: 'Installieren',
    first: 'Erster Start',
    updates: 'Updates',
    easy: 'Am einfachsten',
    x64: 'Intel, AMD',
    arm: 'ARM',
    steps: 'Schritt für Schritt',
  },

  rubylight: {
    lead: 'Für den PC oder Mac mit deinen Spielen.',
    needs: 'Windows 10 und 11, mit Radeon-, GeForce- oder Intel-Grafik',
    works: 'Deine Karte finden',
    get: 'Rubylight für Windows',
    install: 'Öffne die Datei und lass das Setup machen.',
    updates: 'Jede Woche erscheint eine neue Version, und Rubylight sagt dir Bescheid. Wann sie installiert wird, entscheidest du: <b>Einstellungen → Dieser PC → Updates</b>. Für erfahrene Spieler bietet <b>Beta-Versionen</b> dort auch neue Stände zwischendurch an.',
    others: 'Updates, portable Version und NVIDIA-Komponenten',
    portable: {
      title: 'Portable Version',
      text: 'Entpack die ganze ZIP-Datei und öffne <b>Start Rubylight.exe</b>: Es läuft ohne Installation und streamt deinen Monitor. Läuft Sunshine, Apollo oder Vibepollo, schließ es vorher. Virtuelle Displays und Controller kommen mit dem Setup.',
    },
    nvidia: {
      title: 'NVIDIA-Komponenten',
      text: 'Für RTX HDR und RTX Video. Rubylight holt sie auch selbst, unter <b>Einstellungen → Bild → Integrationen → NVIDIA-Komponenten → Herunterladen</b>.',
    },
    mac: {
      needs: 'Mac mit Apple-Chip und macOS ab 13',
      guide: 'Vom Mac streamen (Englisch)',
      credit: 'hat Rubylight für den Mac entwickelt.',
      get: 'Rubylight für den Mac',
      rest: 'Erster Start und Updates',
      install: 'Öffne das Image, zieh Rubylight in den Ordner <b>Programme</b> und öffne es dort. Oder nutze Homebrew.',
      first: 'Hält macOS Rubylight beim ersten Start an, klick auf <b>Fertig</b>. Wenn du dem Download vertraust, geh zu <b>Systemeinstellungen → Datenschutz & Sicherheit</b> und klick auf <b>Dennoch öffnen</b>. Danach öffnet sich Rubylight im Browser. Der warnt einmal, weil die Seite von deinem eigenen Mac kommt: Klick in Safari auf <b>Details einblenden</b> und dann auf den Link zur Website.',
      updates: 'Wähl in der Menüleiste <b>Nach Updates suchen</b> oder nutze <code>brew upgrade --cask --greedy rubylight</code>.',
    },
    linux: {
      needs: 'Ubuntu, Debian, Fedora, openSUSE, Arch, SteamOS und ihre Verwandten, mit Radeon-, GeForce- oder Intel-Grafik',
      guide: 'Schritt für Schritt',
      install: 'Kopier diese Zeile in ein Terminal, unter SteamOS im Desktopmodus. Sie findet das Paket für dein Linux und öffnet Rubylight im Browser.',
      updates: 'Wie unter Windows: in <b>Einstellungen → Dieser PC → Updates</b> oder aus Nightjar. Dieselbe Zeile geht auch noch mal.',
      decky: 'Updates, und Rubylight im Schnellzugriff',
      deckyText:
        'Schalte in Decky <b>Developer mode</b> ein, wähl <b>Install Plugin from URL</b> und gib diese Adresse ein. Öffne dann im Spielmodus <b>Decky → Rubylight</b> und melde dich an wie auf der Einstellungsseite von Rubylight. Dort startest und beendest du Rubylight, koppelst Geräte und siehst, wer gerade spielt.',
    },
  },

  nightjar: { lead: 'Für das Gerät, auf dem du spielst. Funktioniert auch mit Sunshine, Apollo und Vibepollo.' },

  android: {
    name: 'Android',
    needs: 'Handys, Tablets und Handhelds ab Android 7.1',
    get: 'nightjar.apk herunterladen',
    rest: 'Updates und Google Play',
    install: 'Öffne die Datei auf deinem Gerät und erlaube die Installation. Es ist eine Datei für alle Geräte.',
    updates: 'Nightjar meldet eine neue Version und fragt, bevor es sie installiert. Für Obtainium nimmst du diese Adresse:',
    play: 'Lieber über Google Play? Dort zahlst du einmal, und der Store kümmert sich um Installation und Updates.',
    playLink: 'Nightjar bei Google Play',
  },
  tv: {
    name: 'Fire TV und Google TV',
    needs: 'Fernseher, Sticks und Boxen mit Android TV oder Google TV ab Android 7.1 oder ein Fire TV mit Fire OS 6 oder neuer',
    rest: 'Fire TV, Google Play und Updates',
    install: 'Hol dir auf dem Fernseher die kostenlose App <b>Downloader</b> von AFTVnews, erlaube ihr, Apps zu installieren, und gib diesen Code ein:',
    same: 'Er führt zu derselben nightjar.apk, die auch Handys bekommen.',
    vega: 'Nightjar läuft ab Fire OS 6. Dein System steht unter <b>Einstellungen → Mein Fire TV → Info</b>.',
    play: 'Viele Fernseher bieten Nightjar auch bei Google Play an. Dort zahlst du einmal, und Updates kommen von allein.',
    updates: 'Nightjar meldet eine neue Version und fragt, bevor es sie installiert.',
  },
  lg: {
    name: 'LG-Fernseher',
    needs: 'Fernseher ab 2018, mit webOS 4 oder neuer',
    rest: 'Homebrew Channel und Updates',
    channel: 'Ist er schon auf deinem Fernseher? Öffne dort <b>Settings → Repositories</b>, füge diese Adresse hinzu und installiere Nightjar aus der Liste.',
    file: { title: 'Für jeden LG-Fernseher ab 2018', text: 'webOS 4 oder neuer' },
    install:
      'Installiere die .ipk von einem Computer aus, mit LGs Entwicklermodus und webOS Dev Manager. Alle 50 Stunden hält ein Klick auf <b lang="en">Renew session</b> dort den Modus am Laufen.',
    updates: 'Mit Dev Manager installierst du die neue Datei wie die erste. Homebrew Channel zeigt jede neue Version an.',
  },
  windows: {
    name: 'Windows',
    needs: 'Windows 10 oder 11, für den PC, Laptop oder Handheld, auf dem du spielst',
    get: 'Nightjar für Windows',
    install: 'Starte die Datei. Es geht ohne Administratorrechte.',
    updates: '<b>Jetzt aktualisieren</b> in Nightjar holt eine neue Version, prüft und installiert sie.',
    others: 'Updates, ARM-Prozessoren oder ohne Installation',
    setup: { title: 'Setup', text: 'Mit Eintrag im Startmenü und <b>Jetzt aktualisieren</b>.' },
    zip: { title: 'ZIP', text: 'Entpacken und <b>nightjar.exe</b> starten. Gibt es eine neue Version, führt Nightjar dich zum Download.' },
  },
  linux: {
    name: 'Steam Deck und Linux',
    needs: 'Intel, AMD oder ARM, zum Beispiel mit SteamOS, Ubuntu 22.04, Debian 12, Fedora 36 oder neuer',
    install: 'Das Flatpak ist eine Zeile im Terminal. Beim ersten Mal kommt ein Teil davon von Flathub:',
    deck: 'Auf dem Steam Deck machst du das im Desktopmodus. Danach fügst du Nightjar in Steam als Steam-fremdes Spiel hinzu.',
    updates: 'Das Flatpak aktualisiert sich zusammen mit deinen anderen Apps, zum Beispiel in Discover.',
    others: 'Updates, und die Dateien als .deb, .rpm, AppImage oder .tar.gz',
    deb: { title: '.deb', text: 'Debian 12, Ubuntu 22.04 und neuer. Nightjar verlinkt neue Versionen.' },
    rpm: { title: '.rpm', text: 'Fedora 36 und neuer. Nightjar verlinkt neue Versionen.' },
    appimage: { title: 'AppImage', text: 'Ausführbar machen und starten. Es aktualisiert sich über <b>Jetzt aktualisieren</b>.' },
    tar: { title: '.tar.gz', text: 'Entpacken und <b>./nightjar</b> starten.' },
    flatpak: { title: '.flatpak', text: 'Das Flatpak als einzelne Datei. Mit der Zeile oben kommen auch die Updates.' },
    arch: 'Für Arch Linux und CachyOS kümmert sich ein Freiwilliger im AUR um <b>nightjar-desktop-bin</b>.',
    decky: 'Spiele im Schnellzugriff, mit Decky Loader',
    deckyText:
      'Schalte in Decky <b>Developer mode</b> ein, wähl <b>Install Plugin from URL</b> und gib diese Adresse ein. Über dieselbe Adresse kommen auch neue Versionen.',
  },
  mac: {
    name: 'Mac',
    needs: 'macOS 13 oder neuer, mit Apple- oder Intel-Prozessor',
    get: 'Nightjar für den Mac',
    rest: 'Erster Start und Updates',
    install: 'Öffne die Datei und zieh Nightjar in den Ordner <b>Programme</b>. Oder lass es Homebrew machen:',
    first:
      'Beim ersten Start fragt macOS einmal nach. Schließ das Fenster mit <b>Fertig</b>, öffne <b>Systemeinstellungen → Datenschutz & Sicherheit</b> und wähl <b>Dennoch öffnen</b>. Unter macOS 13 und 14 klickst du Nightjar mit gedrückter Control-Taste an und wählst <b>Öffnen</b>.',
    updates: '<b>Jetzt aktualisieren</b> in Nightjar oder <code>brew upgrade --cask nightjar</code>',
  },
  iphone: {
    name: 'iPhone und iPad',
    needs: 'iOS oder iPadOS 16 oder neuer',
    easy: 'Kostenlos und sofort startklar mit Rubylight.',
    self: 'Installiere Nightjar mit AltStore, SideStore, Sideloadly oder Xcode. Erlaube beim Start <b>Lokales Netzwerk</b>, und es findet deinen PC.',
    get: 'Nightjar als .ipa',
    rest: 'Nightjar als Datei',
    updates: 'Nightjar meldet eine neue Version. Du installierst sie wie die erste.',
  },
  appletv: {
    name: 'Apple TV',
    needs: 'Apple TV 4K mit tvOS 17 oder neuer',
    easy: 'Kostenlos und sofort startklar mit Rubylight.',
    self: 'Kopple das Apple TV über das Netzwerk mit deinem Computer. Dann installiere Nightjar, zum Beispiel mit Sideloadly.',
    get: 'Nightjar als .ipa',
    rest: 'Nightjar als Datei',
    updates: 'Nightjar meldet eine neue Version. Du installierst sie wie die erste.',
  },
  samsung: { name: 'Samsung-Fernseher', text: 'Mit Rubylight spielst du im Browser des Fernsehers. Das schaltest du einmal am PC ein.', link: 'So geht das' },

  check: {
    title: 'Prüf deinen Download',
    lead: 'Die Dateien liegen bei GitHub, und dein Browser holt sie von dort. So stellst du sicher, dass du das Original hast.',
    windows: 'Der Name in Windows',
    windowsText:
      'Klick mit der rechten Maustaste auf die Setup-Datei von Rubylight oder Nightjar und wähl <b>Eigenschaften → Digitale Signaturen</b>. Dort steht <b>Open Source Developer Ramazan Kara</b>.',
    sum: 'Die Prüfsumme',
    sumText: 'Öffne ein Terminal im Ordner mit der Datei und füge die Zeile für dein System ein. Das Ergebnis steht in unserer Liste neben dem Namen der Datei.',
    list: 'Liste für',
    android: 'Das Zertifikat der nightjar.apk',
    androidText: 'Prüfst du Apps anhand des Zertifikats, mit dem sie signiert sind? Das ist unseres (SHA-256):',
    stores: 'Die richtigen Orte',
    storesText: 'Das Original bekommst du hier, auf GitHub und, für Nightjar, bei Google Play.',
  },
  source: {
    title: 'Der Quellcode',
    lead: 'Beide sind freie Software unter der GNU GPL, Version 3. Aus diesem Code sind diese Versionen entstanden.',
    apple: 'für Mac, iPhone und iPad',
    licence: 'Lizenz lesen',
    older: 'Ältere Versionen',
    news: 'Was ist neu?',
  },
}

export const downloadText: Record<Lang, DownloadText> = { en, de }
