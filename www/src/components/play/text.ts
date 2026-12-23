/** The words of /play/. The page says what one feels, never how fast Rubylight is: nothing here is a stream. */

import { ready, said } from '../../data/one.ts'
import type { Text } from '@/data/text.ts'

export const meta = {
  title: { en: 'Take the wheel: a racing game in your browser', de: 'Selbst fahren: ein Rennspiel in deinem Browser' },
  description: {
    en: 'Race along the coast right in your browser, with keys, touch or your controller. Look around with Frame Warp, and find out how small a delay you can feel.',
    de: 'Fahr direkt im Browser an der Küste entlang, mit Tasten, Finger oder Controller. Schau dich mit Frame Warp um und teste, welche Verzögerung du noch spürst.',
  },
}

export const head = {
  title: { en: 'Take the wheel', de: 'Selbst fahren' },
  lead: {
    en: 'A small race along the coast, right in your browser. Drive it, look around with Frame Warp, and find out how small a delay you can feel.',
    de: 'Ein kleines Rennen an der Küste, direkt in deinem Browser. Fahr los, schau dich mit Frame Warp um und teste, welche Verzögerung du noch spürst.',
  },
  start: { en: 'Start driving', de: 'Losfahren' },
  stop: { en: 'Get out', de: 'Aussteigen' },
  keys: { en: 'Arrow keys or a controller. Esc gets you out.', de: 'Pfeiltasten oder Controller. Mit Esc steigst du aus.' },
  touch: { en: 'Or just hold the picture and move your finger left or right.', de: 'Oder halte einfach das Bild gedrückt und bewege den Finger nach links oder rechts.' },
  picture: { en: 'A road along the coast at sunset, seen from behind a car', de: 'Blick von hinten auf ein Auto, das bei Sonnenuntergang eine Küstenstraße entlangfährt' },
  /** What the page says when there is no game: this browser can't draw it, or it only didn't arrive this time. */
  trouble: {
    never: { en: 'Your browser can’t draw this game. It needs WebGL 2.', de: 'Dein Browser kann dieses Spiel nicht zeichnen. Es braucht WebGL 2.' },
    now: { en: 'The game didn’t load. Try again.', de: 'Das Spiel wurde nicht geladen. Versuch es noch einmal.' },
  },
  scriptless: { en: 'The game needs JavaScript.', de: 'Das Spiel braucht JavaScript.' },
  full: { en: 'Fill the screen', de: 'Ganzer Bildschirm' },
  small: { en: 'Back to the page', de: 'Zurück zur Seite' },
}

export const score = {
  speed: { en: 'km/h', de: 'km/h' },
  passed: { en: 'passed in a row', de: 'in Folge überholt' },
  best: { en: 'best', de: 'Bestwert' },
}

