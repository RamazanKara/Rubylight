/** The words around a little room that is opened large (Room.astro). What is said about it stands in data/rooms.ts. */

import type { Text } from '@/data/text.ts'

export const room = {
  close: { en: 'Close', de: 'Schließen' },
  again: { en: 'Show it again', de: 'Noch einmal zeigen' },
  back: { en: 'Previous', de: 'Zurück' },
  on: { en: 'Next', de: 'Weiter' },
  guide: { en: 'How to use it', de: 'So benutzt du es (Englisch)' },
} satisfies Record<string, Text>
