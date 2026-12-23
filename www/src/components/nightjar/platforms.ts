/** Where Nightjar runs and how it gets there, device by device, for the chooser at the end of /nightjar/.
 *  Each id is also the address: /nightjar/#fire-tv. Sources: client/README.md (Install), client/docs/steam-deck.md,
 *  webos.md, ios.md and tvos.md, client/protocol/desktop/README.md (Installing). In the texts, <b> marks what stands on
 *  the screen. */

import { links } from '../../data/links.ts'
import type { Visitor } from '../downloads/here.ts'
import type { names } from '@/data/releases.ts'
import type { Text } from '@/data/text.ts'

export type FileKey = keyof typeof names

export interface Step {
  title: Text
  /** The title for those who read this on such a device. */
  own?: Text
  text?: Text
  /** Something to copy. '{name}', once at most, stands for the name of the file `of`. */
  command?: string
  /** More than one thing to copy, each with its own words. */
  lines?: { label: Text; command: string }[]
  of?: FileKey
  /** A short code to type with a remote. */
  code?: string
}

export interface Way {
  title?: Text
  /** The file it begins with, when it isn't the device's main one. */
  file?: { key: FileKey; label: Text }
  steps: Step[]
  /** One of these is enough, so they have no numbers. */
  either?: true
}

export interface Platform {
  id: string
  name: Text
  /** Its word on the switch, where the name is long. */
  short?: Text
  /** It stands behind "For". */
  needs: Text
  /** What suits most people, then other ways, folded below their titles. */
  ways: [Way, ...(Way & { title: Text })[]]
  /** The file most people want: it gets the big button. */
  main?: { key: FileKey; label: Text }
  files?: { key: FileKey; label: Text }[]
  play?: true
  /** Moonlight from the App Store comes first: with it, everybody plays right away. */
  store?: true
  /** What a browser on such a device says it is. */
  who?: Visitor[]
  updates: Text
  /** Good to know. */
  note?: Text
  /** Place in Nightjar's guides, below /docs/nightjar/. */
  guide?: string
}

const pair: Step = {
  title: { en: 'Pair your PC', de: 'Kopple deinen PC' },
  text: {
    en: 'Nightjar finds it on your home network and shows a PIN. Type that in at the PC, or scan the QR code that Rubylight shows there.',
    de: 'Nightjar findet ihn in deinem Heimnetz und zeigt eine PIN. Gib sie am PC ein, oder scanne dort den QR-Code von Rubylight.',
  },
}
const pairPin: Step = {
  title: pair.title,
  text: {
    en: 'Nightjar finds it on your home network and shows a PIN. Type it at the PC.',
    de: 'Nightjar findet ihn in deinem Heimnetz und zeigt eine PIN. Gib sie am PC ein.',
  },
}
const moonlightPc: Step = { title: { en: 'Choose your PC', de: 'Wähl deinen PC' }, text: { en: 'Moonlight shows a PIN.', de: 'Moonlight zeigt eine PIN.' } }
const moonlightPin: Step = {
  title: { en: 'Type the PIN at the PC', de: 'Gib die PIN am PC ein' },
  text: {
    en: 'It goes on Rubylight’s settings page, under <b>Devices</b>. Choose <b>Approve</b> and play.',
    de: 'Sie kommt auf die Einstellungsseite von Rubylight, unter <b>Geräte</b>. Klick auf <b>Zulassen</b> und spiel los.',
  },
}
const downloader = '3815143'
const remote: Text = {
  en: 'The remote is for the menus, a controller for the games.',
  de: 'Die Menüs bedienst du mit der Fernbedienung, die Spiele mit einem Controller.',
}
const flatpak = 'flatpak install --user --from https://ramazankara.github.io/nightjar/flatpak/nightjar.flatpakref'