export const panel = {
  title: { en: 'What do you want to try?', de: 'Was willst du ausprobieren?' },
  modes: [
    { id: 'drive', name: { en: 'Drive', de: 'Fahren' } },
    { id: 'warp', name: { en: 'Frame Warp', de: 'Frame Warp' } },
    { id: 'delay', name: { en: 'Delay', de: 'Verzögerung' } },
    { id: 'blind', name: { en: 'Blind test', de: 'Blindtest' } },
  ] satisfies { id: string; name: Text }[],
  drive: { en: 'Pass as many cars as you can without touching them.', de: 'Überhole so viele Autos, wie du kannst, ohne eins zu berühren.' },
  controls: [
    { does: { en: 'Steer', de: 'Lenken' }, keys: { en: ['←', '→'], de: ['←', '→'] }, pad: { en: 'left stick', de: 'linker Stick' } },
    { does: { en: 'Faster', de: 'Schneller' }, keys: { en: ['↑'], de: ['↑'] }, pad: { en: 'right trigger', de: 'rechter Trigger' } },
    { does: { en: 'Brake', de: 'Bremsen' }, keys: { en: ['↓'], de: ['↓'] }, pad: { en: 'left trigger', de: 'linker Trigger' } },
  ] satisfies { does: Text; keys: Record<'en' | 'de', string[]>; pad: Text }[],
  delay: {
    label: { en: 'Added delay', de: 'Zusätzliche Verzögerung' },
    unit: { en: 'milliseconds', de: 'Millisekunden' },
    none: { en: 'Nothing added: the game as your browser runs it. Move the slider while you drive.', de: 'Nichts dazu: das Spiel, wie es in deinem Browser läuft. Zieh am Regler, während du fährst.' },
    /** {ms} and {frames} are filled in. */
    some: { en: 'The car does what you did {ms}\u00a0ms ago. At 60\u00a0Hz, that is {frames}\u00a0frames late.', de: 'Das Auto macht, was du vor {ms}\u00a0ms getan hast. Bei 60\u00a0Hz sind das {frames}\u00a0Bilder Verzögerung.' },
    one: { en: 'The car does what you did {ms}\u00a0ms ago. At 60\u00a0Hz, that is about one frame late.', de: 'Das Auto macht, was du vor {ms}\u00a0ms getan hast. Bei 60\u00a0Hz ist das etwa ein Bild Verzögerung.' },
    hands: { en: 'your hands', de: 'deine Hände' },
    car: { en: 'the car', de: 'das Auto' },
    /** What the ruby mark on the slider is. */
    ours: { en: `${said(ready).en}: a picture’s way from the PC to the handheld`, de: `${said(ready).de}: der Weg eines Bildes vom PC zum Handheld` },
  },
  blind: {
    intro: { en: 'How small a delay can you feel? A and B drive the same, but one of them responds late. Switch as often as you like, then say which one. It gets harder.', de: 'Welche Verzögerung spürst du noch? A und B fahren gleich, aber eins von beiden reagiert verzögert. Wechsle, so oft du willst, und sag dann, welches. Es wird schwerer.' },
    start: { en: 'Start the test', de: 'Test starten' },
    /** {n} is filled in. */
    question: { en: 'Question {n}: which one responds late?', de: 'Frage {n}: Welches reagiert verzögert?' },
    drive: { en: 'Now driving', de: 'Du fährst' },
    pick: { en: { a: 'A is late', b: 'B is late' }, de: { a: 'A ist verzögert', b: 'B ist verzögert' } },
    keys: { en: 'The keys 1 and 2 switch too.', de: 'Wechseln geht auch mit den Tasten 1 und 2.' },
    right: { en: 'Right. The next delay is smaller.', de: 'Richtig. Die nächste Verzögerung ist kleiner.' },
    again: { en: 'Right. Once more, to be sure.', de: 'Richtig. Noch einmal, zur Sicherheit.' },
    wrong: { en: 'No, it was the other one. One mistake is free.', de: 'Nein, es war das andere. Einen Fehler hast du frei.' },
    /** {felt} and {missed} are filled in. The first line has the result, the second one what it means. */
    result: { en: 'You notice {felt}\u00a0ms.', de: 'Du bemerkst {felt}\u00a0ms.' },
    none: { en: 'Even {missed}\u00a0ms feels fine to you.', de: 'Selbst {missed}\u00a0ms stören dich nicht.' },
    limit: { en: 'At {missed}\u00a0ms, both felt the same to you.', de: 'Bei {missed}\u00a0ms fühlten sich beide gleich an.' },
    all: { en: 'That is a single frame at 60\u00a0Hz, the smallest delay in this test.', de: 'Das ist ein einziges Bild bei 60\u00a0Hz, die kleinste Verzögerung in diesem Test.' },
    /** Whatever somebody notices, this is the point of it. */
    point: { en: `From the PC to the handheld, a picture takes ${said(ready).en.replace(' ', '\u00a0')}.`, de: `Vom PC zum Handheld ist ein Bild ${said(ready).de.replace(' ', '\u00a0')} unterwegs.` },
    measured: { en: 'How we measured that', de: 'So haben wir gemessen' },
    scale: { en: 'The delays of the test, from large to small', de: 'Die Verzögerungen des Tests, von groß nach klein' },
    get: { en: 'Get Rubylight', de: 'Rubylight holen' },
    redo: { en: 'Again', de: 'Noch einmal' },
    share: { en: 'Challenge a friend', de: 'Freunde herausfordern' },
    /** What goes out through the share sheet, with a link to the test. */
    message: { en: 'I notice a delay of {felt}\u00a0ms. And you?', de: 'Ich bemerke eine Verzögerung von {felt}\u00a0ms. Und du?' },
    messageNone: { en: 'A delay of {missed}\u00a0ms feels fine to me. And to you?', de: 'Eine Verzögerung von {missed}\u00a0ms stört mich nicht. Und dich?' },
    copied: { en: 'Copied', de: 'Kopiert' },
  },
  warp: {
    intro: { en: 'The car drives itself, you look around.', de: 'Das Auto fährt von selbst, du schaust dich um.' },
    keys: { en: 'Move the mouse left and right, or click the picture and use\u00a0←\u00a0→.', de: 'Bewege die Maus nach links und rechts, oder klick ins Bild und nimm\u00a0←\u00a0→.' },
    touch: { en: 'Drag the picture left and right.', de: 'Zieh das Bild nach links und rechts.' },
    does: { en: 'Frame Warp turns the picture right on your device, so the view follows your hand at once.', de: 'Frame Warp dreht das Bild direkt auf deinem Gerät, und die Ansicht folgt sofort deiner Hand.' },
    how: { en: 'How it works', de: 'So funktioniert es (Englisch)' },
    ways: [
      { id: 'off', name: { en: 'Without', de: 'Ohne' } },
      { id: 'half', name: { en: 'Side by side', de: 'Nebeneinander' } },
      { id: 'on', name: { en: 'With', de: 'Mit' } },
    ] satisfies { id: string; name: Text }[],
    choose: { en: 'Frame Warp', de: 'Frame Warp' },
    without: { en: 'Without', de: 'Ohne' },
    with: { en: 'With Frame Warp', de: 'Mit Frame Warp' },
  },
}

