/** The home page's words after the black part: the apps, the wall of features, what players say, switching, one's own PC and
 *  screen, who makes this, questions, and the morning. An answer says what works; what to do for it stands behind its link.
 *  docs/, client/docs/ and README.md are the sources. */

import { ready, said } from '../../data/one.ts'
import type { Text } from '../../data/text.ts'
import { checked } from '../../data/version.ts'
import type { Route } from '../../i18n/routes.ts'

/** A link inside this site: a guide with an anchor, or a page. */
export interface Way {
  text: Text
  guide?: string
  route?: Route
  anchor?: string
}

export const apps = {
  title: { en: 'What you’ll see', de: 'So sieht es aus' },
  lead: {
    en: 'One app on every device, made for controller, remote, mouse and finger.',
    de: 'Eine App auf jedem Gerät, gemacht für Controller, Fernbedienung, Maus und Finger.',
  },
  sample: {
    en: `Version ${checked.version} with a sample library. The games in it are made up.`,
    de: `Version ${checked.version} mit einer Beispielbibliothek. Die Spiele darin sind erfunden.`,
  },
  list: { en: 'Pictures of the apps', de: 'Bilder der Apps' },
  /** By the picture's name in data/shots.ts. */
  pictures: [
    {
      id: 'tv-home',
      name: { en: 'On the TV', de: 'Am Fernseher' },
      text: {
        en: 'The game you played last is on top. Below it are the games of all your PCs, whichever launcher they come from.',
        de: 'Ganz oben steht das Spiel, das du zuletzt gespielt hast. Darunter kommen die Spiele all deiner PCs, egal aus welchem Launcher.',
      },
    },
    {
      id: 'handheld-center',
      name: { en: 'Over the game', de: 'Über dem Spiel' },
      text: {
        en: 'The Control Center opens over the running game: picture, sound, guests, and the way out.',
        de: 'Das Kontrollzentrum öffnet sich über dem laufenden Spiel: Bild, Ton, Gäste und der Weg hinaus.',
      },
    },
    {
      id: 'phone-home',
      name: { en: 'On the phone', de: 'Auf dem Handy' },
      text: { en: 'The same games on the phone, in the order you know from the TV.', de: 'Dieselben Spiele auf dem Handy, in derselben Reihenfolge wie am Fernseher.' },
    },
    {
      id: 'desktop-home',
      name: { en: 'On a computer', de: 'Am Computer' },
      text: {
        en: 'On Windows, Mac and Linux, Nightjar is a window like any other, or fills the screen.',
        de: 'Unter Windows, macOS und Linux ist Nightjar ein Fenster wie jedes andere oder füllt den Bildschirm.',
      },
    },
    {
      id: 'console-home',
      name: { en: 'On the PC', de: 'Auf dem PC' },
      text: {
        en: 'Rubylight’s settings page shows who is playing, and pairs new devices.',
        de: 'Die Einstellungsseite von Rubylight zeigt, wer gerade spielt, und koppelt neue Geräte.',
      },
    },
  ] satisfies { id: string; name: Text; text: Text }[],
  more: { en: 'More about Nightjar', de: 'Mehr über Nightjar' },
}

/** Twelve features, each with an object of its own (src/assets/boxes, made by scene/boxes.py). Their words come from
 *  data/features.ts. */
export const wall = {
  title: { en: 'There’s a lot more inside.', de: 'Da steckt noch viel mehr drin.' },
  lead: { en: 'Twelve of {n} features, each in its own little room.', de: 'Zwölf von {n} Funktionen, jede in ihrem eigenen kleinen Zimmer.' },
  features: ['dualsense', 'clips', 'steam-accounts', 'continue-here', 'surround', 'files', 'curtain', 'suspend', 'stream-doctor', 'gyro', 'assistant', 'frame-warp'],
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
  lead: { en: 'Setup finds {name} on your PC and asks what to do with it.', de: 'Das Setup findet {name} auf deinem PC und fragt, was damit geschehen soll.' },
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
    {
      title: { en: 'It’s tested on real devices', de: 'Es wird auf echten Geräten getestet' },
      text: {
        en: 'One page lists the cards, handhelds and TVs, and everything that was tried on them.',
        de: 'Eine Seite nennt die Karten, Handhelds und Fernseher und alles, was darauf ausprobiert wurde.',
      },
      more: { en: 'Hardware', de: 'Hardware (Englisch)' },
      to: 'hardware',
    },
  ] satisfies { title: Text; text: Text; more: Text; to: 'source' | 'credits' | 'privacy' | 'hardware' }[],
}

