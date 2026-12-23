/** The version of Rubylight and Nightjar that the pages describe, and the day they were last compared with the code and the
 *  guides: the pictures, whatever is called new, the cards and devices on /works/ and the privacy pages. The number stands
 *  only here. Downloads don't use it, they name the release that GitHub has (releases.ts). */

import type { Lang } from '../i18n/routes.ts'

export const checked = { version: '8.1', day: '2026-12-23' }

const formats: Record<Lang, Intl.DateTimeFormat> = {
  en: new Intl.DateTimeFormat('en-US', { dateStyle: 'long', timeZone: 'UTC' }),
  de: new Intl.DateTimeFormat('de-DE', { dateStyle: 'long', timeZone: 'UTC' }),
}

/** That day in words: December 22, 2026, 22. Dezember 2026. */
export const checkedOn = (lang: Lang) => formats[lang].format(new Date(checked.day))
