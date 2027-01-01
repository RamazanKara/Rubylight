/** Words that stand on every page. A page's own text lives next to the page. */

import type { Lang } from './routes.ts'

interface Shared {
  skip: string
  menu: string
  nav: { features: string; pc: string; works: string; nightjar: string; docs: string; source: string; get: string; main: string }
  theme: { label: string; day: string }
  /** `home` is for pages that have no counterpart: the link leads to the start then. */
  language: { label: string; home: string; other: string }
  leaves: string
  footer: {
    start: string
    help: string
    project: string
    small: string
    links: {
      features: string
      pc: string
      nightjar: string
      files: string
      works: string
      play: string
      docs: string
      nightjarDocs: string
      releases: string
      issues: string
      ideas: string
      security: string
      source: string
      contributors: string
      credits: string
      donate: string
      privacy: string
      legal: string
      signing: string
    }
    history: string
    independent: string
    licence: string
  }
}

export const shared: Record<Lang, Shared> = {
  en: {
    skip: 'Skip to content',
    menu: 'Menu',
    nav: { features: 'Features', pc: 'PC or Mac', works: 'Devices', nightjar: 'Nightjar', docs: 'Help', source: 'GitHub', get: 'Download', main: 'Main' },
    theme: { label: 'Time of day', day: 'Day' },
    language: { label: 'Diese Seite auf Deutsch', home: 'Startseite auf Deutsch', other: 'Deutsch' },
    leaves: 'leads to another site',
    footer: {
      start: 'Get started',
      help: 'Help',
      project: 'Project',
      small: 'Legal',
      links: {
        features: 'All features',
        pc: 'Rubylight for PC or Mac',
        nightjar: 'Nightjar for your screens',
        files: 'All files',
        works: 'Cards and devices',
        play: 'Take the wheel',
        docs: 'Rubylight guides',
        nightjarDocs: 'Nightjar guides',
        releases: 'What’s new',
        issues: 'Report a problem',
        ideas: 'Vote for the next features',
        security: 'Report a security problem',
        source: 'Source code',
        contributors: 'Everyone who helped',
        credits: 'Credits and licenses',
        donate: 'Support the project',
        privacy: 'Privacy',
        legal: 'Legal notice',
        signing: 'Code signing',
      },
      history:
        'Rubylight, formerly Butterpollo, began as a fork of Vibepollo. Thanks to Nonary for Vibepollo, ClassicOldSong for Apollo, and LizardByte and the Sunshine contributors. Nightjar is a fork of Moonlight Android by Cameron Gutman, Diego Waxemberg, Aaron Neyer, Andrew Hennessy and contributors.',
      independent:
        'Rubylight and Nightjar are independent projects by RamazanKara. Other product names belong to their owners and only say what works together.',
      licence: 'Open source under GPL-3.0',
    },
  },
  de: {
    skip: 'Zum Inhalt springen',
    menu: 'Menü',
    nav: { features: 'Funktionen', pc: 'PC oder Mac', works: 'Geräte', nightjar: 'Nightjar', docs: 'Hilfe', source: 'GitHub', get: 'Herunterladen', main: 'Hauptmenü' },
    theme: { label: 'Tageszeit', day: 'Tag' },
    language: { label: 'This page in English', home: 'Start page in English', other: 'English' },
    leaves: 'führt zu einer anderen Seite',
    footer: {
      start: 'Loslegen',
      help: 'Hilfe',
      project: 'Projekt',
      small: 'Rechtliches',
      links: {
        features: 'Alle Funktionen',
        pc: 'Rubylight für PC oder Mac',
        nightjar: 'Nightjar für deine Geräte',
        files: 'Alle Dateien',
        works: 'Karten und Geräte',
        play: 'Selbst fahren',
        docs: 'Anleitungen zu Rubylight (Englisch)',
        nightjarDocs: 'Anleitungen zu Nightjar (Englisch)',
        releases: 'Was ist neu (Englisch)',
        issues: 'Problem melden',
        ideas: 'Über neue Funktionen abstimmen',
        security: 'Sicherheitslücke melden',
        source: 'Quellcode',
        contributors: 'Alle, die geholfen haben',
        credits: 'Mitwirkende und Lizenzen',
        donate: 'Projekt unterstützen',
        privacy: 'Datenschutz',
        legal: 'Impressum',
        signing: 'Signierte Downloads (Englisch)',
      },
      history:
        'Rubylight, früher Butterpollo, begann als Fork von Vibepollo. Danke an Nonary für Vibepollo, ClassicOldSong für Apollo sowie LizardByte und alle, die an Sunshine mitgewirkt haben. Nightjar ist ein Fork von Moonlight Android von Cameron Gutman, Diego Waxemberg, Aaron Neyer, Andrew Hennessy und weiteren.',
      independent:
        'Rubylight und Nightjar sind unabhängige Projekte von RamazanKara. Andere Produktnamen gehören ihren Inhabern und sagen nur, was zusammen funktioniert.',
      licence: 'Quelloffen unter GPL-3.0',
    },
  },
}
