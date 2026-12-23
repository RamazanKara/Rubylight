/** Which features have a little room of their own (assets/boxes): a film of twelve pictures side by side. */

const sheets = import.meta.glob<ImageMetadata>('../../assets/boxes/*.avif', { eager: true, import: 'default' })

const sheet = (id: string, time: 'night' | 'day') => sheets[`../../assets/boxes/${id}-${time}.avif`]

export const hasRoom = (id: string) => Boolean(sheet(id, 'night'))

/** The whole film of a room, which a page can cut a picture from. */
export function film(id: string, time: 'night' | 'day'): ImageMetadata {
  const found = sheet(id, time)
  if (!found) throw new Error(`There is no room for “${id}”.`)
  return found
}
