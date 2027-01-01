/** The home page's words after the black part: the rooms with the apps, the wall of features, what players say, switching, one's own PC and
 *  screen, who makes this, questions, and the morning. An answer says what works; what to do for it stands behind its link.
 *  docs/, client/docs/ and README.md are the sources. */

import type { Area } from '../../data/features.ts'
import { ready, said } from '../../data/one.ts'
import type { Room } from '../../data/scenes.ts'
import type { Text } from '../../data/text.ts'
import type { Route } from '../../i18n/routes.ts'

/** A link inside this site: a guide with an anchor, or a page. */
export interface Way {
  text: Text
  guide?: string
  route?: Route
  anchor?: string
}

/** Seven rooms with the real apps in them (data/scenes.ts), each about one part of /features/. Two of them are upright: the
 *  ones with a phone in front. */
export const inside = {
  title: { en: 'What you’ll see', de: 'So sieht es aus' },
  lead: {
    en: 'One app on every device, made for controller, remote, mouse and finger.',
    de: 'Eine App auf jedem Gerät, gemacht für Controller, Fernbedienung, Maus und Finger.',
  },
  rooms: [
    {
      scene: 'picture',
      shape: 'wide',
      name: { en: 'Made for your screen', de: 'Gemacht für deinen Bildschirm' },
      text: { en: 'Up to 8K, up to 500 fps, in HDR. You set it right over the game.', de: 'Bis zu 8K, bis zu 500 fps, in HDR. Du stellst es direkt über dem Spiel ein.' },
    },
    {
      scene: 'playing',
      shape: 'upright',
      pair: true,
      name: { en: 'Stop here, go on there', de: 'Hier Pause, dort weiter' },
      text: { en: 'The game waits on the PC.', de: 'Das Spiel wartet auf dem PC.' },
    },
    {
      scene: 'yours',
      shape: 'upright',
      pair: true,
      name: { en: 'Looks the way you like', de: 'Sieht aus, wie du willst' },
      text: { en: 'Five more looks to pick from.', de: 'Fünf weitere Designs zur Wahl.' },
    },
    {
      scene: 'games',
      shape: 'wide',
      name: { en: 'Your launchers, one library', de: 'Deine Launcher, eine Bibliothek' },
      text: { en: 'Steam, Epic Games, GOG, Xbox and your emulators, each game with its cover.', de: 'Steam, Epic Games, GOG, Xbox und deine Emulatoren, jedes Spiel mit seinem Cover.' },
    },
    {
      scene: 'sound',
      name: { en: 'Surround, and quiet at night', de: 'Surround, und nachts leise' },
      text: { en: 'Your microphone comes along.', de: 'Dein Mikrofon kommt mit.' },
    },
    {
      scene: 'together',
      name: { en: 'Two games on one TV', de: 'Zwei Spiele auf einem Fernseher' },
      text: { en: 'Or friends join in the browser.', de: 'Oder Freunde spielen im Browser mit.' },
    },
    {
      scene: 'controls',
      across: true,
      name: { en: 'Everything your controller has', de: 'Alles, was dein Controller hat' },
      text: { en: 'Gyro, touchpad, adaptive triggers.', de: 'Gyro, Touchpad, adaptive Trigger.' },
    },
  ] satisfies (Room & { scene: Area })[],
  more: { en: 'More about Nightjar', de: 'Mehr über Nightjar' },
}

/** Twelve features, each with an object of its own (src/assets/boxes, made by scene/boxes.py). Their words come from
 *  data/features.ts. */
export const wall = {
  title: { en: 'There’s a lot more inside.', de: 'Da steckt noch viel mehr drin.' },
  lead: { en: 'Twelve of {n} features, each in its own little room.', de: 'Zwölf von {n} Funktionen, jede in ihrem eigenen kleinen Zimmer.' },
  features: ['dualsense', 'clips', 'steam-accounts', 'continue-here', 'surround', 'files', 'control-center', 'suspend', 'stream-doctor', 'gyro', 'internet', 'frame-warp'],
}

/** Said in public and collected in the two READMEs, word for word: the three letters, then the short notes. On the German
 *  page the German words are the large ones, and the player's own stand below them. */
