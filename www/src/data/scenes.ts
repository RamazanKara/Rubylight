/** The apps' real screens in the paper house: what is seen in each picture and each film. scene/apps.mjs makes them, from the
 *  screens that tools/shots takes. */

import type { Text } from './text.ts'

export const scenes = {
  'start-install': {
    en: 'The PC’s monitor on the desk. Rubylight’s setup window is open, with the button “Install Rubylight”.',
    de: 'Der Monitor des PCs auf dem Schreibtisch. Das Setup von Rubylight ist offen, mit dem Knopf „Install Rubylight“.',
  },
  'start-scan': {
    en: 'A hand holds a phone in front of the PC’s monitor. Rubylight shows a QR code there, and Nightjar’s camera has it in its frame.',
    de: 'Eine Hand hält ein Handy vor den Monitor des PCs. Rubylight zeigt dort einen QR-Code, und die Kamera von Nightjar hat ihn im Rahmen.',
  },
  'start-account': {
    en: 'The PC’s monitor shows “Set up Rubylight”: the username admin, a field for the password and the button “Create account”.',
    de: 'Der Monitor des PCs zeigt „Rubylight einrichten“: den Benutzernamen admin, ein Feld für das Passwort und den Knopf „Konto anlegen“.',
  },
  'start-pin': {
    en: 'Rubylight on the PC’s monitor: “Living room TV wants to connect”, with its four digits entered and the button “Approve”.',
    de: 'Rubylight auf dem Monitor des PCs: „Wohnzimmer-TV möchte sich verbinden“, mit den vier Ziffern im Feld und dem Knopf „Zulassen“.',
  },
  'start-play': {
    en: 'Nightjar on the TV, seen from the sofa. A press on “Play” starts Racing Game, and the room takes on the colours of its sunset.',
    de: 'Nightjar am Fernseher, vom Sofa aus gesehen. Ein Druck auf „Spielen“ startet Racing Game, und das Zimmer nimmt die Farben seines Sonnenuntergangs an.',
  },
  picture: {
    en: 'The Control Center over a running game on the TV, with a slider for the bitrate at 80 Mbps and 120 fps.',
    de: 'Das Kontrollzentrum über dem laufenden Spiel am Fernseher, mit einem Regler für die Bitrate bei 80 Mbps und 120 fps.',
  },
  sound: {
    en: 'A handheld in bed, and the cat looks on. Beside the game are switches for the microphone, night mode and headphone surround.',
    de: 'Ein Handheld im Bett, und die Katze schaut zu. Neben dem Spiel stehen Schalter für Mikrofon, Nachtmodus und Kopfhörer-Surround.',
  },
  controls: {
    en: 'Nightjar’s controller page on a monitor: the controller itself in the middle, and around it what its sticks, buttons and motors do.',
    de: 'Die Controller-Seite von Nightjar auf einem Monitor: in der Mitte der Controller selbst, rundherum, was Sticks, Tasten und Motoren machen.',
  },
  games: {
    en: 'All games of the PC in Nightjar on the TV, cover beside cover. Somebody and a cat look on from the sofa.',
    de: 'Alle Spiele des PCs in Nightjar am Fernseher, Cover an Cover. Jemand und eine Katze schauen vom Sofa aus zu.',
  },
  playing: {
    en: 'A hand holds a phone in front of the TV. The game that runs there stands at the top in Nightjar, with the button “Resume”.',
    de: 'Eine Hand hält ein Handy vor den Fernseher. Das Spiel, das dort läuft, steht in Nightjar ganz oben, mit dem Knopf „Fortsetzen“.',
  },
  together: {
    en: 'Two games side by side on one TV, each in its own half. Somebody and a cat sit in front of it.',
    de: 'Zwei Spiele nebeneinander auf einem Fernseher, jedes in seiner Hälfte. Davor sitzen jemand und eine Katze.',
  },
  away: {
    en: 'On the train. A game runs on the phone, with buttons on the screen, and outside the window is the house with the PC.',
    de: 'Im Zug. Auf dem Handy läuft ein Spiel mit Tasten auf dem Bildschirm, und draußen steht das Haus mit dem PC.',
  },
  work: {
    en: 'A laptop on the kitchen table. Nightjar shows files on the gaming PC, each with a button to download it.',
    de: 'Ein Laptop auf dem Küchentisch. Nightjar zeigt Dateien auf dem Spiele-PC, jede mit einem Knopf zum Herunterladen.',
  },
  touch: {
    en: 'Two hands hold a phone sideways in front of the paper house, where the PC glows red under the roof. The game on it has sticks and buttons right on the screen.',
    de: 'Zwei Hände halten ein Handy quer vor das Papierhaus, in dem der PC unter dem Dach rot leuchtet. Im Spiel liegen Sticks und Tasten direkt auf dem Bildschirm.',
  },
  unfolded: {
    en: 'Two hands hold an opened foldable in the kitchen. Nightjar’s Home fills its big screen, with the last game above and the covers of the others below.',
    de: 'Zwei Hände halten in der Küche ein aufgeklapptes Falthandy. Die Startseite von Nightjar füllt den großen Bildschirm, oben das letzte Spiel, darunter die Cover der anderen.',
  },
  wheel: {
    en: 'A handheld in bed. Over the game lies a wheel with eight shortcuts, and “Keyboard” is chosen.',
    de: 'Ein Handheld im Bett. Über dem Spiel liegt ein Rad mit acht Kürzeln, und „Tastatur“ ist ausgewählt.',
  },
  yours: {
    en: 'Nightjar on a phone in the look of an old arcade game, with pixel letters and a yellow button. Behind it stands the paper house.',
    de: 'Nightjar auf einem Handy im Aussehen eines alten Spielautomaten, mit eckiger Schrift und gelbem Knopf. Dahinter steht das Papierhaus.',
  },
} satisfies Record<string, Text>

export type SceneName = keyof typeof scenes

/** A room with an app in it (components/AppRooms.astro). */
export interface Room {
  scene: SceneName
  name: Text
  text: Text
  /** `wide` takes two of the three columns, `upright` is as high as the wide one beside it. */
  shape?: 'wide' | 'upright'
  /** On a phone it shares its row with the other one of the pair. */
  pair?: true
  /** In two columns it has a row of its own. */
  across?: true
}