/** Below the road: the same race on the screens at home, and the way there. `screen` is a room of the paper house, `asks` the
 *  answer on /works/ with the steps for it. */
export const end = {
  title: { en: 'And now your own games', de: 'Und jetzt deine eigenen Spiele' },
  lead: {
    en: 'This was a small race in your browser. With Rubylight, you play the big games on your PC just like this, all over your home and on the way.',
    de: 'Das war ein kleines Rennen im Browser. Mit Rubylight spielst du die großen Spiele von deinem PC genauso, überall zu Hause und unterwegs.',
  },
  choose: { en: 'Where do you want to play?', de: 'Wo willst du spielen?' },
  places: [
    { screen: 'tv', asks: 'android-tv', name: { en: 'On the TV', de: 'Am Fernseher' }, text: { en: 'Up to 4K and Dolby Vision, with surround sound', de: 'Bis zu 4K und Dolby Vision, mit Surround-Ton' } },
    { screen: 'handheld', asks: 'steam-deck', name: { en: 'In bed', de: 'Im Bett' }, text: { en: 'With gyro and trackpads, right where you left off', de: 'Mit Gyro und Trackpads, genau da, wo du warst' } },
    { screen: 'phone', asks: 'android', name: { en: 'On the train', de: 'Im Zug' }, text: { en: 'On the phone you have with you anyway', de: 'Auf dem Handy, das du sowieso dabeihast' } },
    { screen: 'laptop', asks: 'windows', name: { en: 'On the laptop', de: 'Am Laptop' }, text: { en: 'At your screen’s full refresh rate', de: 'Mit der vollen Bildwiederholrate deines Bildschirms' } },
  ],
  get: { en: 'Get Rubylight', de: 'Rubylight holen' },
  steps: { en: 'Your steps', de: 'Deine Schritte' },
  game: {
    en: 'The race was made for this website. It runs on your graphics chip and sends nothing.',
    de: 'Das Rennen ist für diese Website entstanden. Es läuft auf deinem Grafikchip und schickt nichts weg.',
  },
  source: { en: 'Its source code', de: 'Sein Quellcode' },
} as const satisfies { places: { screen: string; asks: string; name: Text; text: Text }[] } & Record<string, unknown>
