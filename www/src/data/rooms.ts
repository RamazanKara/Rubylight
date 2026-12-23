/** What stands beside a little room when it is opened large (components/features/Wall.astro): what one gets, in a few
 *  sentences. The room, its film and its words belong to the feature of the same id in features.ts, which has the name, the
 *  short line, where it runs, and the guide it leads to. Behind each entry stands where it can be checked. */

import type { Route } from '@/i18n/routes.ts'
import type { Text } from './text.ts'

export interface Room {
  /** The feature's id, and the name of its pictures. */
  id: string
  text: Text
  /** Where one goes on from here, if a page of this site shows more of it than the feature's guide. */
  next?: { text: Text; route: Route; anchor?: string }
}

const t = (en: string, de: string): Text => ({ en, de })

export const rooms: Room[] = [
  {
    // docs/play-together.md:62
    id: 'continue-here',
    text: t(
      'You play on the TV, and somebody wants to watch a movie. Press “Continue here” on the handheld, and the picture moves over to it. On the PC the game keeps running the whole time, so you go on exactly where you were.',
      'Du spielst am Fernseher, und jemand möchte einen Film sehen. Drück auf dem Handheld „Hier fortsetzen“, und das Bild zieht um. Auf dem PC läuft das Spiel die ganze Zeit weiter, und du machst genau dort weiter, wo du warst.',
    ),
  },
  {
    // docs/dualsense-haptics.md:5, docs/controllers.md:13, client/docs/dualsense-haptics.md:5
    id: 'dualsense',
    text: t(
      'In games made for the DualSense, the triggers push back when you draw a bow or step on the brake. You feel rain and gravel in your palms, the light bar glows in the game’s colors, and the speaker in the controller joins in.',
      'In Spielen, die für den DualSense gemacht sind, wehren sich die Trigger, wenn du einen Bogen spannst oder bremst. Du spürst Regen und Kies in den Händen, die Lichtleiste leuchtet in den Farben des Spiels, und der Lautsprecher im Controller spielt mit.',
    ),
  },
  {
    // docs/configuration.md:361, 364, 367; client/docs/console.md:159
    id: 'clips',
    text: t(
      'That jump, that goal, that crash: save the last 30 seconds to two minutes right from the Control Center, after it has happened. The clip has the same picture you just saw, in HDR if you play in HDR. Then fetch it to your phone and share it.',
      'Der Sprung, das Tor, der Unfall: Speichere die letzten 30 Sekunden bis zwei Minuten direkt aus dem Kontrollzentrum, wenn es schon passiert ist. Der Clip hat dasselbe Bild, das du gerade gesehen hast, auch in HDR. Danach holst du ihn dir aufs Handy und teilst ihn.',
    ),
  },
  {
    // docs/configuration.md:969, 971, 976
    id: 'steam-accounts',
    text: t(
      'Everybody finds their own saves, friends and achievements. Choose a Steam account for the tablet in the nursery and one for your handheld, and their Steam games start signed in with it. Two minutes after the last stream, Steam is back in the account from before.',
      'Jeder findet seine eigenen Spielstände, Freunde und Erfolge. Wähl ein Steam-Konto für das Tablet im Kinderzimmer und eins für deinen Handheld, und ihre Steam-Spiele starten damit. Zwei Minuten nach dem letzten Stream ist Steam wieder im Konto von vorher.',
    ),
  },
  {
    // client/docs/sharing.md:36, 38, 41, 70
    id: 'files',
    text: t(
      'Send a photo to the PC from Android’s share menu, or fetch a save file and a screenshot from there. The game keeps running while they fly over, and you see how far each one is. Folders you share on the PC open right in Nightjar.',
      'Schick ein Foto über das Teilen-Menü von Android an den PC, oder hol dir einen Spielstand und einen Screenshot von dort. Das Spiel läuft weiter, während sie hinüberfliegen, und du siehst, wie weit jede Datei ist. Ordner, die du am PC freigibst, öffnen sich direkt in Nightjar.',
    ),
  },
  {
    // client/docs/video-and-latency.md:249, 276; docs/features.md:78; client/docs/features.md:81
    id: 'surround',
    text: t(
      'You hear where the steps come from: beside you, behind you, or from the floor above. The PC sends up to twelve channels to your speakers. Turn on “Audio passthrough”, and they arrive lossless; on Android, 5.1 also reaches a receiver or soundbar as Dolby Digital Plus.',
      'Du hörst, woher die Schritte kommen: von der Seite, von hinten oder aus dem Stockwerk darüber. Der PC schickt bis zu zwölf Kanäle an deine Lautsprecher. Schalte „Audio-Passthrough“ ein, und sie kommen verlustfrei an; auf Android erreicht 5.1 Receiver oder Soundbar auch als Dolby Digital Plus.',
    ),
  },
  {
    // docs/configuration.md:748
    id: 'suspend',
    text: t(
      'The doorbell rings in the middle of a fight. Suspend your single-player game, and it stands still on the PC, even in a scene that has no pause of its own, while the PC gets cool and quiet. Go on later, on this device or another one.',
      'Mitten im Kampf klingelt es an der Tür. Halte dein Einzelspieler-Spiel an, und es steht auf dem PC still, auch in einer Szene ohne eigene Pause, während der PC kühl und leise wird. Weiter geht es später, auf diesem Gerät oder einem anderen.',
    ),
  },
  {
    // docs/configuration.md:756, docs/everyday-use.md:55
    id: 'curtain',
    text: t(
      'You press play and see the game’s cover until the game itself is there. The desktop, the store’s window and the splash screens stay behind the curtain. The stream runs on underneath, so it adds no delay.',
      'Du startest ein Spiel und siehst sein Cover, bis das Spiel selbst da ist. Desktop, Store-Fenster und Ladebilder bleiben hinter dem Vorhang. Der Stream läuft darunter weiter, es kommt also keine Verzögerung dazu.',
    ),
  },
  {
    // client/docs/stream-health.md:5, 9 and “Fixes for this stream”
    id: 'stream-doctor',
    text: t(
      'Did the picture stutter just now? Nightjar tells you in plain words whether it was the Wi-Fi, the PC or the device in your hand, and shows the number behind it. One press sets it right for this stream, and another one takes it back.',
      'Hat das Bild gerade geruckelt? Nightjar sagt dir in klaren Worten, ob es am WLAN lag, am PC oder am Gerät in deiner Hand, und zeigt die Zahl dahinter. Ein Knopfdruck behebt es für diesen Stream, ein zweiter nimmt es wieder zurück.',
    ),
  },
  {
    // docs/mcp-computer-use.md:101, 230, 231
    id: 'assistant',
    text: t(
      'Let Claude, Codex or another assistant look at the PC and work on it: find a setting, tidy up a folder, install a program. You approve each session, and you watch. Touch the mouse, and the PC is yours again at once.',
      'Lass Claude, Codex oder einen anderen Assistenten auf den PC sehen und dort arbeiten: eine Einstellung finden, einen Ordner aufräumen, ein Programm installieren. Du gibst jede Sitzung frei und siehst zu. Fass die Maus an, und der PC gehört sofort wieder dir.',
    ),
  },
  {
    // docs/everyday-use.md:48, 50, 51
    id: 'library',
    text: t(
      'Whatever Steam, Epic Games, GOG, Xbox, EA app, Ubisoft Connect, Battle.net and the Microsoft Store have installed stands in one list, with its cover, on every device. Choose a game, and it starts. Your own programs and ROMs stand right beside it.',
      'Was Steam, Epic Games, GOG, Xbox, EA app, Ubisoft Connect, Battle.net und der Microsoft Store installiert haben, steht mit Cover in einer Liste, auf jedem Gerät. Wähl ein Spiel, und es startet. Deine eigenen Programme und ROMs stehen gleich daneben.',
    ),
    next: { text: t('Everything for your games', 'Alles für deine Spiele'), route: 'features', anchor: 'games' },
  },
  {
    // client/docs/video-and-latency.md:207
    id: 'frame-warp',
    text: t(
      'Rubylight learns how your game’s camera moves. Then you turn, and you see it at your screen’s very next refresh, while crosshair and HUD stay where they are. On a 120 Hz screen, a turn in a game at 60 frames per second moves in 120 steps.',
      'Rubylight lernt, wie sich die Kamera in deinem Spiel bewegt. Dann drehst du dich und siehst es schon beim nächsten Bildwechsel, während Fadenkreuz und Anzeigen bleiben, wo sie sind. Auf einem Bildschirm mit 120 Hz dreht sich auch ein Spiel mit 60 Bildern pro Sekunde in 120 Schritten.',
    ),
  },
  {
    // docs/configuration.md:1224, 1226, 1228, 1233, 1236
    id: 'backup',
    text: t(
      'Settings, library, covers and what you set for each device fit into one file. Take it to a new PC, look at what will change there, and bring everything back. With your paired devices in it, they all find the new PC right away.',
      'Einstellungen, Bibliothek, Cover und alles, was du je Gerät eingestellt hast, passen in eine Datei. Nimm sie mit auf den neuen PC, sieh nach, was sich dort ändert, und hol alles zurück. Sind deine gekoppelten Geräte mit drin, bleiben sie gekoppelt.',
    ),
  },
  {
    // client/docs/controls.md:13, 15, 19
    id: 'control-center',
    text: t(
      'Hold your controller’s Guide button for a second, and everything is there: picture, sound, clips, guests and power, right over the running game. It has the same eight sections on every device and opens where you left it.',
      'Halte die Guide-Taste am Controller eine Sekunde lang gedrückt, und alles ist da: Bild, Ton, Clips, Gäste und Ein/Aus, direkt über dem laufenden Spiel. Es hat auf jedem Gerät dieselben acht Bereiche und öffnet sich dort, wo du zuletzt warst.',
    ),
  },
  {
    // client/docs/controls.md:67, 71, 73
    id: 'gyro',
    text: t(
      'Aim roughly with the stick, then turn your hands a little for the last bit. The gyro in your controller works all the time, or while you hold a button. Clip a controller without one to your phone, and the phone’s gyro takes over.',
      'Ziel grob mit dem Stick und dreh dann die Hände ein wenig, bis es sitzt. Der Gyro in deinem Controller wirkt immer, oder solange du eine Taste hältst. Klemm einen Controller ohne Gyro an dein Handy, und das Handy übernimmt.',
    ),
  },
  {
    // docs/getting-started.md:152, 153, 162; docs/hardware-matrix.md “GPU generations”
    id: 'hdr',
    text: t(
      'The low sun dazzles, and in the shade next to it you still see who is standing there. It looks like that from the phone to an 8K screen. The video chip in your graphics card packs the picture, in H.264, HEVC or AV1.',
      'Die tiefe Sonne blendet, und im Schatten daneben erkennst du trotzdem, wer dort steht. So sieht es vom Handy bis zum 8K-Bildschirm aus. Das Bild verpackt der Videochip in deiner Grafikkarte, in H.264, HEVC oder AV1.',
    ),
  },
  {
    // docs/internet-play.md:5, 8 and “The order a device tries”
    id: 'internet',
    text: t(
      'In the hotel, on the train, at your parents’: your PC is where it always is, and your games are with you. “Play over the internet” finds a direct, encrypted way to it, without a VPN and without a server in between. Your router stays as it is.',
      'Im Hotel, im Zug, bei den Eltern: Dein PC steht, wo er immer steht, und deine Spiele sind bei dir. „Über das Internet spielen“ findet einen direkten, verschlüsselten Weg zu ihm, ohne VPN und ohne Server dazwischen. Am Router bleibt alles, wie es ist.',
    ),
  },
  {
    // docs/multiclient.md:39-44, 48
    id: 'invite',
    text: t(
      'Send your friend a link. They open it in Nightjar, you let them in, and both of you are in the same game, each with a controller. No PIN, and nothing to set up on either router. The link is good for one device and for one day.',
      'Schick deinem Freund einen Link. Er öffnet ihn in Nightjar, du lässt ihn rein, und ihr seid beide im selben Spiel, jeder mit seinem Controller. Ohne PIN, und an keinem Router ist etwas einzustellen. Der Link gilt für ein Gerät und einen Tag.',
    ),
  },
  {
    // client/docs/controls.md:439
    id: 'magnifier',
    text: t(
      'Read the minimap from the sofa: put a magnifying glass over it that shows it up to six times larger. Drag it anywhere, pinch it to zoom, and play on underneath. Next time it is back in the same place, at the same size.',
      'Lies die Minimap vom Sofa aus: Leg eine Lupe darüber, die sie bis zu sechsmal größer zeigt. Zieh sie, wohin du willst, zoom mit zwei Fingern, und spiel darunter weiter. Beim nächsten Mal liegt sie wieder am selben Platz, genauso groß.',
    ),
  },
  {
    // docs/microphone.md:5, 15, 16
    id: 'microphone',
    text: t(
      'Talk into your phone, your headset or your laptop, and the voice chat on the PC hears you as if the microphone were plugged in there. The PC switches over to it on its own, and back to its own microphone when you’re done.',
      'Sprich in dein Handy, dein Headset oder deinen Laptop, und der Sprachchat auf dem PC hört dich, als wäre das Mikrofon dort eingesteckt. Der PC stellt sich von selbst darauf um, und danach wieder auf sein eigenes Mikrofon.',
    ),
  },
  {
    // docs/picture-and-smoothness.md:27
    id: 'monitors-back',
    text: t(
      'While you play on the sofa, the desk stays dark, and nobody there sees your game. When you’re done, every monitor is back as you left it: in its place, turned the way it was, at its own scale.',
      'Während du auf dem Sofa spielst, bleibt es am Schreibtisch dunkel, und dort sieht niemand dein Spiel. Danach ist jeder Monitor wieder da, wie du ihn verlassen hast: an seinem Platz, gedreht wie vorher und mit seiner Skalierung.',
    ),
    next: { text: t('What else the PC does', 'Was der PC noch macht'), route: 'pc' },
  },
  {
    // docs/picture-and-smoothness.md:27
    id: 'own-screen',
    text: t(
      'The PC adds a screen just for the device in your hand, with its resolution and its refresh rate. So the picture fills an ultrawide from edge to edge, fits the handheld exactly, and stands tall on a phone held upright.',
      'Der PC legt eigens einen Bildschirm für das Gerät in deiner Hand an, mit dessen Auflösung und Bildwiederholrate. So füllt das Bild den ultrabreiten Monitor von Rand zu Rand, passt genau auf den Handheld und steht hochkant auf dem Handy.',
    ),
  },
  {
    // client/docs/settings.md:213
    id: 'pin-lock',
    text: t(
      'You decide who plays and when. Set a PIN for the whole app, or let everybody look around and ask for it before a stream starts. That way the tablet can stay on the coffee table.',
      'Du entscheidest, wer wann spielt. Leg eine PIN für die ganze App fest, oder lass alle stöbern und frag erst danach, wenn ein Stream startet. So kann das Tablet ruhig auf dem Couchtisch liegen bleiben.',
    ),
  },
  {
    // client/docs/features.md:18, client/docs/console.md:27, 203
    id: 'power',
    text: t(
      'Pick a game on the sofa, and the sleeping PC wakes up and starts it. When you’re done, send it back to sleep, restart it or shut it down, all without getting up.',
      'Wähl auf dem Sofa ein Spiel, und der schlafende PC wacht auf und startet es. Danach schickst du ihn wieder schlafen, startest ihn neu oder fährst ihn herunter, alles ohne aufzustehen.',
    ),
  },
  {
    // docs/nucleus-coop.md:5-16, docs/play-together.md:40
    id: 'split-screen',
    text: t(
      'A game for four on one PC, and nobody shares a screen. Nucleus Co-op starts the game once for each player, and Rubylight sends every one of them to a device of its own: a whole picture, its own sound and its own controller.',
      'Ein Spiel für vier an einem PC, und niemand teilt sich einen Bildschirm. Nucleus Co-op startet das Spiel für jeden Spieler einmal, und Rubylight schickt jedes auf ein eigenes Gerät: mit ganzem Bild, eigenem Ton und eigenem Controller.',
    ),
  },
  {
    // client/docs/controls.md:367, 371, 383
    id: 'touch-controls',
    text: t(
      'Put every button where your thumbs already are. Drag it there, pinch it to the right size, let its twin on the other side move along, and hide what the game doesn’t use. Landscape and portrait each keep a layout of their own.',
      'Leg jede Taste dorthin, wo deine Daumen schon sind. Zieh sie hin, mach sie mit zwei Fingern so groß, wie es passt, lass ihr Gegenstück auf der anderen Seite mitwandern, und blende aus, was das Spiel nicht nutzt. Quer- und Hochformat behalten je ihr eigenes Layout.',
    ),
  },
  {
    // docs/workstation-mode.md:5
    id: 'workstation',
    text: t(
      'Your daughter races at the PC, and you finish a letter on it from your laptop. You have a Windows desktop of your own with the programs you approved, and each of you has a screen of your own.',
      'Deine Tochter fährt am PC ein Rennen, und du schreibst vom Laptop aus auf demselben PC einen Brief zu Ende. Du hast einen eigenen Windows-Desktop mit den Programmen, die du freigegeben hast, und jeder hat seinen eigenen Bildschirm.',
    ),
  },
]

/** The room of a feature. */
export function roomOf(id: string): Room {
  const room = rooms.find((one) => one.id === id)
  if (!room) throw new Error(`src/data/rooms.ts says nothing about the room of ${id}.`)
  return room
}
