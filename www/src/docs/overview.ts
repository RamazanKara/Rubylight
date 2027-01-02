/** Reads the task lists of a documentation index ("I want to … | Read …"), so that the overview pages show them
 *  their own way and still follow the documents. */

import type { Element, Root } from 'hast'
import { visit } from 'unist-util-visit'
import { apostrophes, type Document, plain } from './markdown.ts'
import type { Resolve } from './links.ts'

export interface Link {
  text: string
  href: string
}

export interface Task {
  /** What somebody wants to do, or the name of a page. */
  text: string
  href: string
  /** Further places that help with the same thing. */
  more: Link[]
  /** What a page is about, where the list says so. */
  about?: string
}

export interface Topic {
  id: string
  title: string
  /** Former ids that still have to lead here. */
  anchors: string[]
  tasks: Task[]
}

/** Lines of the indexes that are long or full of terms, in words that are quicker to read. A line that changes in the
 *  document no longer matches and is shown as it is. */
const clearer: Record<string, string> = {
  'Install Rubylight on Windows, or run it without installing': 'Install Rubylight on Windows or run a portable copy',
  'Move from another Moonlight host, or keep it and try Rubylight beside it': 'Switch from Sunshine, Apollo or Vibepollo',
  'Pick a client for my device': 'Find the right app for my device',
  'Stream isolated Windows apps or manage second desktop permissions': 'Work in Windows apps while someone else uses the PC',
  'Switch active monitors during a stream (Ctrl+Alt+Shift+F1–F12)': 'Switch monitors during a stream',
  'Mix game and party voice volume, duck game sound or mirror sound to PC speakers': 'Mix game sound and voices',
  'Choose the co-op helper for a supported background game': 'Play a game in the background',
  'Send PCM or Dolby Digital to a receiver, use 7.1.4, stream game-only sound or play on PC speakers too': 'Send surround sound to a receiver, or only the game’s sound',
  'Get DualSense haptics, speaker and microphone, or Steam Deck trackpads and back grips': 'Use everything a DualSense or a Steam Deck has',
  'Know what Nightjar can do with my host': 'See everything Nightjar can do',
  'Stream isolated Windows apps in Second desktop': 'Work in Windows apps on the PC',
  'Use the Control Center during a stream, or leave a game': 'Use the menu during a stream, or leave a game',
  'Wake or put the PC to sleep, or install a host update with one tap': 'Wake the PC, put it to sleep or update it',
  'Switch captured PC monitors live during a stream (Ctrl+Alt+Shift+F1–F12)': 'Switch between the PC’s monitors during a stream',
  'Run Nightjar on macOS (Own Space, VideoToolbox, MetalFX, native Metal PyroWave)': 'Use Nightjar on a Mac',
  'Wake a sleeping PC from away (Android or desktop, or act as a LAN wake relay)': 'Wake a sleeping PC while you’re away',
  'Mix game and voice audio, ducking, per-guest pan or PC speakers (Couch Party Audio)': 'Mix game sound and voices',
  'Load a custom Vulkan GPU driver on Snapdragon Adreno or ARM Mali / MediaTek': 'Load another graphics driver on Android',
  'See camera turns on the next refresh with Frame Warp 2 (3D projection)': 'See camera turns sooner with Frame Warp',
  'Set up a controller, outer dead zone, gyro, touch, mouse, keyboard or pen': 'Set up a controller, gyro, touch, mouse, keyboard or pen',
  'Use a zero-latency client-side cursor (Android Local cursor and desktop Captured mode)': 'Have the mouse pointer drawn on the device',
  'Use a physical Steam Controller (2026) over USB or its wireless puck': 'Use a Steam Controller',
  'Set up on-screen controls, mobile FPS touch zones or custom KBM buttons': 'Set up on-screen controls',
}

/** The lines of `clearer` that stand in none of the indexes any more. */
export function outdated(indexes: readonly Document[]): string[] {
  const lines = new Set<string>()
  for (const { tree } of indexes) visit(tree, 'element', (cell) => void (cell.tagName === 'td' && lines.add(plain(cell))))
  return Object.keys(clearer).filter((line) => !lines.has(line))
}

const elements = (nodes: Root['children']) => nodes.filter((node): node is Element => node.type === 'element')

function linksIn(node: Element, file: string, resolve: Resolve): Link[] {
  const found: Link[] = []
  visit(node, 'element', (child) => {
    if (child.tagName !== 'a') return
    const target = resolve(file, String(child.properties['href'] ?? ''))
    if (target.kind === 'site' || target.kind === 'out') found.push({ text: apostrophes(plain(child)), href: target.href })
  })
  return found
}

/** The sections of an index with their tables. Paragraphs are left out: the overview pages have words of their own. */
export function topics(document: Document, file: string, resolve: Resolve): Topic[] {
  const found: Topic[] = []
  for (const node of elements(document.tree.children)) {
    if (node.tagName === 'h2') {
      const anchors: string[] = []
      visit(node, 'element', (child) => void (child !== node && child.properties['id'] && anchors.push(String(child.properties['id']))))
      found.push({ id: String(node.properties['id']), title: plain(node), anchors, tasks: [] })
      continue
    }
    const topic = found.at(-1)
    if (!topic) continue
    if (node.tagName === 'p') visit(node, 'element', (child) => void (child.tagName === 'span' && child.properties['id'] && topic.anchors.push(String(child.properties['id']))))
    if (node.tagName !== 'table') continue
    visit(node, 'element', (row) => {
      if (row.tagName !== 'tr') return
      const [first, second] = elements(row.children).filter(({ tagName }) => tagName === 'td')
      if (!first || !second) return
      const pages = linksIn(first, file, resolve)
      const [target, ...more] = pages.length > 0 ? pages : linksIn(second, file, resolve)
      if (!target) return
      const text = plain(first)
      if (pages.length > 0) topic.tasks.push({ text: apostrophes(target.text), href: target.href, more, about: apostrophes(plain(second)) })
      else topic.tasks.push({ text: apostrophes(clearer[text] ?? text), href: target.href, more })
    })
  }
  return found
}

/** The parts of an index that are text and not lists, such as its credits: everything from a heading without a table
 *  to the next heading. */
export function prose(document: Document, found: readonly Topic[]): Document {
  const texts = new Set(found.filter(({ tasks }) => tasks.length === 0).map(({ id }) => id))
  const children: Element[] = []
  let taken = false
  for (const node of elements(document.tree.children)) {
    if (node.tagName === 'h2') taken = texts.has(String(node.properties['id']))
    if (taken) children.push(node)
  }
  return { ...document, tree: { ...document.tree, children } }
}
