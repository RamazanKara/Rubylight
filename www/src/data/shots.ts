/** The apps' real screens for this site. Made by tools/shots, never drawn by hand; the library in them is a sample. */

import type { ImageMetadata } from 'astro'
import type { Lang } from '@/i18n/routes.ts'
import type { Text } from './text.ts'

interface Shot {
  /** What is on it, for people who can't see it. */
  alt: Text
  /** By language, then by time of day. Day may be missing where the app only has a night look, as on TVs. */
  files: Record<Lang, { night: ImageMetadata; day?: ImageMetadata }>
}

const pictures = import.meta.glob<ImageMetadata>('../assets/shots/*.webp', { eager: true, import: 'default' })

function files(id: string, lang: Lang): Shot['files'][Lang] {
  const night = pictures[`../assets/shots/${id}-${lang}-night.webp`]
  const day = pictures[`../assets/shots/${id}-${lang}-day.webp`]
  if (!night) throw new Error(`src/assets/shots/${id}-${lang}-night.webp is missing. tools/shots/README.md says how to make it.`)
  return day ? { night, day } : { night }
}

/** What each picture shows. Its name starts with the device. */
const alts: Record<string, Text> = {
  'phone-home': {
    en: 'Nightjar on a phone: the last game, Racing Game, fills the upper half of Home with a Resume button. The recently played games are below.',
    de: 'Nightjar auf dem Handy: Das letzte Spiel, Racing Game, füllt die obere Hälfte der Startseite, mit dem Knopf „Fortsetzen“. Darunter stehen die zuletzt gespielten Spiele.',
  },
  'tv-home': {
    en: 'Nightjar on a TV: the last game, Racing Game, fills the whole screen. The Resume button is selected, and the recently played games are in a row below.',
    de: 'Nightjar auf dem Fernseher: Das letzte Spiel, Racing Game, füllt den ganzen Bildschirm. Der Knopf „Fortsetzen“ ist ausgewählt, darunter stehen die zuletzt gespielten Spiele in einer Reihe.',
  },
  'desktop-controllers': {
    en: 'The controller settings on a computer: on a drawing of the connected PlayStation controller, everything lights up that is pressed, and around it are its triggers, sticks, touchpad, buttons, motion, vibration and shortcuts. A circle below shows where the left stick stands, and two bars how much of it reaches the game.',
    de: 'Die Controller-Einstellungen am Computer: Auf einer Zeichnung des angeschlossenen PlayStation-Controllers leuchtet, was gedrückt ist, und ringsum stehen Trigger, Analogsticks, Touchpad, Tasten, Bewegung, Vibration und Kürzel. Darunter zeigt ein Kreis, wo der linke Stick steht, und zwei Balken, wie viel davon im Spiel ankommt.',
  },
  'console-home': {
    en: 'Rubylight Home shows Racing Game on the living room TV in 4K at 60 fps. The controls to leave, pause or quit the game sit above the library.',
    de: 'Rubylights Startseite zeigt Racing Game auf dem Wohnzimmer-TV in 4K mit 60 fps. Über der Bibliothek kannst du das Spiel verlassen, pausieren oder beenden.',
  },
}

/** A picture by its name. */
export function shotOf(id: string): Shot {
  const alt = alts[id]
  if (!alt) throw new Error(`src/data/shots.ts has no picture called ${id}.`)
  return { alt, files: { en: files(id, 'en'), de: files(id, 'de') } }
}