/** Each question lights up a little room beside it: a ticket for the price, an hourglass for the delay. */
export const questions = {
  title: { en: 'Questions', de: 'Fragen' },
  list: [
    {
      room: 'microphone',
      ask: { en: 'What is the difference between Rubylight and Nightjar?', de: 'Was ist der Unterschied zwischen Rubylight und Nightjar?' },
      say: {
        en: 'Rubylight is the program on your Windows PC. It runs in the background and streams your games. Nightjar is the app on the TV, phone, handheld or computer you play on. They are made for each other, and each one also works with others: Rubylight with Moonlight, Nightjar with Sunshine, Apollo or Vibepollo.',
        de: 'Rubylight ist das Programm auf deinem Windows-PC. Es läuft im Hintergrund und streamt deine Spiele. Nightjar ist die App auf dem Fernseher, Handy, Handheld oder Computer, auf dem du spielst. Die beiden sind füreinander gemacht und verstehen sich auch mit anderen: Rubylight mit Moonlight, Nightjar mit Sunshine, Apollo oder Vibepollo.',
      },
    },
    {
      room: 'library',
      ask: { en: 'Which games work?', de: 'Welche Spiele laufen damit?' },
      say: {
        en: 'Whatever runs on your PC: games from Steam, Epic Games, GOG, Xbox, EA app, Ubisoft Connect, Battle.net and the Microsoft Store, emulators with your ROMs, and every other program. You can also stream the whole desktop.',
        de: 'Alles, was auf deinem PC läuft: Spiele von Steam, Epic Games, GOG, Xbox, EA app, Ubisoft Connect, Battle.net und aus dem Microsoft Store, Emulatoren mit deinen ROMs und jedes andere Programm. Du kannst auch den ganzen Desktop streamen.',
      },
      more: { text: { en: 'Your library', de: 'Deine Bibliothek' }, route: 'features', anchor: 'games' },
    },
    {
      room: 'invite',
      ask: { en: 'What does it cost?', de: 'Was kostet es?' },
      say: {
        en: 'Nothing. Both programs are free and open source, without ads and without a sign-up. If you like, get Nightjar on Google Play for a small price: it updates automatically there, and you support the project.',
        de: 'Nichts. Beide Programme sind kostenlos und quelloffen, ohne Werbung und ohne Registrierung. Wenn du magst, hol dir Nightjar für einen kleinen Preis bei Google Play: Dort aktualisiert es sich von selbst, und du unterstützt das Projekt.',
      },
      more: { text: { en: 'All downloads', de: 'Alle Downloads' }, route: 'download' },
    },
    {
      room: 'power',
      ask: { en: 'Does it work with my graphics card?', de: 'Geht es mit meiner Grafikkarte?' },
      say: {
        en: 'With Radeon, GeForce and Intel graphics. Rubylight uses the video chip that is built into the card: AMF on Radeon, NVENC on NVIDIA and Quick Sync on Intel. In the sentence above, choose yours and see what it can do.',
        de: 'Mit Radeon, GeForce und Intel-Grafik. Rubylight nutzt den Videochip, der in der Karte steckt: AMF bei Radeon, NVENC bei NVIDIA und Quick Sync bei Intel. Wähl deine oben im Satz aus und sieh, was sie kann.',
      },
      more: { text: { en: 'Every card', de: 'Alle Karten' }, route: 'works' },
    },
    {
      room: 'stream-doctor',
      ask: { en: 'Does it work with my TV?', de: 'Geht es mit meinem Fernseher?' },
      say: {
        en: 'Google TV, Android TV and Fire TV with Fire OS get Nightjar for free through the Downloader app. LG TVs from 2018 or later get it through LG’s developer mode. On an Apple TV you play with Moonlight from the App Store, and on a Samsung TV right in the browser. Then pair a controller with the TV, and off you go.',
        de: 'Google TV, Android TV und Fire TV mit Fire OS bekommen Nightjar kostenlos über die App Downloader. LG-Fernseher ab 2018 bekommen es über den Entwicklermodus von LG. Auf dem Apple TV spielst du mit Moonlight aus dem App Store und auf einem Samsung-Fernseher direkt im Browser. Dann noch einen Controller mit dem Fernseher koppeln, und los geht es.',
      },
      more: { text: { en: 'Every TV, step by step', de: 'Alle Fernseher, Schritt für Schritt' }, route: 'works' },
    },
    {
      room: 'suspend',
      ask: { en: 'How much delay is there?', de: 'Wie groß ist die Verzögerung?' },
      say: {
        en: `A picture took ${said(ready).en} from the PC to our handheld, over Wi-Fi, in October 2026. That’s less than half as long as it then stays on the screen at 60 frames per second. Rubylight times each one so that it arrives just before the screen refreshes. With a network cable on the PC and game mode on the TV, it gets faster still.`,
        de: `Vom PC bis zu unserem Handheld brauchte ein Bild im Oktober 2026 über WLAN ${said(ready).de}. Das ist weniger als die Hälfte der Zeit, die es bei 60 Bildern pro Sekunde dann zu sehen ist. Rubylight schickt jedes so los, dass es kurz vor dem nächsten Bildwechsel ankommt. Mit einem Netzwerkkabel am PC und dem Spielemodus am Fernseher geht es noch schneller.`,
      },
      more: { text: { en: 'Feel what a delay is like', de: 'Spür, wie sich Verzögerung anfühlt' }, route: 'play' },
    },
    {
      room: 'pin-lock',
      ask: { en: 'Is it safe to install?', de: 'Kann ich es bedenkenlos installieren?' },
      say: {
        en: 'Yes. The source code is public, GitHub builds every release from it, and the installer is signed by Open Source Developer Ramazan Kara. Setup tells you beforehand what it adds: a service, a firewall rule, a virtual display and a virtual controller. And if you ever want to, the uninstaller takes all of it away again.',
        de: 'Ja. Der Quellcode ist öffentlich, GitHub baut daraus jede Version, und das Setup ist mit dem Namen „Open Source Developer Ramazan Kara“ signiert. Es sagt dir vorher, was dazukommt: ein Dienst, eine Firewallregel, ein virtuelles Display und ein virtueller Controller. Und wenn du willst, nimmt die Deinstallation alles wieder mit.',
      },
      more: { text: { en: 'What happens on your PC', de: 'Was auf deinem PC passiert' }, route: 'pc' },
    },
    {
      room: 'internet',
      ask: { en: 'Do I need the internet?', de: 'Brauche ich Internet?' },
      say: {
        en: 'At home the game goes straight from your PC to your device, over your own network. Away from home, “Play over the internet” finds a direct, encrypted way to your PC, and Tailscale and other VPNs work as well.',
        de: 'Zu Hause geht das Spiel direkt vom PC zu deinem Gerät, über dein eigenes Netzwerk. Unterwegs findet „Über das Internet spielen“ einen direkten, verschlüsselten Weg zu deinem PC, und Tailscale und andere VPNs gehen genauso.',
      },
      more: { text: { en: 'Playing away from home', de: 'Unterwegs spielen (Englisch)' }, guide: 'play-anywhere' },
    },
    {
      room: 'workstation',
      ask: { en: 'Can someone work on the PC while someone else plays?', de: 'Kann jemand am PC arbeiten, während ein anderer spielt?' },
      say: {
        en: `Yes, it works both ways. Someone plays at the PC, and you work on it from a laptop, on your own Windows desktop. Or you work at the PC while your child plays on a tablet: leave the monitors on and choose the controller type “Xbox 360 (works without focus)” for the tablet, new in ${checked.version}. Its controller then stays with the game, whichever window is in front.`,
        de: `Ja, in beide Richtungen. Jemand spielt am PC, und du arbeitest vom Laptop aus darauf, in einem eigenen Windows-Desktop. Oder du arbeitest am PC, und dein Kind spielt auf dem Tablet: Lass die Monitore an und wähl für das Tablet den Controllertyp „Xbox 360 (funktioniert ohne Fokus)“, neu in ${checked.version}. Damit bleibt sein Controller beim Spiel, egal welches Fenster vorn ist.`,
      },
      more: { text: { en: 'Pick the way that fits', de: 'Den passenden Weg finden (Englisch)' }, guide: 'play-together' },
    },
    {
      room: 'steam-accounts',
      ask: { en: 'Can each of us use our own Steam account?', de: 'Kann jeder sein eigenes Steam-Konto benutzen?' },
      say: {
        en: `Yes, that is new in ${checked.version}. Choose a Steam account for each device, and its Steam games start signed in with it. When the stream is over, Steam goes back to the account from before.`,
        de: `Ja, das ist neu in ${checked.version}. Wähl für jedes Gerät ein Steam-Konto, und seine Steam-Spiele starten damit. Nach dem Stream meldet sich Steam wieder mit dem Konto von vorher an.`,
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
    en: 'Install Rubylight on the PC with your games, then Nightjar on the device you want to play on.',
    de: 'Installiere Rubylight auf dem PC mit deinen Spielen und danach Nightjar auf dem Gerät, auf dem du spielen willst.',
  },
  label: {
    en: 'The same house in the morning. Every screen is off, all rooms are white paper, and the cat sleeps on the back of the sofa.',
    de: 'Dasselbe Haus am Morgen. Alle Bildschirme sind aus, alle Zimmer sind aus weißem Papier, und die Katze schläft auf der Sofalehne.',
  },
  signed: { en: 'signed', de: 'signiert' },
} satisfies Record<string, Text>
