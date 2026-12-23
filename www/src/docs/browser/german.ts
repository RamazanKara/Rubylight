/** The guides are in English, and people ask in German too: "ruckelt", "kein Ton", "PC wird nicht gefunden". This turns
 *  such a question into the words the guides use. The search box says which ones, so nobody has to guess. */

/** What the guides call it, and how a German question begins the word: "ruckel" is in "ruckelt" and "ruckeln". A word
 *  with a dot counts as it stands, because longer ones mean something else. */
export const terms: readonly (readonly [english: string, german: string])[] = [
  // something isn't right
  ['stutter', 'ruckel ruckl stotter hakt stockt mikroruckler'],
  ['black screen', 'schwarz'],
  ['no', 'kein. keine. keinen.'],
  ['not', 'nicht.'],
  ['find', 'gefunden. findet. finden. finde.'],
  ['disconnects', 'bricht. abbruch abgebrochen verbindungsabbr'],
  ['crash', 'absturz abstuerz abgestuerzt stuerzt'],
  ['freeze', 'friert. einfrier eingefroren standbild haengt.'],
  ['blurred', 'unscharf unschaerfe verschwommen pixelig matschig'],
  ['washed out colors', 'blass ausgewaschen'],
  ['colors', 'farbe farben farbig'],
  ['antivirus', 'virenscanner virenschutz trojaner'],
  ['error', 'fehler fehlermeldung'],
  ['slow', 'langsam'],
  ['crackling', 'knackt knacken knistert'],
  // the picture and the sound
  ['sound', 'ton. toene. klang'],
  ['surround sound', 'raumklang'],
  ['volume', 'lautstaerke leise. laut. lauter.'],
  ['microphone', 'mikro. mikrofon mikrophon'],
  ['headphones', 'kopfhoerer'],
  ['latency', 'verzoeger latenz eingabeverzoeger'],
  ['screen', 'bildschirm bild.'],
  ['virtual display', 'virtuell'],
  ['monitor', 'monitore. monitoren.'],
  ['dark', 'dunkel'],
  ['brightness', 'helligkeit'],
  ['frame rate', 'bildrate bilder. bildwiederhol'],
  ['resolution', 'aufloesung'],
  ['bitrate', 'datenrate'],
  // where, on what and with whom
  ['pair', 'koppel gekoppelt kopplung verbinden. verbinde. verbunden.'],
  ['connection', 'verbindung'],
  ['away from home', 'unterwegs auswaerts ausserhalb'],
  ['port forwarding', 'portfreigabe portweiterleitung'],
  ['Wi-Fi', 'wlan funknetz'],
  ['network', 'netzwerk heimnetz'],
  ['cable', 'kabel'],
  ['phone', 'handy. handys. smartphone mobiltelefon'],
  ['TV', 'fernseh'],
  ['device', 'geraet'],
  ['friend', 'freund kumpel'],
  ['guest', 'gast. gaest'],
  ['invite', 'einlad'],
  ['together', 'zusammen zweit gemeinsam'],
  ['split-screen', 'geteilt'],
  // the hands
  ['controls', 'steuer'],
  ['keyboard', 'tastatur'],
  ['mouse', 'maus'],
  ['pen', 'stift'],
  ['vibration', 'vibri'],
  ['button', 'knopf knoepf tasten.'],
  // what one wants to do
  ['install', 'installier'],
  ['uninstall', 'deinstall'],
  ['set up', 'einricht eingerichtet'],
  ['settings', 'einstell'],
  ['update', 'aktualisier'],
  ['reset', 'zuruecksetz vergessen'],
  ['password', 'passwort kennwort'],
  ['wake', 'weck aufweck aufwach hochfahren einschalt'],
  ['sleep', 'ruhezustand schlaf energiespar'],
  ['disconnect', 'trennen. trenne. getrennt.'],
  ['quit', 'beend'],
  ['continue', 'fortsetz weiterspiel'],
  ['start', 'startet. starten. starte. gestartet.'],
  ['files', 'datei'],
  ['folder', 'ordner'],
  ['clipboard', 'zwischenablage kopier'],
  ['send', 'schick senden. sende. uebertrag'],
  ['game', 'spiel'],
  ['cover art', 'titelbild'],
  ['driver', 'treiber'],
  ['graphics card', 'grafikkarte grafik'],
  ['language', 'sprache'],
  ['work', 'arbeit'],
  ['desktop', 'desktopmodus'],
]

/** German words that carry nothing. Most of them would be nonsense in an English question, and count only in a German one. */
const small = new Set(
  'ab aber alle alles als am an auch auf aus bei beim bin bitte bleibt da dann das dass dauernd dein deine dem den der des die dir du ein eine einem einen einer es etwas fuer geht gehen gibt habe haben hat hier ich ihr im immer in ins ist jetzt kann kein koennen laeuft laesst lassen machen macht mal man mehr mein meine meinem meinen meiner mich mir mit muss nach noch nur ob oder ohne ploetzlich pro schon sehr sein seit sekunde sich sie sind so soll staendig trotz ueber um und unter vom von vor warum was wenn werden wie wieder wieso will wird wo wurde zu zum zur zwischen funktioniert funktionieren bekomme mache moechte'.split(
    ' ',
  ),
)

/** Words that only a German question has, whatever else is in it. */
const german = new Set('ich nicht kein keine keinen wie warum wieso geht funktioniert mein meine meinem meinen auf und ohne laeuft wird'.split(' '))

const plain = (text: string) =>
  text
    .toLowerCase()
    .replaceAll('ä', 'ae')
    .replaceAll('ö', 'oe')
    .replaceAll('ü', 'ue')
    .replaceAll('ß', 'ss')
    .replaceAll(/[^a-z0-9]/g, '')

const known = terms.flatMap(([english, words]) => words.split(/\s+/).map((word) => ({ english, start: word.replace('.', ''), whole: word.endsWith('.') })))

/** What a German word is called in the guides. The longest beginning wins: "bildrate" is not the picture. */
function find(word: string): string | undefined {
  const fits = known.filter(({ start, whole }) => (whole ? word === start : word.startsWith(start)))
  return fits.sort((a, b) => b.start.length - a.start.length)[0]?.english
}

/** A German question in the words of the guides; undefined when it isn't German. What has no other name in the guides,
 *  such as HDR or Steam, stays as it was typed. */
export function english(question: string): string | undefined {
  const words = question.split(/\s+/).flatMap((typed) => (plain(typed) ? [{ typed, word: plain(typed) }] : []))
  const said = words.map(({ typed, word }) => ({ typed, word, term: find(word) }))
  if (!said.some(({ word, term }) => term || german.has(word))) return undefined
  const asked = new Set(said.flatMap(({ typed, word, term }) => (term ? term.split(' ') : small.has(word) ? [] : [typed])))
  // "PC wird nicht gefunden"
  if (asked.has('not') && asked.delete('find')) {
    asked.delete('not')
    return ['cannot find', ...asked].join(' ')
  }
  if (asked.size === 0) return undefined
  // "geht nicht" and nothing else: the pages with the problems
  return [...asked].every((word) => word === 'not' || word === 'no') ? 'problems fixes' : [...asked].join(' ')
}