export const voices = {
  title: { en: 'What players say', de: 'Was Spieler sagen' },
  lead: { en: 'Word for word, from GitHub and Reddit.', de: 'Von GitHub und Reddit. Unter jeder Übersetzung steht das Original.' },
  letters: [
    {
      // client/README.md:331
      words: 'Nightjar is currently my favourite Android client. I really love its modern, clean UI. It feels great to use!',
      de: 'Nightjar ist gerade meine liebste App auf Android. Ich liebe die moderne, aufgeräumte Oberfläche. Es fühlt sich großartig an.',
      who: 'daniel7277',
    },
    {
      // README.md:329
      words: 'My Xbox Series X streaming at 4K120 HEVC HDR has been extremely stable.',
      de: 'Das Streamen auf meine Xbox Series\u00a0X in 4K120 mit HEVC und HDR läuft extrem stabil.',
      who: 'j-scrizz',
    },
    {
      // client/README.md:332
      words: 'The integrated library, session controls, and host-aware options make it feel like a complete console experience.',
      de: 'Mit der eingebauten Bibliothek, der Steuerung im Spiel und den Optionen für den PC fühlt es sich an wie eine richtige Konsole.',
      who: 'tylerlane',
    },
  ],
  notes: [
    // README.md:335
    { words: 'stream is running flawlessly.', de: 'Der Stream läuft einwandfrei.', who: 'SirvanD' },
    // client/README.md:335
    { words: 'the vrr works wonders', de: 'VRR wirkt Wunder', who: 'u/Potential_Sorbet1809' },
    // client/README.md:334
    { words: 'I really like your modern on-screen controller design.', de: 'Die modernen Bildschirmtasten gefallen mir richtig gut.', who: 'magicwand9099' },
    // client/README.md:340
    { words: 'I love nightjar', de: 'Ich liebe Nightjar', who: 'ASE236-lang' },
  ],
  more: { en: 'More from players', de: 'Weitere Stimmen (Englisch)' },
}

/** What somebody gains who comes from another program: three little rooms, each with a line of its own for them. `of` is the
 *  feature it speaks of where that is another one than the room's, with a few words about it. */
interface Gain {
  name: string
  lead: Text
  rooms: { room: string; text: Text; of?: string; about?: Text }[]
  more: { text: Text; route: Route }
}
const gains: Gain[] = [
  {
    name: 'Steam Link',
    lead: {
      en: 'Leave it installed and try Rubylight right beside it. You get all of this:',
      de: 'Lass es installiert und probier Rubylight direkt daneben aus. Das alles bekommst du:',
    },
    rooms: [
      // docs/everyday-use.md:48
      {
        room: 'library',
        text: {
          en: 'Your games from Epic, GOG, Xbox and the others stand right next to the ones from Steam.',
          de: 'Deine Spiele von Epic, GOG, Xbox und den anderen stehen gleich neben denen von Steam.',
        },
      },
      // docs/picture-and-smoothness.md:27
      {
        room: 'own-screen',
        text: {
          en: 'The PC adds a screen in exactly your device’s size, from a phone to ultrawide.',
          de: 'Der PC legt einen Bildschirm in genau der Größe deines Geräts an, vom Handy bis zum Ultrawide.',
        },
      },
      // docs/multiclient.md:39-44
      {
        room: 'invite',
        text: {
          en: 'Send a link, and you are both in the same game, each with your own controller.',
          de: 'Schick einen Link, und ihr seid beide im selben Spiel, jeder mit seinem Controller.',
        },
      },
    ],
    more: { text: { en: 'How to start', de: 'So fängst du an' }, route: 'download' },
  },
  {
    name: 'Moonlight',
    lead: {
      en: 'Keep it on your devices. With Rubylight on the PC, you get this in Moonlight:',
      de: 'Behalt es auf deinen Geräten. Mit Rubylight auf dem PC bekommst du in Moonlight das:',
    },
    rooms: [
      // docs/picture-and-smoothness.md:27
      {
        room: 'own-screen',
        text: {
          en: 'The PC adds a screen in exactly your device’s resolution and refresh rate.',
          de: 'Der PC legt einen Bildschirm mit genau der Auflösung und Bildwiederholrate deines Geräts an.',
        },
      },
      // docs/features.md:104, docs/configuration.md:659-670, docs/couch-menu-design.md
      {
        room: 'control-center',
        of: 'couch-menu',
        text: { en: 'Hold L3 + R3, and a menu opens right in the picture.', de: 'Halte L3 und R3 gedrückt, und direkt im Bild öffnet sich ein Menü.' },
        about: {
          en: 'Hold L3 and R3 for a second, and Rubylight draws its menu into the running game. Go back to playing, take a break and leave the game open, or close it. It opens in every Moonlight app, and just as well with the keyboard or a finger.',
          de: 'Halte L3 und R3 eine Sekunde lang gedrückt, und Rubylight zeichnet sein Menü in das laufende Spiel. Spiel weiter, mach eine Pause und lass das Spiel offen, oder beende es. Es öffnet sich in jeder Moonlight-App, und genauso gut mit der Tastatur oder einem Finger.',
        },
      },
      // docs/everyday-use.md:48
      {
        room: 'library',
        text: {
          en: 'The games of all your launchers show up in Moonlight’s list, with their covers.',
          de: 'Die Spiele aus all deinen Launchern stehen in der Liste von Moonlight, mit ihren Covern.',
        },
      },
    ],
    more: { text: { en: 'What Nightjar adds', de: 'Was du mit Nightjar noch bekommst' }, route: 'nightjar' },
  },
]

