/** /llms.txt, for AI assistants that are asked about Rubylight or Nightjar (llmstxt.org). llms.txt beside this file says the
 *  rest, the features come from data/features.ts. */

import { where } from '../components/features/text.ts'
import { features } from '../data/features.ts'

export const llms = (text: string) =>
  text.replace('{features}', () => features.map(({ name, text, guide, ...about }) => `- [${name.en}](https://rubylight.de/docs/${guide}): ${text.en} (${where(about, 'en')})`).join('\n'))
