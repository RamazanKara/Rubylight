/** The still pictures of the paper house (scene/stills.mjs takes them). */

import type { ImageMetadata } from 'astro'
import { fly, fold, ready } from '@/data/one.ts'

const files = import.meta.glob<ImageMetadata>('../../assets/stills/*.avif', { eager: true, import: 'default' })

export function still(name: string): ImageMetadata {
  const file = files[`../../assets/stills/${name}.avif`]
  if (!file) throw new Error(`src/assets/stills/${name}.avif is missing: scene/stills.mjs makes it`)
  return file
}

/** One picture on its way: what is shown of it, and from which millisecond on. */
export const flying = [
  { from: 0, name: 'one-monitor' },
  { from: fold, name: 'one-pieces' },
  { from: fold + fly, name: 'one-opening' },
  { from: ready, name: 'one-handheld' },
]
