/** Reads names out of the repository's contributor lists, so that the credits page never lags behind them. */

/** The GitHub names under one "## heading" of a list, in its order. */
export function names(list: string, heading: string): string[] {
  // A Windows checkout may end the list's lines with CR LF.
  const section = list.replaceAll('\r\n', '\n').split(/^## /m).find((part) => part.startsWith(`${heading}\n`))
  if (!section) throw new Error(`The contributor list has no section “${heading}” any more. The credits page (www/src/components/legal/people.ts) reads it.`)
  return [...section.matchAll(/\[([^\]]+)\]\(https:\/\/github\.com\/([\w-]+)\)/g)].filter(([, name, account]) => name === account).map(([, name]) => name as string)
}

/** All of them once, whatever capitals a list uses, from A to Z. */
export function everybody(...lists: string[][]): string[] {
  const all = new Map(lists.flat().map((name) => [name.toLowerCase(), name]))
  return [...all.values()].sort((a, b) => a.localeCompare(b, 'en', { sensitivity: 'base' }))
}