export const platforms: Platform[] = [
  {
    id: 'android',
    name: { en: 'Android phone, tablet or handheld', de: 'Handy, Tablet oder Handheld mit Android' },
    short: { en: 'Android', de: 'Android' },
    needs: { en: 'Android 7.1 and newer', de: 'Android ab Version 7.1' },
    ways: [
      {
        steps: [
          {
            title: { en: 'Open this page on the device and get nightjar.apk', de: 'Öffne diese Seite auf dem Gerät und lade nightjar.apk' },
            own: { en: 'Get nightjar.apk with the button above', de: 'Lade nightjar.apk mit dem Knopf hier oben' },
            text: { en: 'It’s free. One file fits every device.', de: 'Die Datei kostet nichts und passt für jedes Gerät.' },
          },
          {
            title: { en: 'Allow the installation', de: 'Erlaube die Installation' },
            text: {
              en: 'Android asks once whether your browser may install apps. Say yes, then choose <b>Install</b>.',
              de: 'Android fragt einmal, ob dein Browser Apps installieren darf. Stimm zu und tippe auf <b>Installieren</b>.',
            },
          },
          pair,
        ],
      },
      {
        title: { en: 'From Google Play', de: 'Aus Google Play' },
        steps: [
          {
            title: { en: 'Buy it once in the store', de: 'Kauf es einmal im Store' },
            text: { en: 'You pay once, and Google Play keeps Nightjar up to date.', de: 'Du zahlst einmal, und Google Play hält Nightjar von allein aktuell.' },
          },
        ],
      },
    ],
    main: { key: 'android', label: { en: 'Download nightjar.apk', de: 'nightjar.apk herunterladen' } },
    play: true,
    who: ['android', 'chromebook'],
    updates: {
      en: 'The downloaded copy tells you about a new version and asks before it installs it. With Obtainium, add github.com/RamazanKara/nightjar.',
      de: 'Die heruntergeladene App meldet eine neue Version und fragt, bevor sie sie installiert. Für Obtainium trägst du github.com/RamazanKara/nightjar ein.',
    },
    note: {
      en: 'Connect a DualSense with a USB cable, and its speaker and fine vibration work, too.',
      de: 'Schließ einen DualSense per USB-Kabel an, dann funktionieren auch sein Lautsprecher und die feine Vibration.',
    },
    guide: 'quick-start/',
  },
  {
    id: 'iphone',
    name: { en: 'iPhone or iPad', de: 'iPhone oder iPad' },
    short: { en: 'iPhone, iPad', de: 'iPhone, iPad' },
    needs: { en: 'iOS and iPadOS 16 and newer', de: 'iOS und iPadOS ab Version 16' },
    store: true,
    ways: [
      {
        steps: [
          {
            title: { en: 'Open Moonlight and allow Local Network', de: 'Öffne Moonlight und erlaube „Lokales Netzwerk“' },
            text: { en: 'Your PC shows up on its own.', de: 'Dein PC taucht von selbst auf.' },
          },
          moonlightPc,
          moonlightPin,
        ],
      },
      {
        title: { en: 'Nightjar as a file', de: 'Nightjar als Datei' },
        file: { key: 'ios', label: { en: 'Download the .ipa', de: '.ipa herunterladen' } },
        steps: [
          {
            title: { en: 'Choose a tool that installs apps from a file', de: 'Such dir ein Programm aus, das Apps aus einer Datei installiert' },
            text: { en: 'AltStore, SideStore, Sideloadly and Xcode can all do that.', de: 'AltStore, SideStore, Sideloadly und Xcode können das alle.' },
          },
          {
            title: { en: 'Install the .ipa with that tool', de: 'Installiere die .ipa mit diesem Programm' },
            text: {
              en: 'It signs the file with your Apple Account, and shows you how to renew the signature from time to time.',
              de: 'Es signiert die Datei mit deinem Apple Account und zeigt dir, wie du die Signatur ab und zu erneuerst.',
            },
          },
          {
            title: { en: 'Allow Local Network', de: 'Erlaube „Lokales Netzwerk“' },
            text: {
              en: 'Nightjar asks for it at the first start, and then finds your PC automatically.',
              de: 'Nightjar fragt beim ersten Start danach und findet deinen PC dann von selbst.',
            },
          },
        ],
      },
    ],
    who: ['iphone', 'ipad'],
    updates: {
      en: 'Moonlight updates through the App Store. Nightjar tells you about a new version, and you install it like the first one.',
      de: 'Moonlight aktualisiert der App Store. Nightjar meldet eine neue Version, und du installierst sie wie die erste.',
    },
    guide: 'ios/',
  },
  {
    id: 'android-tv',
    name: { en: 'Android TV or Google TV', de: 'Android TV oder Google TV' },
    short: { en: 'Android TV, Google TV', de: 'Android TV, Google TV' },
    needs: { en: 'Android 7.1 and newer', de: 'Android ab Version 7.1' },
    ways: [
      {
        steps: [
          {
            title: { en: 'Get the Downloader app by AFTVnews on the TV', de: 'Hol dir auf dem Fernseher die App Downloader von AFTVnews' },
            text: {
              en: 'It’s free in Google Play. Allow it to install apps when the TV asks.',
              de: 'Es gibt sie kostenlos bei Google Play. Erlaube ihr, Apps zu installieren, wenn der Fernseher fragt.',
            },
          },
          {
            title: { en: 'Type this code', de: 'Gib diesen Code ein' },
            text: { en: 'It leads to the newest nightjar.apk. Install it.', de: 'Er führt zur neuesten nightjar.apk. Installiere sie.' },
            code: downloader,
          },
          pairPin,
        ],
      },
      {
        title: { en: 'From Google Play', de: 'Aus Google Play' },
        steps: [
          {
            title: { en: 'Search for Nightjar on the TV', de: 'Such auf dem Fernseher nach Nightjar' },
            text: {
              en: 'Where Google Play offers it on the TV, you pay once, and updates install automatically.',
              de: 'Bietet Google Play es auf dem Fernseher an, zahlst du einmal, und Updates kommen von allein.',
            },
          },
        ],
      },
    ],
    play: true,
    updates: {
      en: 'Nightjar tells you about a new version and asks before it installs it.',
      de: 'Nightjar meldet eine neue Version und fragt, bevor es sie installiert.',
    },
    note: remote,
    guide: 'quick-start/',
  },
  {
    id: 'fire-tv',
    name: { en: 'Fire TV', de: 'Fire TV' },
    needs: { en: 'Fire OS 6 and newer', de: 'Fire OS ab Version 6' },
    ways: [
      {
        steps: [
          {
            title: { en: 'Look up your system', de: 'Schau nach, welches System du hast' },
            text: {
              en: 'Nightjar runs on Fire OS 6 and newer. <b>Settings → My Fire TV → About</b> shows you yours.',
              de: 'Nightjar läuft ab Fire OS 6. Dein System steht unter <b>Einstellungen → Mein Fire TV → Info</b>.',
            },
          },
          {
            title: { en: 'Get the Downloader app by AFTVnews', de: 'Hol dir die App Downloader von AFTVnews' },
            text: {
              en: 'It’s free in Amazon’s store. Allow it to install apps under <b>Settings → My Fire TV → Developer options → Install unknown apps</b>. No <b>Developer options</b>? Open <b>About</b> and press the first entry seven times. On TVs with Fire TV built in, <b>My Fire TV</b> is called <b>Device & Software</b>.',
              de: 'Es gibt sie kostenlos in Amazons Store. Erlaube ihr unter <b>Einstellungen → Mein Fire TV → Entwickleroptionen → Unbekannte Apps installieren</b>, Apps zu installieren. Keine <b>Entwickleroptionen</b> da? Öffne <b>Info</b> und drück siebenmal auf den ersten Eintrag. Bei Fernsehern mit eingebautem Fire TV heißt <b>Mein Fire TV</b> stattdessen <b>Gerät und Software</b>.',
            },
          },
          {
            title: { en: 'Type this code', de: 'Gib diesen Code ein' },
            text: { en: 'It leads to the newest nightjar.apk. Install it.', de: 'Er führt zur neuesten nightjar.apk. Installiere sie.' },
            code: downloader,
          },
          pairPin,
        ],
      },
    ],
    updates: {
      en: 'Nightjar tells you about a new version and asks before it installs it.',
      de: 'Nightjar meldet eine neue Version und fragt, bevor es sie installiert.',
    },
    note: remote,
    guide: 'quick-start/',
  },
  {
    id: 'lg',
    name: { en: 'LG TV', de: 'LG-Fernseher' },
    needs: { en: 'LG TVs from 2018 or later, with webOS 4 or newer', de: 'LG-Fernseher ab 2018, mit webOS 4 oder neuer' },
    ways: [
      {
        title: { en: 'With a computer and LG’s Developer Mode', de: 'Mit einem Computer und LGs Entwicklermodus' },
        steps: [
          {
            title: { en: 'Prepare the TV', de: 'Bereite den Fernseher vor' },
            text: {
              en: 'Install <b>Developer Mode</b> from the LG Content Store and sign in with an LG developer account. Turn on <b>Dev Mode Status</b>, let the TV restart, then turn on <b>Key Server</b>.',
              de: 'Installiere <b>Developer Mode</b> aus dem LG Content Store und melde dich mit einem LG-Entwicklerkonto an. Schalte <b>Dev Mode Status</b> ein, lass den Fernseher neu starten und schalte <b>Key Server</b> ein.',
            },
          },
          {
            title: { en: 'Install the .ipk with webOS Dev Manager', de: 'Installiere die .ipk mit webOS Dev Manager' },
            text: {
              en: 'Add the TV with its address and the passphrase the app shows, then choose <b>Apps → Install</b>. For webOS 26, use Dev Manager 1.99.20 or newer.',
              de: 'Füge den Fernseher mit seiner Adresse und der angezeigten Passphrase hinzu und wähl dann <b>Apps → Install</b>. Für webOS 26 nimmst du Dev Manager 1.99.20 oder neuer.',
            },
          },
          {
            title: { en: 'Keep Developer Mode on', de: 'Lass den Entwicklermodus an' },
            text: {
              en: 'It runs for 50 hours. One click on <b>Renew session</b> in Dev Manager starts them over.',
              de: 'Er läuft 50 Stunden. Ein Klick auf <b>Renew session</b> in Dev Manager, und sie beginnen von vorn.',
            },
          },
        ],
      },
      {
        title: { en: 'With Homebrew Channel on the TV', de: 'Mit Homebrew Channel auf dem Fernseher' },
        steps: [
          {
            title: { en: 'Open Settings, then Repositories', de: 'Öffne „Settings“ und dann „Repositories“' },
            text: { en: 'Add the address that fits your TV.', de: 'Füge die Adresse hinzu, die zu deinem Fernseher passt.' },
            lines: [
              { label: { en: 'TVs from 2020 or later', de: 'Fernseher ab 2020' }, command: 'https://ramazankara.github.io/nightjar/webos/repo.json' },
              { label: { en: 'TVs from 2018 and 2019', de: 'Fernseher von 2018 und 2019' }, command: 'https://ramazankara.github.io/nightjar/webos44/repo.json' },
            ],
          },
          {
            title: { en: 'Install Nightjar from the list', de: 'Installiere Nightjar aus der Liste' },
            text: { en: 'New versions show up there too.', de: 'Neue Versionen erscheinen auch dort.' },
          },
        ],
      },
    ],
    files: [
      { key: 'webos', label: { en: '.ipk for TVs from 2020 or later', de: '.ipk für Fernseher ab 2020' } },
      { key: 'webos44', label: { en: '.ipk for 2018 and 2019', de: '.ipk für 2018 und 2019' } },
    ],
    updates: {
      en: 'With Dev Manager, you install the new file like the first one. Homebrew Channel lists each new version.',
      de: 'Mit Dev Manager installierst du die neue Datei wie die erste. Homebrew Channel zeigt jede neue Version an.',
    },
    guide: 'webos/',
  },
  {
    id: 'apple-tv',
    name: { en: 'Apple TV', de: 'Apple TV' },
    needs: { en: 'Apple TV 4K with tvOS 17 and newer', de: 'Apple TV 4K ab tvOS 17' },
    store: true,
    ways: [
      {
        steps: [
          {
            title: { en: 'Open the App Store on the Apple TV', de: 'Öffne den App Store auf dem Apple TV' },
            text: {
              en: 'Get Moonlight there, start it and allow <b>Local Network</b>. Your PC shows up on its own.',
              de: 'Hol dir dort Moonlight, starte es und erlaube <b>Lokales Netzwerk</b>. Dein PC taucht von selbst auf.',
            },
          },
          moonlightPc,
          moonlightPin,
        ],
      },
      {
        title: { en: 'Nightjar as a file', de: 'Nightjar als Datei' },
        file: { key: 'tvos', label: { en: 'Download the .ipa', de: '.ipa herunterladen' } },
        steps: [
          {
            title: { en: 'Get a tool that installs apps from a file', de: 'Hol dir ein Programm, das Apps aus einer Datei installiert' },
            text: { en: 'Sideloadly, for example, on your computer.', de: 'Zum Beispiel Sideloadly, auf deinem Computer.' },
          },
          {
            title: { en: 'Sign the .ipa for your Apple TV', de: 'Signiere die .ipa für dein Apple TV' },
            text: {
              en: 'Pair the Apple TV with the computer over the network, and let the tool sign and install the file. With a free Apple Account, you do that once a week.',
              de: 'Kopple das Apple TV über das Netzwerk mit dem Computer und lass das Programm die Datei signieren und installieren. Mit einem kostenlosen Apple Account machst du das einmal pro Woche.',
            },
          },
          pairPin,
        ],
      },
    ],
    updates: {
      en: 'Moonlight updates through the App Store. Nightjar tells you about a new version, and you sign and install it like the first one.',
      de: 'Moonlight aktualisiert der App Store. Nightjar meldet eine neue Version, und du signierst und installierst sie wie die erste.',
    },
    guide: 'tvos/',
  },
  {
    id: 'steam-deck',
    name: { en: 'Steam Deck', de: 'Steam Deck' },
    needs: { en: 'Game Mode and Desktop Mode', de: 'Spielmodus und Desktopmodus' },
    ways: [
      {
        steps: [
          {
            title: { en: 'Switch to Desktop Mode', de: 'Wechsle in den Desktopmodus' },
            text: { en: 'Steam button, <b>Power</b>, <b>Switch to Desktop</b>.', de: 'Steam-Taste, <b>Ein/Aus</b>, <b>Zum Desktop wechseln</b>.' },
          },
          { title: { en: 'Open Konsole and paste this line', de: 'Öffne Konsole und füge diese Zeile ein' }, command: flatpak },
          {
            title: { en: 'Add Nightjar to Steam', de: 'Füge Nightjar zu Steam hinzu' },
            text: {
              en: 'In Steam, choose <b>Games → Add a Non-Steam Game to My Library</b>, check the box next to Nightjar and choose <b>Add Selected Programs</b>.',
              de: 'Wähl in Steam <b>Spiele → Steam-fremdes Spiel meiner Bibliothek hinzufügen</b>, setz bei Nightjar einen Haken und wähl <b>Ausgewählte Programme hinzufügen</b>.',
            },
          },
          {
            title: { en: 'Go back to Game Mode', de: 'Geh zurück in den Spielmodus' },
            text: {
              en: 'Nightjar is in your library under <b>Non-Steam</b>. The controls are enough for everything; Start and Back together open the Control Center.',
              de: 'Nightjar steht jetzt in deiner Bibliothek, bei den Steam-fremden Spielen. Die Tasten reichen für alles; Start und Back zusammen öffnen das Kontrollzentrum.',
            },
          },
        ],
      },
      {
        title: { en: 'In the Quick Access menu, with Decky Loader', de: 'Im Schnellzugriff, mit Decky Loader' },
        steps: [
          {
            title: { en: 'Turn on Developer mode in Decky', de: 'Schalte in Decky den „Developer mode“ ein' },
            text: { en: 'It’s under <b>General</b>.', de: 'Er steht unter <b>General</b>.' },
          },
          {
            title: { en: 'Install the plugin from this address', de: 'Installiere das Plugin von dieser Adresse' },
            text: {
              en: 'Under <b>Developer → Install Plugin from URL</b>. After that your PCs, their games and the stream settings are in the Quick Access menu. To update it, install the same address again.',
              de: 'Unter <b>Developer → Install Plugin from URL</b>. Danach stehen deine PCs, ihre Spiele und die Stream-Einstellungen im Schnellzugriff. Zum Aktualisieren installierst du dieselbe Adresse noch einmal.',
            },
            command: `${links.clientReleases}/latest/download/nightjar-decky.zip`,
          },
        ],
      },
    ],
    updates: { en: 'Through Discover in Desktop Mode, together with your other apps.', de: 'Über Discover im Desktopmodus, zusammen mit deinen anderen Apps.' },
    guide: 'steam-deck/',
  },
  {
    id: 'windows',
    name: { en: 'Windows', de: 'Windows' },
    needs: { en: 'Windows 10 and 11, with an Intel, AMD or ARM processor', de: 'Windows 10 und 11, mit Intel-, AMD- oder ARM-Prozessor' },
    ways: [
      {
        steps: [
          {
            title: { en: 'Run the installer', de: 'Starte das Installationsprogramm' },
            text: {
              en: 'It installs without administrator rights. This is for the computer you play on; the PC with the games gets Rubylight.',
              de: 'Es geht ohne Administratorrechte. Es ist für den Computer, an dem du spielst; auf den PC mit den Spielen kommt Rubylight.',
            },
          },
          {
            title: { en: 'Bring your PCs along from Moonlight', de: 'Nimm deine PCs aus Moonlight mit' },
            text: {
              en: 'If Moonlight is on this computer, Nightjar offers to use its PCs. They stay paired.',
              de: 'Ist Moonlight auf diesem Computer, bietet Nightjar an, dessen PCs zu verwenden. Sie bleiben gekoppelt.',
            },
          },
          pairPin,
        ],
      },
    ],
    main: { key: 'windows', label: { en: 'Download for Windows', de: 'Für Windows herunterladen' } },
    files: [
      { key: 'windowsArm', label: { en: 'for ARM PCs', de: 'für ARM-PCs' } },
      { key: 'windowsZip', label: { en: 'ZIP without installation', de: 'ZIP ohne Installation' } },
      { key: 'windowsArmZip', label: { en: 'ZIP for ARM PCs', de: 'ZIP für ARM-PCs' } },
    ],
    updates: {
      en: '<b>Update now</b> in Nightjar loads the new version, checks it and installs it. The copy from the ZIP takes you to the download.',
      de: '<b>Jetzt aktualisieren</b> in Nightjar lädt die neue Version, prüft und installiert sie. Aus dem ZIP gestartet, führt es dich zum Download.',
    },
    guide: 'desktop/#installing',
  },
  {
    id: 'mac',
    name: { en: 'Mac', de: 'Mac' },
    needs: { en: 'macOS 13 and newer, on Apple and Intel processors', de: 'macOS ab Version 13, mit Apple- oder Intel-Prozessor' },
    ways: [
      {
        steps: [
          {
            title: { en: 'Open the .dmg and drag Nightjar to Applications', de: 'Öffne die .dmg und zieh Nightjar in den Ordner „Programme“' },
            text: { en: 'Or let Homebrew do it:', de: 'Oder lass es Homebrew machen:' },
            command: 'brew install --cask ramazankara/tap/nightjar',
          },
          {
            title: { en: 'Allow it once', de: 'Erlaube es einmal' },
            text: {
              en: 'The first time, macOS asks for your OK. On macOS 15 and newer, close the window with <b>Done</b>, open <b>System Settings → Privacy & Security</b> and choose <b>Open Anyway</b>. On macOS 13 and 14, Control-click the app and choose <b>Open</b>.',
              de: 'Beim ersten Start fragt macOS einmal nach. Ab macOS 15 schließt du das Fenster mit <b>Fertig</b>, öffnest <b>Systemeinstellungen → Datenschutz & Sicherheit</b> und wählst <b>Dennoch öffnen</b>. Unter macOS 13 und 14 klickst du die App bei gedrückter Control-Taste an und wählst <b>Öffnen</b>.',
            },
          },
          pairPin,
        ],
      },
    ],
    main: { key: 'mac', label: { en: 'Download for Mac', de: 'Für den Mac herunterladen' } },
    updates: {
      en: '<b>Update now</b> in Nightjar, or <code>brew upgrade --cask nightjar</code>.',
      de: '<b>Jetzt aktualisieren</b> in Nightjar oder <code>brew upgrade --cask nightjar</code>.',
    },
    guide: 'desktop/#macos',
  },
  {
    id: 'linux',
    name: { en: 'Linux', de: 'Linux' },
    needs: {
      en: 'x86-64 and ARM64, for example Ubuntu 22.04, Debian 12, Fedora 36 and newer',
      de: 'x86-64 und ARM64, zum Beispiel Ubuntu 22.04, Debian 12, Fedora 36 und neuer',
    },
    ways: [
      {
        steps: [
          {
            title: { en: 'Install the Flatpak', de: 'Installiere das Flatpak' },
            text: {
              en: 'One line in a terminal. The first time, a part of it comes from Flathub.',
              de: 'Eine Zeile im Terminal. Beim ersten Mal kommt ein Teil davon von Flathub.',
            },
            command: flatpak,
          },
          {
            title: { en: 'With Intel graphics, add its video driver', de: 'Installiere bei Intel-Grafik noch den Videotreiber' },
            text: { en: 'Then the graphics chip unpacks the picture, which saves power.', de: 'Dann packt der Grafikchip das Bild aus, und das spart Strom.' },
            command: 'flatpak install --user flathub org.freedesktop.Platform.VAAPI.Intel//25.08',
          },
          pairPin,
        ],
      },
      {
        title: { en: 'As a package or a single file', de: 'Als Paket oder einzelne Datei' },
        either: true,
        steps: [
          {
            title: { en: 'Debian and Ubuntu', de: 'Debian und Ubuntu' },
            text: { en: 'Download the .deb, then in the same folder:', de: 'Lade die .deb herunter, dann im selben Ordner:' },
            command: 'sudo apt install ./{name}',
            of: 'deb',
          },
          {
            title: { en: 'Fedora', de: 'Fedora' },
            text: { en: 'Download the .rpm, then in the same folder:', de: 'Lade die .rpm herunter, dann im selben Ordner:' },
            command: 'sudo dnf install ./{name}',
            of: 'rpm',
          },
          {
            title: { en: 'AppImage', de: 'AppImage' },
            text: { en: 'It runs from anywhere, without an installation.', de: 'Es läuft von überall, ganz ohne Installation.' },
            lines: [
              { label: { en: 'Make it executable', de: 'Ausführbar machen' }, command: 'chmod +x {name}' },
              { label: { en: 'Start it', de: 'Starten' }, command: './{name}' },
            ],
            of: 'appimage',
          },
          {
            title: { en: 'Arch Linux and CachyOS', de: 'Arch Linux und CachyOS' },
            text: {
              en: 'A volunteer looks after <code>nightjar-desktop-bin</code> in the AUR.',
              de: 'Ein Freiwilliger kümmert sich im AUR um <code>nightjar-desktop-bin</code>.',
            },
          },
        ],
      },
    ],
    files: [
      { key: 'appimage', label: { en: 'AppImage', de: 'AppImage' } },
      { key: 'deb', label: { en: '.deb', de: '.deb' } },
      { key: 'rpm', label: { en: '.rpm', de: '.rpm' } },
      { key: 'tar', label: { en: '.tar.gz', de: '.tar.gz' } },
      { key: 'appimageArm', label: { en: 'AppImage for ARM', de: 'AppImage für ARM' } },
      { key: 'debArm', label: { en: '.deb for ARM', de: '.deb für ARM' } },
      { key: 'rpmArm', label: { en: '.rpm for ARM', de: '.rpm für ARM' } },
      { key: 'tarArm', label: { en: '.tar.gz for ARM', de: '.tar.gz für ARM' } },
    ],
    updates: {
      en: 'The Flatpak updates together with your other apps, the AppImage with <b>Update now</b>. With the .deb and .rpm, Nightjar tells you about a new version and links to the file.',
      de: 'Das Flatpak aktualisiert sich mit deinen anderen Apps, das AppImage über <b>Jetzt aktualisieren</b>. Bei .deb und .rpm meldet Nightjar eine neue Version und verlinkt die Datei.',
    },
    guide: 'desktop/#installing',
  },
]
