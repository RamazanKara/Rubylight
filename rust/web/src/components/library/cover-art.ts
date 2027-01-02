// Which cover an app has and how one without looks. Pure: the quick switcher, and with it lib/api.ts,
// loads this without the console's dialogs.
import type { App } from '../../lib/api';
import { initials } from '../../lib/initials';

/** Hues (OKLCH degrees) a cover without art is tinted with: red, amber, green, teal, cyan, blue, violet, magenta. */
const COVER_HUES = [25, 70, 145, 180, 215, 255, 295, 335];

/**
 * How a cover without art looks: a tint picked from the name, so the same game
 * keeps its colour; the Desktop and Big Picture get a picture instead of letters.
 */
export function placeholder(name: string): { hue: number; letters: string; icon: 'monitor' | 'gamepad' | 'library' | null } {
  const key = name.trim().toLowerCase();
  let hash = 0;
  for (const char of key) hash = (hash * 31 + (char.codePointAt(0) ?? 0)) >>> 0;
  return {
    hue: COVER_HUES[hash % COVER_HUES.length] ?? COVER_HUES[0]!,
    letters: initials(name),
    icon: key === 'desktop' ? 'monitor' : isPlayniteMenu(key) || isPlayCaddyMenu(key) ? 'library' : key.includes('big picture') ? 'gamepad' : null,
  };
}

export function isPlayniteMenu(key: string): boolean {
  return /^(playnite \(fullscreen\)|playnite fullscreen|playnite big picture)$/.test(key);
}

export function isPlayCaddyMenu(key: string): boolean {
  return /^(playcaddy \(fullscreen\)|playcaddy fullscreen)$/.test(key);
}

/** A short hash of the cover path, so a new cover is not served from the cache. */
export function coverVersion(path: string): string {
  let hash = 5381;
  for (let index = 0; index < path.length; index++) hash = ((hash * 33) ^ path.charCodeAt(index)) >>> 0;
  return hash.toString(36);
}

/** The pictures Rubylight brings for Desktop, Steam Big Picture and apps without a cover. */
const BROUGHT = /^(\.\/assets\/)?(box|desktop|desktop-alt|steam|playnite_boxart)\.png$/i;

/** What Desktop and Steam Big Picture go back to without a cover, for the clients that show it; '' for a game. */
export function broughtPicture(name: string): string {
  const { icon } = placeholder(name);
  const key = name.trim().toLowerCase();
  return icon === 'monitor' ? 'desktop.png' : icon === 'gamepad' ? 'steam.png' : isPlayniteMenu(key) ? 'playnite_boxart.png' : '';
}

/** The app's own cover on the host; '' when it has none and gets a drawn one, as in Nightjar. */
export function coverPath(app: Pick<App, 'image-path'>): string {
  const path = app['image-path'];
  return typeof path === 'string' && !BROUGHT.test(path) ? path : '';
}
