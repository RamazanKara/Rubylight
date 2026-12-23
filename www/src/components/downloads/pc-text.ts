/** The words of /pc/ and /de/pc/: what the PC gives, then the way to the first game. Buttons and settings are quoted
 *  exactly as Windows, setup and the settings page show them. What a feature is called and does stands in
 *  data/features.ts. */

import type { Lang } from '../../i18n/routes.ts'

export const signer = 'Open Source Developer Ramazan Kara'

/** Eight things the PC does for every device in the house, each in a little room of its own. */
export const wall = {
  title: { en: 'Install it once. Get all of this.', de: 'Einmal installiert, alles dabei.' },
  lead: {
    en: 'Rubylight starts with Windows and works in the background, while you sit wherever you like.',
    de: 'Rubylight startet mit Windows und arbeitet im Hintergrund. Du sitzt, wo du willst.',
  },
  features: ['hdr', 'workstation', 'power', 'monitors-back', 'split-screen', 'steam-accounts', 'backup', 'own-screen'],
}

/** The settings page, with three features beside its picture. */
export const glance = {
  title: { en: 'Everything at a glance, in your browser.', de: 'Alles auf einen Blick, im Browser.' },
  features: ['stream-details', 'settings-page', 'device-rights'],
}

const en = {
  title: 'Rubylight for Windows: your PC games on every screen',
  description: 'Get Rubylight free for Windows 10 and 11, and play your PC games on every screen you own: up to 8K and 500 fps, HDR, surround sound and any controller.',
  heading: 'The PC your whole house plays on.',
  lead: 'Install Rubylight once, and your games are on every screen: in up to 8K and HDR, with surround sound and the controller you already have.',
  picture: 'A paper house, cut open. The PC glows in the attic, and somebody plays in every room.',

  windows: { get: 'Download Rubylight for Windows', free: 'Free, without ads and without sign-up.', signed: 'Signed by' },
  /** Near the download and nowhere else: which Windows gives you what. */
  fits: [
    { title: 'Windows 10 and 11', text: 'With Radeon, GeForce or Intel graphics.', link: 'Find your card' },
    { title: 'Windows 11, from 23H2 on', text: 'Every device gets a display made for it, and the PC’s own monitors go dark while you play.' },
    { title: 'Windows Pro, Education or Enterprise', text: 'You work on a Windows desktop of your own while somebody else plays at the PC.' },
  ],
  phone: {
    one: 'On your PC: Rubylight',
    send: 'Send the link to my PC',
    copy: 'Copy the link for my PC',
    copied: 'Link copied',
    or: 'Or open this address there:',
    there: 'Open this address there:',
    share: 'Open this on the PC with your games.',
    two: 'On this device: Nightjar',
    twoApple: 'On this device: Moonlight',
    already: 'Sunshine, Apollo or Vibepollo already running on your PC? Nightjar works with them, too.',
    next: 'What comes next',
  },
  other: {
    needs: 'Rubylight goes on the Windows PC with your games.',
    arm: 'Rubylight goes on a Windows PC with an Intel or AMD processor.',
    there: 'Open rubylight.de/pc there.',
    mac: 'And you can play on this Mac, with Nightjar.',
    linux: 'And you can play on this computer, with Nightjar.',
    deck: 'And you can play on this Steam Deck, with Nightjar.',
    here: 'And you can play on this PC, with Nightjar.',
    file: 'Download the Windows file here',
  },

  steps: { heading: 'From the download to your first game', lead: 'Three steps at the PC, then three with the device you play on.' },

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
    text: ['Choose <b>Next</b>: the defaults fit. After that, your games are ready for every screen in the house.'],
    small:
      'Setup adds a virtual display, a virtual controller, a firewall rule, and a service that starts Rubylight with Windows. Before it begins, it names the certificates that come with them.',
    picture: 'Setup’s first window: “Install Rubylight”, with the install folder, a box for the virtual controller’s driver and the button “Next”.',
    asks: 'What it asks',
    questions: [
      { says: 'Install the virtual gamepad driver for controllers', means: 'With it, you play with a controller. The box is checked already.' },
      { says: 'Install USB audio and haptics support', means: 'For the fine vibration and the sound of a DualSense or Steam Deck.' },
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
      text: 'Your settings, games and paired devices come along, and the old program is uninstalled. Your devices stay paired.',
      small: 'You sign in with the name and password you had there.',
    },
    keep: {
      button: 'Keep Sunshine and install alongside',
      title: 'Try it alongside',
      text: 'The old program stays as it is. You pair the devices you want to try Rubylight on, and they find it as “<i>name of your PC</i> (Rubylight)”.',
      small: 'Its settings page is then at https://localhost:48590, or at the address setup shows.',
    },
  },

  account: {
    title: 'Choose a name and a password',
    text: [
      'Setup ends with <b>Open Rubylight Console</b>. That opens Rubylight’s settings page, on this PC at <b>https://localhost:47990</b>.',
      'The name and password protect that page, and both stay on this PC, with no sign-up anywhere.',
    ],
    small: 'Do this at the PC itself. From then on, the page opens on your phone as well, anywhere on your home network.',
    picture: 'Rubylight’s settings page on the first visit: “Set up Rubylight”, with fields for a username and a password.',
    form: {
      title: 'Set up Rubylight',
      text: 'Choose a username and password for this PC. Then pair a device and play.',
      name: 'Username',
      password: 'Password',
      hint: 'At least 8 characters.',
      again: 'Confirm password',
      button: 'Create account',
    },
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
      text: 'The settings page shows a code. In Nightjar, choose <b>Add PC</b>, then <b>Scan QR code</b>. The code works once, for three minutes.',
      picture: 'The settings page shows a QR code, and a phone with Nightjar scans it.',
    },
    pin: {
      title: 'With four digits',
      for: 'TVs, computers and Moonlight',
      text: 'Choose your PC on the device. It shows a PIN, and you enter that on the settings page under <b>Devices</b>.',
      picture: 'A television shows a four-digit PIN, and the same digits are entered on the settings page.',
    },
    screen: {
      drawn: 'This is a picture. The real code is on your PC’s settings page.',
      scan: 'Scan with Nightjar',
      once: 'Works once, for 2:43.',
      pin: 'PIN',
      device: 'Bedroom TV',
      asked: 'Requested 6 s ago',
      approve: 'Approve',
    },
  },

  play: {
    title: 'Play',
    text: [
      'Your installed games from Steam, Epic, GOG, Xbox and others are already there, with their covers. Choose one: it starts on your PC, and you play it where you are.',
      '<b>Disconnect</b> leaves the game running on the PC, so you can continue later or on another device. <b>Quit game</b> closes it.',
    ],
    small: 'A good start on Wi-Fi is 1080p at 60 fps. Then turn it up.',
    picture: 'The same game from the PC, on a television and on a handheld in front of it.',
  },

  dark: {
    title: 'You play. Your desk goes dark.',
    text: 'The moment you play somewhere else, the PC’s monitors go dark. Afterwards they come back, arranged as before.',
    picture: 'A paper house, cut open. In one room the PC is running, in the other somebody plays its game on the television.',
    where: 'Someone still working there? On the settings page, choose',
    path: ['Settings', 'Essentials', 'Monitors while streaming', 'Stay on'],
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
  title: 'Rubylight für Windows: deine PC-Spiele auf jedem Bildschirm',
  description:
    'Rubylight kostenlos für Windows 10 und 11: Spiel deine PC-Spiele auf jedem Bildschirm, mit bis zu 8K und 500 fps, HDR, Surround-Ton und jedem Controller.',
  heading: 'Der PC, auf dem das ganze Haus spielt.',
  lead: 'Installiere Rubylight einmal, und deine Spiele sind auf jedem Bildschirm: in bis zu 8K und HDR, mit Surround-Ton und dem Controller, den du schon hast.',
  picture: 'Ein aufgeschnittenes Papierhaus. Unter dem Dach leuchtet der PC, und in jedem Zimmer spielt jemand.',

  windows: { get: 'Rubylight für Windows herunterladen', free: 'Kostenlos, ohne Werbung und ohne Registrierung.', signed: 'Signiert von' },
  fits: [
    { title: 'Windows 10 und 11', text: 'Mit Radeon-, GeForce- oder Intel-Grafik.', link: 'Deine Karte finden' },
    { title: 'Windows 11 ab 23H2', text: 'Jedes Gerät bekommt ein Display nach Maß, und die Monitore am PC bleiben dunkel, solange du spielst.' },
    { title: 'Windows Pro, Education oder Enterprise', text: 'Du arbeitest an deinem eigenen Windows-Desktop, während am PC jemand anders spielt.' },
  ],
  phone: {
    one: 'Auf deinem PC: Rubylight',
    send: 'Link an meinen PC senden',
    copy: 'Link für meinen PC kopieren',
    copied: 'Link kopiert',
    or: 'Oder öffne dort diese Adresse:',
    there: 'Öffne dort diese Adresse:',
    share: 'Auf dem PC mit deinen Spielen öffnen.',
    two: 'Auf diesem Gerät: Nightjar',
    twoApple: 'Auf diesem Gerät: Moonlight',
    already: 'Läuft auf deinem PC schon Sunshine, Apollo oder Vibepollo? Damit funktioniert Nightjar auch.',
    next: 'So geht’s weiter',
  },
  other: {
    needs: 'Rubylight kommt auf den Windows-PC mit deinen Spielen.',
    arm: 'Rubylight kommt auf einen Windows-PC mit einem Prozessor von Intel oder AMD.',
    there: 'Öffne dort rubylight.de/pc.',
    mac: 'Und auf diesem Mac kannst du spielen, mit Nightjar.',
    linux: 'Und auf diesem Computer kannst du spielen, mit Nightjar.',
    deck: 'Und auf diesem Steam Deck kannst du spielen, mit Nightjar.',
    here: 'Und auf diesem PC kannst du spielen, mit Nightjar.',
    file: 'Die Windows-Datei hier herunterladen',
  },

  steps: { heading: 'Vom Download bis zum ersten Spiel', lead: 'Drei Schritte am PC, dann drei mit dem Gerät, auf dem du spielst.' },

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
    text: ['Klick auf <b lang="en">Next</b>: Die Vorgaben passen. Danach sind deine Spiele für jeden Bildschirm im Haus bereit.'],
    small:
      'Das Setup spricht Englisch. Es richtet ein virtuelles Display, einen virtuellen Controller, eine Firewallregel und einen Dienst ein, der Rubylight mit Windows startet. Bevor es losgeht, nennt es die Zertifikate, die dazukommen.',
    picture:
      'Das erste Fenster des Setups auf Englisch: „Install Rubylight“, mit dem Ordner, einem Häkchen für den Treiber des virtuellen Controllers und der Schaltfläche „Next“.',
    asks: 'Was es fragt',
    questions: [
      { says: 'Install the virtual gamepad driver for controllers', means: 'Damit spielst du mit einem Controller. Das Häkchen ist schon gesetzt.' },
      { says: 'Install USB audio and haptics support', means: 'Für die feine Vibration und den Ton von DualSense und Steam Deck.' },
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
      text: 'Deine Einstellungen, Spiele und gekoppelten Geräte ziehen mit um, und das alte Programm wird deinstalliert. Deine Geräte bleiben gekoppelt.',
      small: 'Du meldest dich mit dem Namen und Passwort aus dem alten Programm an.',
    },
    keep: {
      button: 'Keep Sunshine and install alongside',
      title: 'Daneben ausprobieren',
      text: 'Das alte Programm bleibt, wie es ist. Du koppelst die Geräte, auf denen du Rubylight ausprobieren willst, und sie finden es als „<i>Name deines PCs</i> (Rubylight)“.',
      small: 'Die Einstellungsseite steht dann unter https://localhost:48590 oder unter der Adresse, die das Setup nennt.',
    },
  },

  account: {
    title: 'Wähl Name und Passwort',
    text: [
      'Am Ende klickst du auf <b lang="en">Open Rubylight Console</b>. Das öffnet die Einstellungsseite von Rubylight, auf diesem PC unter <b>https://localhost:47990</b>.',
      'Name und Passwort schützen diese Seite, und beides bleibt auf diesem PC, ganz ohne Registrierung.',
    ],
    small: 'Das machst du am PC selbst. Danach geht die Seite auch auf deinem Handy auf, überall in deinem Heimnetz.',
    picture: 'Die Einstellungsseite von Rubylight beim ersten Besuch: „Rubylight einrichten“, mit Feldern für Benutzername und Passwort.',
    form: {
      title: 'Rubylight einrichten',
      text: 'Wähl Benutzername und Passwort für diesen PC. Danach koppelst du ein Gerät und spielst los.',
      name: 'Benutzername',
      password: 'Passwort',
      hint: 'Mindestens 8 Zeichen.',
      again: 'Passwort bestätigen',
      button: 'Konto anlegen',
    },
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
      text: 'Die Einstellungsseite zeigt einen Code. Tippe in Nightjar auf <b>PC hinzufügen</b> und dann auf <b>QR-Code scannen</b>. Der Code gilt einmal und drei Minuten lang.',
      picture: 'Die Einstellungsseite zeigt einen QR-Code, und ein Handy mit Nightjar scannt ihn.',
    },
    pin: {
      title: 'Mit vier Ziffern',
      for: 'Fernseher, Computer und Moonlight',
      text: 'Wähl auf dem Gerät deinen PC aus. Es zeigt eine PIN, und die gibst du auf der Einstellungsseite unter <b>Geräte</b> ein.',
      picture: 'Ein Fernseher zeigt eine vierstellige PIN, und dieselben Ziffern stehen auf der Einstellungsseite.',
    },
    screen: {
      drawn: 'Das ist ein Bild. Der echte Code steht auf der Einstellungsseite deines PCs.',
      scan: 'Mit Nightjar scannen',
      once: 'Gilt einmal, noch 2:43.',
      pin: 'PIN',
      device: 'Fernseher im Schlafzimmer',
      asked: 'Vor 6 s angefragt',
      approve: 'Zulassen',
    },
  },

  play: {
    title: 'Spiel los',
    text: [
      'Deine installierten Spiele von Steam, Epic, GOG, Xbox und anderen sind schon da, mit ihren Covern. Wähl eins aus: Es startet auf deinem PC, und du spielst es dort, wo du bist.',
      '<b>Trennen</b> lässt das Spiel auf dem PC weiterlaufen, und du spielst später oder auf einem anderen Gerät weiter. <b>Spiel beenden</b> schließt es.',
    ],
    small: 'Ein guter Anfang im WLAN sind 1080p mit 60 Bildern pro Sekunde. Dann dreh auf.',
    picture: 'Dasselbe Spiel vom PC, auf einem Fernseher und auf einem Handheld davor.',
  },

  dark: {
    title: 'Du spielst. Am Schreibtisch wird es dunkel.',
    text: 'Sobald du woanders spielst, werden die Monitore am PC dunkel. Danach sind sie wieder da, angeordnet wie vorher.',
    picture: 'Ein aufgeschnittenes Haus aus Papier. In einem Zimmer läuft der PC, im anderen spielt jemand sein Spiel am Fernseher.',
    where: 'Dort arbeitet noch jemand? Dann wähl auf der Einstellungsseite',
    path: ['Einstellungen', 'Grundlagen', 'Monitore beim Streamen', 'An lassen'],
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