/** For people who play with another program today: what they gain. {name} is that program. A room is one of
 *  data/rooms.ts, with a line of its own for them. */
export const switching = {
  title: { en: 'Coming from {name}?', de: 'Du kommst von {name}?' },
  today: { en: 'What you play with today', de: 'Womit du bisher spielst' },
  gains,
  /** Programs that do on the PC what Rubylight does there (docs/getting-started.md:84-98). */
  programs: ['Sunshine', 'Apollo', 'Vibepollo'],
  lead: { en: 'On Windows, setup finds {name} on your PC and asks what to do with it.', de: 'Unter Windows findet das Setup {name} auf deinem PC und fragt, was damit geschehen soll.' },
  ways: [
    {
      id: 'replace',
      name: { en: 'Replace it', de: 'Ersetzen' },
      text: {
        en: 'Rubylight brings over your settings, games and paired devices and uninstalls {name}. Your devices stay paired.',
        de: 'Rubylight übernimmt Einstellungen, Spiele und gekoppelte Geräte und deinstalliert {name}. Deine Geräte bleiben gekoppelt.',
      },
      picture: { en: 'All four devices are now tied to Rubylight.', de: 'Alle vier Geräte hängen jetzt an Rubylight.' },
    },
    {
      id: 'beside',
      name: { en: 'Try it alongside', de: 'Daneben ausprobieren' },
      text: {
        en: '{name} stays exactly as it is, and Rubylight runs right beside it on ports of its own. Pair the devices you want to try it on, and compare.',
        de: '{name} bleibt genau so, wie es ist, und Rubylight läuft mit eigenen Ports direkt daneben. Kopple die Geräte, auf denen du es ausprobieren willst, und vergleiche.',
      },
      picture: {
        en: 'All four devices stay with the old program, and one is tied to Rubylight as well.',
        de: 'Alle Geräte bleiben am alten Programm, eines hängt zusätzlich an Rubylight.',
      },
    },
  ] satisfies { id: string; name: Text; text: Text; picture: Text }[],
  way: { en: 'Replace it or try it alongside', de: 'Ersetzen oder daneben ausprobieren' },
  more: {
    text: { en: 'Both ways, step by step', de: 'Beide Wege Schritt für Schritt (Englisch)' },
    guide: 'getting-started',
    anchor: 'coming-from-another-host',
  } satisfies Way,
}

/** The sentence with one's own card and screen (components/works/Choice.astro). */
export const setup = {
  title: { en: 'Choose your PC and your screen.', de: 'Wähl deinen PC und deinen Bildschirm.' },
  steps: { en: 'Your steps', de: 'Deine Schritte' },
  more: { en: 'All cards and devices', de: 'Alle Karten und Geräte' },
} satisfies Record<string, Text>

