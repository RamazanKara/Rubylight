/** The words of /pc/ and /de/pc/: what the PC gives, then the way to the first game. Buttons and settings are quoted
 *  exactly as Windows, setup and the settings page show them. What a feature is called and does stands in
 *  data/features.ts. */

import type { Lang } from '../../i18n/routes.ts'

export const signer = 'Open Source Developer Ramazan Kara'

/** Eight things the PC does for every device in the house, each in a little room of its own. */
export const wall = {
  title: { en: 'Install it once. Get all of this.', de: 'Einmal installiert, alles dabei.' },
  lead: {
    en: 'Rubylight starts with your PC and works in the background, while you sit wherever you like.',
    de: 'Rubylight startet mit deinem PC und arbeitet im Hintergrund. Du sitzt, wo du willst.',
  },
  features: ['hdr', 'workstation', 'power', 'monitors-back', 'split-screen', 'steam-accounts', 'backup', 'own-screen'],
}

/** The settings page, with four features below its picture. */
export const glance = {
  title: { en: 'Everything at a glance, in your browser.', de: 'Alles auf einen Blick, im Browser.' },
  features: ['stream-details', 'settings-page', 'route-preview', 'device-rights'],
}

const en = {
  title: 'Rubylight for Windows, Mac and Linux: games on every screen',
  description: 'Get Rubylight free for Windows, Mac and Linux and play your games on every screen you own: up to 8K and 500 fps, HDR, surround sound and any controller.',
  heading: 'The computer your whole house plays on.',
  lead: 'Install Rubylight once, and your games are on every screen, in up to 8K and HDR, with the controller you already have.',
  picture: 'A paper house, cut open. The PC glows in the attic, and somebody plays in every room.',

  windows: { get: 'Download Rubylight for Windows', free: 'Free, without ads and without sign-up.', signed: 'Signed by' },
  /** Near the download and nowhere else: which system gives you what. */
  fits: [
    { title: 'Windows 10 and 11', text: 'With Radeon, GeForce or Intel graphics.', link: 'Find your card' },
    { title: 'Linux', text: 'Ubuntu, Debian, Fedora, openSUSE, Arch or SteamOS: one line installs it.', link: 'The line for it', card: 'mac-linux' },
    { title: 'Mac', text: 'Apple silicon and macOS 13 or later.', link: 'Set up your Mac', card: 'mac-pc' },
    { title: 'Windows 11, from 23H2 on', text: 'Every device gets a display made for it, and the PC’s monitors go dark while you play.' },
    {
      title: 'Windows Pro, Education or Enterprise',
      text: 'A Windows desktop of your own for work, or a game in the background while you use the PC.',
    },
  ],
  phone: {
    one: 'On your PC or Mac: Rubylight',
    send: 'Send the link',
    copy: 'Copy the link',
    copied: 'Link copied',
    or: 'Or open this address there:',
    there: 'Open this address there:',
    share: 'Open this on the PC or Mac with your games.',
    two: 'On this device: Nightjar',
    twoApple: 'On this device: Moonlight',
    already: 'Sunshine, Apollo or Vibepollo already running on your PC? Nightjar works with them, too.',
    next: 'What comes next',
  },
  linux: {
    get: 'Rubylight for Linux',
    line: 'Copy this line into a terminal.',
    then: 'It finds the package for your Linux and opens Rubylight in your browser. The browser warns once, because the page comes from your own PC: choose “Advanced”, then continue. Then go on below with step 3.',
    guide: 'More about it',
    play: 'Your games are on another PC?',
    nightjar: 'Get Nightjar for Linux',
  },
  other: {
    needs: 'Rubylight goes on the computer with your games, on Windows, macOS or Linux.',
    arm: 'Rubylight goes on a PC with an Intel or AMD processor.',
    there: 'Open rubylight.de/pc there.',
    mac: 'Stream from this Mac with Rubylight, or play on it with Nightjar.',
    deck: 'And you can play on this Steam Deck, with Nightjar.',
    steamos: 'Rubylight installs on SteamOS 3.8 or newer, too, and streams its games to your other screens.',
    line: 'The line for it',
    here: 'And you can play on this PC, with Nightjar.',
    file: 'Download the Windows file here',
  },

  steps: { heading: 'From the download to your first game', lead: 'Three steps at the PC, three on the device you play on. On Linux, one line does the first two. On a Mac, start with the Mac guide, then go on with step 3.' },

  open: {
    title: 'Open the file',
    text: [`Double-click the file, and setup opens. It’s signed by <b>${signer}</b>.`],
    picture: `The setup file, with Rubylight’s ruby on it. A paper tag hangs from it: signed by ${signer}.`,
    tag: 'Signed by',
    asks: 'Windows asks first?',
    answer: [
      'Choose <b>More info</b>. The name of the publisher tells you that it’s the real file. Then choose <b>Run anyway</b>.',
      'Windows asks once more whether the app may make changes, and shows the same name. Choose <b>Yes</b>.',
    ],
    small:
      'The blue window comes with new versions, until enough people have installed them. If your browser holds the file back, you can keep it: in Edge, that’s under the three dots beside the download.',
    window: `What Windows shows then: “Windows protected your PC”, with ${signer} as the publisher and the button “Run anyway”.`,
    note: 'Check this name',
    dialog: {
      title: 'Windows protected your PC',
      text: 'Microsoft Defender SmartScreen prevented an unrecognized app from starting. Running this app might put your PC at risk.',
      app: 'App:',
      publisher: 'Publisher:',
      run: 'Run anyway',
      dont: 'Don’t run',
    },
  },

  setup: {
    title: 'Let setup do the rest',
    text: ['Choose <b>Install Rubylight</b>. The defaults fit.'],
    adds: 'What does it add to your PC?',
    small:
      'A virtual display, a virtual controller, a firewall rule, and a service that starts Rubylight with Windows. Before it begins, setup names the certificates that come with them.',
    more: 'Want to decide more?',
    options: 'Choose <b>Options…</b> in setup:',
    questions: [
      { says: 'Install the virtual gamepad driver for controllers', means: 'With it, you play with a controller. The box is checked already.' },
      { says: 'Install USB audio and haptics support', means: 'For your microphone without Steam, and for fine vibration and sound on a DualSense or Steam Deck.' },
      { says: 'Turn on Wake-on-LAN', means: 'Your device wakes the PC over its network cable, so you can start from the sofa.' },
    ],
  },

  change: {
    title: 'Already have Sunshine, Apollo or Vibepollo on this PC?',
    text: 'Setup asks first, and both answers are fine.',
    says: 'In setup:',
    replace: {
      button: 'Replace Sunshine (uninstalls it)',
      title: 'Replace it',
      text: 'Your settings, games and paired devices come along, and the old program is uninstalled.',
      small: 'You sign in with the name and password you had there.',
    },
    keep: {
      button: 'Keep Sunshine and install alongside',
      title: 'Try it alongside',
      text: 'The old program stays as it is. The devices you pair find Rubylight as “<i>name of your PC</i> (Rubylight)”.',
      small: 'Its settings page is then at https://localhost:48590, or at the address setup shows.',
    },
  },

  account: {
    title: 'Choose a password for this PC',
    text: [
      'Setup ends with <b>Open Rubylight Console</b>. That opens Rubylight’s settings page, on this PC at <b>https://localhost:47990</b>.',
      'Choose a password of at least 8 characters and press <b>Create account</b>. The account stays on this PC.',
    ],
    small: 'Set this up on the PC itself. If you forget the password later, choose “Forgot password?” on the sign-in page.',
  },

  device: {
    title: 'Get Nightjar',
    titleApple: 'Get Moonlight',
    camera: 'Point your phone’s camera at the code, or open this address on the device you want to play on:',
    own: 'Right here, for this device.',
    open: 'For any other device, open this address there:',
    code: 'QR code with the address of the Nightjar page',
    all: 'All devices',
    moonlight: 'Already playing with Moonlight? It works with Rubylight, too.',
    more: 'More about this',
  },

  pair: {
    title: 'Pair the two',
    text: ['On the same network, your device finds the PC automatically.'],
    ways: 'How you pair them',
    scan: {
      title: 'With the camera',
      for: 'Android, iPhone and iPad',
      text: 'In Rubylight, choose <b>Devices → Pair a device</b>. In Nightjar, choose <b>Add PC → Scan QR code</b>. The code works once, for three minutes.',
    },
    pin: {
      title: 'With four digits',
      for: 'TVs, computers and Moonlight',
      text: 'Choose the PC on your device, and it shows four digits. Enter them in Rubylight, beside the name of the device, and press <b>Approve</b>.',
    },
  },

  play: {
    title: 'Play',
    text: [
      'Your installed games are already there, with their covers. Choose one: it starts on your PC, and you play it where you are.',
      '<b>Leave</b> keeps it running on the PC, <b>Pause</b> holds a supported game, and <b>Quit game</b> closes it.',
    ],
    small: 'On Wi-Fi, Auto adjusts the bitrate to your connection as you play.',
  },

  dark: {
    title: 'You play. Your desk goes dark.',
    text: 'The moment you play somewhere else, the PC’s monitors go dark. Afterwards they come back, arranged as before.',
    picture: 'A paper house, cut open. In one room the PC is running, in the other somebody plays its game on the television.',
    where: 'Someone still working there? On the settings page, choose',
    path: ['Settings', 'Quick settings', 'Monitors while streaming', 'Stay on'],
    then: 'and then <b>Save changes</b>.',
    setting: 'Monitors while streaming',
    off: 'Turn off',
    on: 'Stay on',
  },

  end: {
    title: 'Now pick your screen.',
    lead: 'Rubylight goes on the PC. Then you play wherever there’s a screen.',
    picture: 'The paper house once more, with a light in every room and somebody playing in each of them.',
    nightjar: 'Get Nightjar',
    help: 'Help with your first game',
    rooms: { living: 'TV', bed: 'Phone, handheld', kitchen: 'Laptop' },
  },

  files: {
    title: 'About the file',
    file: 'File',
    signer: 'Signed by',
    check: 'Checksums',
    source: 'Source code',
    licence: 'GPL-3.0',
    other: 'Portable version, older versions and how to check a download',
  },
}

