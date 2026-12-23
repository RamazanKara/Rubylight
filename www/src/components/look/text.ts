import type { Text } from '@/data/text.ts'

/** The words around a picture that comes up as large as the window. */
export const look = {
  open: { en: 'Show it large', de: 'Groß ansehen' },
  title: { en: 'The whole picture', de: 'Das ganze Bild' },
  close: { en: 'Close', de: 'Schließen' },
} satisfies Record<string, Text>