export const maker = {
  title: { en: 'Who makes this', de: 'Wer das macht' },
  lead: {
    en: 'RamazanKara makes both apps, together with everybody who sends code, reports and translations.',
    de: 'RamazanKara macht beide Apps, zusammen mit allen, die Code, Fehlerberichte und Übersetzungen schicken.',
  },
  bench: {
    en: 'A workbench in a little paper room, with scissors, spools of red thread and a ruby on a stand. The red bird in the middle has just got its last fold.',
    de: 'Eine Werkbank in einem kleinen Zimmer aus Papier, mit Schere, Rollen aus rotem Garn und einem Rubin auf einem Ständer. Der rote Vogel in der Mitte ist gerade fertig gefaltet.',
  },
  points: [
    {
      title: { en: 'You can read all of it', de: 'Du kannst alles nachlesen' },
      text: {
        en: 'The source code is public under the GPL-3.0, and GitHub builds every release from it.',
        de: 'Der Quellcode ist öffentlich und steht unter der GPL-3.0. GitHub baut daraus jede Version.',
      },
      more: { en: 'Source code', de: 'Quellcode' },
      to: 'source',
    },
    {
      title: { en: 'It builds on the work of others', de: 'Es baut auf der Arbeit anderer auf' },
      text: {
        en: 'Rubylight began as a fork of Vibepollo, Nightjar as a fork of Moonlight Android.',
        de: 'Rubylight begann als Fork von Vibepollo, Nightjar als Fork von Moonlight Android.',
      },
      more: { en: 'Everyone who helped', de: 'Alle, die geholfen haben' },
      to: 'credits',
    },
    {
      title: { en: 'It stays between you and your PC', de: 'Es bleibt zwischen dir und deinem PC' },
      text: {
        en: 'No sign-up, no ads, no tracking. Your games go straight from your PC to your device.',
        de: 'Keine Registrierung, keine Werbung, kein Tracking. Deine Spiele gehen direkt von deinem PC auf dein Gerät.',
      },
      more: { en: 'Privacy', de: 'Datenschutz' },
      to: 'privacy',
    },
  ] satisfies { title: Text; text: Text; more: Text; to: 'source' | 'credits' | 'privacy' }[],
}