/** The help search still asks step 2 for the program file's old name (docs/answers.ts); the guides have it now. */
export type PcText = typeof en

const de: PcText = {
  title: 'Rubylight für Windows, Mac und Linux: Spiele im ganzen Haus',
  description:
    'Rubylight kostenlos für Windows, Mac und Linux. Spiel deine Spiele auf jedem Bildschirm, mit bis zu 8K und 500 fps, HDR, Surround-Ton und jedem Controller.',
  heading: 'Der Rechner, auf dem das ganze Haus spielt.',
  lead: 'Installiere Rubylight einmal, und deine Spiele sind auf jedem Bildschirm, in bis zu 8K und HDR, mit dem Controller, den du hast.',
  picture: 'Ein aufgeschnittenes Papierhaus. Unter dem Dach leuchtet der PC, und in jedem Zimmer spielt jemand.',

  windows: { get: 'Rubylight für Windows herunterladen', free: 'Kostenlos, ohne Werbung und ohne Registrierung.', signed: 'Signiert von' },
  fits: [
    { title: 'Windows 10 und 11', text: 'Mit Radeon-, GeForce- oder Intel-Grafik.', link: 'Deine Karte finden' },
    { title: 'Linux', text: 'Ubuntu, Debian, Fedora, openSUSE, Arch oder SteamOS: Eine Zeile installiert es.', link: 'Zur Zeile', card: 'mac-linux' },
    { title: 'Mac', text: 'Apple-Chip und macOS ab 13.', link: 'Mac einrichten', card: 'mac-pc' },
    { title: 'Windows 11 ab 23H2', text: 'Jedes Gerät bekommt ein Display nach Maß, und die Monitore am PC bleiben dunkel, solange du spielst.' },
    {
      title: 'Windows Pro, Education oder Enterprise',
      text: 'Ein eigener Windows-Desktop zum Arbeiten, oder ein Spiel im Hintergrund, während du den PC benutzt.',
    },
  ],
  phone: {
    one: 'Auf deinem PC oder Mac: Rubylight',
    send: 'Link senden',
    copy: 'Link kopieren',
    copied: 'Link kopiert',
    or: 'Oder öffne dort diese Adresse:',
    there: 'Öffne dort diese Adresse:',
    share: 'Auf dem PC oder Mac mit deinen Spielen öffnen.',
    two: 'Auf diesem Gerät: Nightjar',
    twoApple: 'Auf diesem Gerät: Moonlight',
    already: 'Läuft auf deinem PC schon Sunshine, Apollo oder Vibepollo? Damit funktioniert Nightjar auch.',
    next: 'So geht’s weiter',
  },
  linux: {
    get: 'Rubylight für Linux',
    line: 'Kopier diese Zeile in ein Terminal.',
    then: 'Sie findet das Paket für dein Linux und öffnet Rubylight im Browser. Der warnt einmal, weil die Seite von deinem eigenen PC kommt: Wähl „Erweitert“ und dann „Weiter“ oder „Fortfahren“. Danach geht es unten mit Schritt 3 weiter.',
    guide: 'Mehr dazu (Englisch)',
    play: 'Deine Spiele sind auf einem anderen PC?',
    nightjar: 'Nightjar für Linux holen',
  },
  other: {
    needs: 'Rubylight kommt auf den Rechner mit deinen Spielen, mit Windows, macOS oder Linux.',
    arm: 'Rubylight kommt auf einen PC mit einem Prozessor von Intel oder AMD.',
    there: 'Öffne dort rubylight.de/pc.',
    mac: 'Streame mit Rubylight von diesem Mac, oder spiel darauf mit Nightjar.',
    deck: 'Und auf diesem Steam Deck kannst du spielen, mit Nightjar.',
    steamos: 'Rubylight gibt es auch für SteamOS ab 3.8. Dann streamst du die Spiele von dort auf deine anderen Bildschirme.',
    line: 'Zur Zeile',
    here: 'Und auf diesem PC kannst du spielen, mit Nightjar.',
    file: 'Die Windows-Datei hier herunterladen',
  },

  steps: { heading: 'Vom Download bis zum ersten Spiel', lead: 'Drei Schritte am PC, drei auf dem Gerät, auf dem du spielst. Unter Linux erledigt eine Zeile die ersten zwei. Am Mac folgst du zuerst der Mac-Anleitung und machst bei Schritt 3 weiter.' },

  open: {
    title: 'Öffne die Datei',
    text: [`Ein Doppelklick auf die Datei, und das Setup geht auf. Signiert ist sie von <b>${signer}</b>.`],
    picture: `Die Setup-Datei mit dem Rubin von Rubylight. Daran hängt ein Schild aus Papier: Signiert von ${signer}.`,
    tag: 'Signiert von',
    asks: 'Windows fragt erst nach?',
    answer: [
      'Klick auf <b>Weitere Informationen</b>. Am Namen des Herausgebers erkennst du die echte Datei. Dann klickst du auf <b>Trotzdem ausführen</b>.',
      'Danach fragt Windows, ob die App Änderungen an deinem Gerät vornehmen darf, und zeigt denselben Namen. Klick auf <b>Ja</b>.',
    ],
    small:
      'Das blaue Fenster kommt bei neuen Versionen, bis genug Leute sie installiert haben. Hält dein Browser die Datei zurück, kannst du sie behalten: In Edge geht das über die drei Punkte neben dem Download.',
    window: `Was Windows dann zeigt: „Der Computer wurde durch Windows geschützt“, mit ${signer} als Herausgeber und der Schaltfläche „Trotzdem ausführen“.`,
    note: 'Auf diesen Namen achten',
    dialog: {
      title: 'Der Computer wurde durch Windows geschützt',
      text: 'Von Microsoft Defender SmartScreen wurde der Start einer unbekannten App verhindert. Die Ausführung dieser App stellt u. U. ein Risiko für den PC dar.',
      app: 'App:',
      publisher: 'Herausgeber:',
      run: 'Trotzdem ausführen',
      dont: 'Nicht ausführen',
    },
  },

  setup: {
    title: 'Lass das Setup machen',
    text: ['Klick auf <b lang="en">Install Rubylight</b>. Die Vorgaben passen.'],
    adds: 'Was kommt damit auf deinen PC?',
    small:
      'Ein virtuelles Display, ein virtueller Controller, eine Firewallregel und ein Dienst, der Rubylight mit Windows startet. Bevor es losgeht, nennt das Setup die Zertifikate, die dazukommen.',
    more: 'Du willst mehr festlegen?',
    options: 'Klick im Setup auf <b lang="en">Options…</b>. Es spricht Englisch:',
    questions: [
      { says: 'Install the virtual gamepad driver for controllers', means: 'Damit spielst du mit einem Controller. Das Häkchen ist schon gesetzt.' },
      { says: 'Install USB audio and haptics support', means: 'Für dein Mikrofon ohne Steam und für die feine Vibration und den Ton von DualSense und Steam Deck.' },
      { says: 'Turn on Wake-on-LAN', means: 'Dein Gerät weckt den PC über sein Netzwerkkabel, und du startest vom Sofa aus.' },
    ],
  },

  change: {
    title: 'Hast du auf diesem PC schon Sunshine, Apollo oder Vibepollo?',
    text: 'Das Setup fragt vorher, und beide Antworten sind in Ordnung.',
    says: 'Im Setup:',
    replace: {
      button: 'Replace Sunshine (uninstalls it)',
      title: 'Ersetzen',
      text: 'Deine Einstellungen, Spiele und gekoppelten Geräte ziehen mit um, und das alte Programm wird deinstalliert.',
      small: 'Du meldest dich mit dem Namen und Passwort aus dem alten Programm an.',
    },
    keep: {
      button: 'Keep Sunshine and install alongside',
      title: 'Daneben ausprobieren',
      text: 'Das alte Programm bleibt, wie es ist. Die Geräte, die du koppelst, finden Rubylight als „<i>Name deines PCs</i> (Rubylight)“.',
      small: 'Die Einstellungsseite steht dann unter https://localhost:48590 oder unter der Adresse, die das Setup nennt.',
    },
  },

  account: {
    title: 'Leg ein Passwort für diesen PC fest',
    text: [
      'Am Ende klickst du auf <b lang="en">Open Rubylight Console</b>. Das öffnet die Einstellungsseite von Rubylight, auf diesem PC unter <b>https://localhost:47990</b>.',
      'Wähl ein Passwort mit mindestens 8 Zeichen und drück <b>Konto anlegen</b>. Das Konto bleibt auf diesem PC.',
    ],
    small: 'Richte das Konto am PC selbst ein. Wenn du das Passwort später vergisst, wähl bei der Anmeldung „Passwort vergessen?“.',
  },

  device: {
    title: 'Hol dir Nightjar',
    titleApple: 'Hol dir Moonlight',
    camera: 'Halte die Kamera deines Handys auf den Code oder öffne diese Adresse auf dem Gerät, auf dem du spielen willst:',
    own: 'Gleich hier, für dieses Gerät.',
    open: 'Für jedes andere Gerät öffnest du dort diese Adresse:',
    code: 'QR-Code mit der Adresse der Nightjar-Seite',
    all: 'Alle Geräte',
    moonlight: 'Du spielst schon mit Moonlight? Das funktioniert mit Rubylight auch.',
    more: 'Mehr dazu',
  },

  pair: {
    title: 'Kopple die beiden',
    text: ['Im selben Netzwerk findet dein Gerät den PC von selbst.'],
    ways: 'Wie du sie koppelst',
    scan: {
      title: 'Mit der Kamera',
      for: 'Android, iPhone und iPad',
      text: 'Wähl in Rubylight <b>Geräte → Gerät koppeln</b>. Tippe in Nightjar auf <b>PC hinzufügen → QR-Code scannen</b>. Der Code gilt einmal und drei Minuten lang.',
    },
    pin: {
      title: 'Mit vier Ziffern',
      for: 'Fernseher, Computer und Moonlight',
      text: 'Wähl auf dem Gerät deinen PC aus, und es zeigt vier Ziffern. Gib sie in Rubylight neben dem Namen des Geräts ein und drück <b>Zulassen</b>.',
    },
  },

  play: {
    title: 'Spiel los',
    text: [
      'Deine installierten Spiele sind schon da, mit ihren Covern. Wähl eins aus: Es startet auf deinem PC, und du spielst es dort, wo du bist.',
      '<b>Verlassen</b> lässt es auf dem PC weiterlaufen, <b>Pausieren</b> hält ein unterstütztes Spiel an, und <b>Spiel beenden</b> schließt es.',
    ],
    small: 'Im WLAN passt „Auto“ die Bitrate beim Spielen an deine Verbindung an.',
  },

  dark: {
    title: 'Du spielst. Am Schreibtisch wird es dunkel.',
    text: 'Sobald du woanders spielst, werden die Monitore am PC dunkel. Danach sind sie wieder da, angeordnet wie vorher.',
    picture: 'Ein aufgeschnittenes Haus aus Papier. In einem Zimmer läuft der PC, im anderen spielt jemand sein Spiel am Fernseher.',
    where: 'Dort arbeitet noch jemand? Dann wähl auf der Einstellungsseite',
    path: ['Einstellungen', 'Schnelleinstellungen', 'Monitore beim Streamen', 'An lassen'],
    then: 'und danach <b>Änderungen speichern</b>.',
    setting: 'Monitore beim Streamen',
    off: 'Ausschalten',
    on: 'An lassen',
  },

  end: {
    title: 'Jetzt such dir deinen Bildschirm aus.',
    lead: 'Rubylight kommt auf den PC. Danach spielst du überall, wo ein Bildschirm ist.',
    picture: 'Noch einmal das Haus aus Papier: In jedem Zimmer brennt Licht, und überall spielt jemand.',
    nightjar: 'Nightjar holen',
    help: 'Hilfe beim Einrichten (Englisch)',
    rooms: { living: 'Fernseher', bed: 'Handy, Handheld', kitchen: 'Laptop' },
  },

  files: {
    title: 'Mehr zur Datei',
    file: 'Datei',
    signer: 'Signiert von',
    check: 'Prüfsummen',
    source: 'Quellcode',
    licence: 'GPL-3.0',
    other: 'Portable Version, ältere Versionen und wie du einen Download prüfst',
  },
}

export const pcText: Record<Lang, PcText> = { en, de }