/** Each question lights up a little room beside it: a ticket for the price, an hourglass for the delay. */
export const questions = {
  title: { en: 'Questions', de: 'Fragen' },
  list: [
    {
      room: 'microphone',
      ask: { en: 'What is the difference between Rubylight and Nightjar?', de: 'Was ist der Unterschied zwischen Rubylight und Nightjar?' },
      say: {
        en: 'Rubylight is the program on your PC or Mac. It runs in the background and streams your games. Nightjar is the app on the TV, phone, handheld or computer you play on. Each one also works with others: Rubylight with Moonlight, Nightjar with Sunshine, Apollo or Vibepollo.',
        de: 'Rubylight ist das Programm auf deinem PC oder Mac. Es läuft im Hintergrund und streamt deine Spiele. Nightjar ist die App auf dem Fernseher, Handy, Handheld oder Computer, auf dem du spielst. Beide verstehen sich auch mit anderen: Rubylight mit Moonlight, Nightjar mit Sunshine, Apollo oder Vibepollo.',
      },
    },
    {
      room: 'own-screen',
      ask: { en: 'Can I stream from my Mac?', de: 'Kann ich von meinem Mac streamen?' },
      say: {
        en: 'Yes, with Apple silicon and macOS 13 or later. Your game gets a display that fits your device. Play in Nightjar, Moonlight or a browser.',
        de: 'Ja, mit Apple-Chip und macOS ab 13. Dein Spiel bekommt ein Display, das zu deinem Gerät passt. Spiel mit Nightjar, Moonlight oder im Browser.',
      },
      more: { text: { en: 'Set up your Mac', de: 'Mac einrichten (Englisch)' }, guide: 'macos' },
    },
    {
      room: 'own-screen',
      ask: { en: 'Does it run on Linux?', de: 'Läuft es auch unter Linux?' },
      say: {
        en: 'Yes, both do. One line in a terminal installs Rubylight on Ubuntu, Debian, Fedora, openSUSE, Arch or SteamOS. Nightjar plays on Linux too, also on the Steam Deck, and a Decky plugin puts Rubylight into its Quick Access.',
        de: 'Ja, beide. Eine Zeile im Terminal installiert Rubylight auf Ubuntu, Debian, Fedora, openSUSE, Arch oder SteamOS. Nightjar spielt ebenfalls unter Linux, auch auf dem Steam Deck, und ein Decky-Plugin holt Rubylight dort in den Schnellzugriff.',
      },
      more: { text: { en: 'Rubylight on Linux, step by step', de: 'Rubylight unter Linux, Schritt für Schritt (Englisch)' }, guide: 'linux-install' },
    },
    {
      room: 'library',
      ask: { en: 'Which games work?', de: 'Welche Spiele laufen damit?' },
      say: {
        en: 'Whatever runs on your PC: games from Steam, Epic Games, GOG, Xbox, EA app, Ubisoft Connect, Battle.net and the Microsoft Store, emulators with your ROMs, every other program, and the whole desktop.',
        de: 'Alles, was auf deinem PC läuft: Spiele von Steam, Epic Games, GOG, Xbox, EA app, Ubisoft Connect, Battle.net und aus dem Microsoft Store, Emulatoren mit deinen ROMs, jedes andere Programm und der ganze Desktop.',
      },
      more: { text: { en: 'Your library', de: 'Deine Bibliothek' }, route: 'features', anchor: 'games' },
    },
    {
      room: 'invite',
      ask: { en: 'What does it cost?', de: 'Was kostet es?' },
      say: {
        en: 'Nothing. Both are free and open source, without ads and without a sign-up. If you like, get Nightjar on Google Play for a small price: it updates itself there, and you support the project.',
        de: 'Nichts. Beide sind kostenlos und quelloffen, ohne Werbung und ohne Registrierung. Wenn du magst, hol dir Nightjar für einen kleinen Preis bei Google Play: Dort aktualisiert es sich von selbst, und du unterstützt das Projekt.',
      },
      more: { text: { en: 'All downloads', de: 'Alle Downloads' }, route: 'download' },
    },
    {
      room: 'power',
      ask: { en: 'Does it work with my graphics card?', de: 'Geht es mit meiner Grafikkarte?' },
      say: {
        en: 'With AMD, NVIDIA and Intel graphics, and on a Mac with Apple’s own chip. Choose yours in the sentence above and see what it can do.',
        de: 'Mit Grafik von AMD, NVIDIA und Intel, und am Mac mit dem Chip von Apple. Wähl deine oben im Satz aus und sieh, was sie kann.',
      },
      more: { text: { en: 'Every card', de: 'Alle Karten' }, route: 'works' },
    },
    {
      room: 'stream-doctor',
      ask: { en: 'Does it work with my TV?', de: 'Geht es mit meinem Fernseher?' },
      say: {
        en: 'Google TV, Android TV, Fire TV with Fire OS and LG TVs from 2018 or later get Nightjar for free. On an Apple TV you play with Moonlight from the App Store, or you install Nightjar yourself. On a Samsung TV you play right in the browser.',
        de: 'Google TV, Android TV, Fire TV mit Fire OS und LG-Fernseher ab 2018 bekommen Nightjar kostenlos. Auf dem Apple TV spielst du mit Moonlight aus dem App Store, oder du installierst Nightjar selbst. Auf einem Samsung-Fernseher spielst du direkt im Browser.',
      },
      more: { text: { en: 'Every TV, step by step', de: 'Alle Fernseher, Schritt für Schritt' }, route: 'works' },
    },
    {
      room: 'monitors-back',
      ask: { en: 'My PC has two monitors. Which one will I see?', de: 'Mein PC hat zwei Monitore. Welchen sehe ich dann?' },
      say: {
        en: 'On Windows 11, neither: Rubylight adds a screen in your device’s own size, and both monitors go dark until you’re done. When the PC streams its own monitors, you pick one in Nightjar and jump to the next while you play.',
        de: 'Unter Windows 11 keinen von beiden: Rubylight legt einen Bildschirm in genau der Größe deines Geräts an, und beide Monitore bleiben dunkel, bis du fertig bist. Streamt der PC seine eigenen Monitore, wählst du in Nightjar einen aus und springst beim Spielen zum nächsten.',
      },
      more: { text: { en: 'Displays in detail', de: 'Bildschirme im Einzelnen (Englisch)' }, guide: 'picture-and-smoothness', anchor: 'displays' },
    },
    {
      room: 'suspend',
      ask: { en: 'How much delay is there?', de: 'Wie groß ist die Verzögerung?' },
      say: {
        en: `Very little: even over Wi-Fi, a picture from the PC can be ready on your device after just ${said(ready).en}. With a network cable on the PC and game mode on the TV, it gets faster still.`,
        de: `Sehr klein: Selbst über WLAN kann ein Bild vom PC schon nach ${said(ready).de} auf deinem Gerät bereitstehen. Mit einem Netzwerkkabel am PC und dem Spielemodus am Fernseher geht es noch schneller.`,
      },
      more: { text: { en: 'Feel what a delay is like', de: 'Spür, wie sich Verzögerung anfühlt' }, route: 'play' },
    },
    {
      room: 'pin-lock',
      ask: { en: 'Is it safe to install?', de: 'Kann ich es bedenkenlos installieren?' },
      say: {
        en: 'Yes. The source code is public, GitHub builds every release from it, and the installer for Windows is signed by Open Source Developer Ramazan Kara. It tells you beforehand what it adds, and the uninstaller takes all of it away again. On a Mac, you allow the app once under “Privacy & Security”.',
        de: 'Ja. Der Quellcode ist öffentlich, GitHub baut daraus jede Version, und das Setup für Windows ist mit dem Namen „Open Source Developer Ramazan Kara“ signiert. Es sagt dir vorher, was dazukommt, und die Deinstallation nimmt alles wieder mit. Am Mac erlaubst du die App einmal unter „Datenschutz & Sicherheit“.',
      },
      more: { text: { en: 'What happens on your PC', de: 'Was auf deinem PC passiert' }, route: 'pc' },
    },
    {
      room: 'internet',
      ask: { en: 'Do I need the internet?', de: 'Brauche ich Internet?' },
      say: {
        en: 'At home the game goes straight from your PC to your device, over your own network. Away from home, “Play over the internet” finds a direct, encrypted way to your PC, and Tailscale and ZeroTier are built into both apps.',
        de: 'Zu Hause geht das Spiel direkt vom PC zu deinem Gerät, über dein eigenes Netzwerk. Unterwegs findet „Über das Internet spielen“ einen direkten, verschlüsselten Weg zu deinem PC, und Tailscale und ZeroTier stecken schon in beiden Apps.',
      },
      more: { text: { en: 'Playing away from home', de: 'Unterwegs spielen (Englisch)' }, guide: 'play-anywhere' },
    },
    {
      room: 'workstation',
      ask: { en: 'Can someone work on the PC while someone else plays?', de: 'Kann jemand am PC arbeiten, während ein anderer spielt?' },
      say: {
        en: 'Yes, both ways. Someone plays at the PC, and you work on it from a laptop, on your own Windows desktop. Or you use the PC while your child plays one of its games on a tablet: with its own picture, sound and controller.',
        de: 'Ja, in beide Richtungen. Jemand spielt am PC, und du arbeitest vom Laptop aus darauf, in einem eigenen Windows-Desktop. Oder du benutzt den PC, und dein Kind spielt eins seiner Spiele auf dem Tablet: mit eigenem Bild, Ton und Controller.',
      },
      more: { text: { en: 'Pick the way that fits', de: 'Den passenden Weg finden (Englisch)' }, guide: 'play-together' },
    },
    {
      room: 'steam-accounts',
      ask: { en: 'Can each of us use our own Steam account?', de: 'Kann jeder sein eigenes Steam-Konto benutzen?' },
      say: {
        en: 'Yes. Choose a Steam account for each device, and its Steam games start with it. Afterwards Steam goes back to the account from before.',
        de: 'Ja. Wähl für jedes Gerät ein Steam-Konto, und seine Steam-Spiele starten damit. Danach meldet sich Steam wieder mit dem Konto von vorher an.',
      },
      more: { text: { en: 'Steam accounts in detail', de: 'Steam-Konten im Einzelnen (Englisch)' }, guide: 'configuration', anchor: 'steam-account-per-device' },
    },
    {
      room: 'control-center',
      ask: { en: 'Which languages does it speak?', de: 'Spricht es Deutsch?' },
      say: {
        en: 'Nightjar speaks 15 languages, and so does Rubylight’s settings page.',
        de: 'Ja. Nightjar und die Einstellungsseite von Rubylight sprechen Deutsch und 14 weitere Sprachen.',
      },
    },
  ] satisfies { ask: Text; say: Text; room: string; more?: Way }[],
}

export const morning = {
  title: { en: 'Start with the PC.', de: 'Fang mit dem PC an.' },
  lead: {
    en: 'Rubylight goes on the PC with your games, Nightjar on the device you play on.',
    de: 'Rubylight kommt auf den PC mit deinen Spielen, Nightjar auf das Gerät, auf dem du spielst.',
  },
  label: {
    en: 'The same house in the morning. Every screen is off, all rooms are white paper, and the cat sleeps on the back of the sofa.',
    de: 'Dasselbe Haus am Morgen. Alle Bildschirme sind aus, alle Zimmer sind aus weißem Papier, und die Katze schläft auf der Sofalehne.',
  },
  windows: { en: 'for Windows', de: 'für Windows' },
  signed: { en: 'signed', de: 'signiert' },
} satisfies Record<string, Text>
