/**
 * What the play page's library shows and in which order: the running game, then the ones last played
 * in this browser, then the PC's own order; and the search over their titles. Pure, so
 * BrowserPlay.test.mjs tests it in Node.
 */
import type { AppEntry } from '../lib/webrtc/client';

export const RECENT_KEY = 'rubylight.play.recent';
const MAX_RECENT = 24;
/** A library this small fits the screen; a search field would only be in a remote's way. */
export const SEARCH_FROM = 9;

/** The ids of the games last played here, newest first. */
export function loadRecent(storage?: Pick<Storage, 'getItem'>): string[] {
  try {
    const ids: unknown = JSON.parse((storage ?? localStorage).getItem(RECENT_KEY) ?? '[]');
    return Array.isArray(ids) ? ids.filter((id): id is string => typeof id === 'string').slice(0, MAX_RECENT) : [];
  } catch {
    return [];
  }
}

export function savePlayed(id: string, storage?: Pick<Storage, 'getItem' | 'setItem'>) {
  try {
    const ids = [id, ...loadRecent(storage).filter((other) => other !== id)].slice(0, MAX_RECENT);
    (storage ?? localStorage).setItem(RECENT_KEY, JSON.stringify(ids));
  } catch {
    // Not remembered; the order stays the PC's.
  }
}

export function recentFirst(apps: readonly AppEntry[], recent: readonly string[]): AppEntry[] {
  const rank = (app: AppEntry) => {
    if (app.running) return -1;
    const at = recent.indexOf(app.id);
    return at < 0 ? recent.length : at;
  };
  // Stable: games of the same rank stay in the PC's order.
  return [...apps].sort((a, b) => rank(a) - rank(b));
}

const plain = (text: string) => text.normalize('NFD').replace(/\p{Mn}/gu, '').toLowerCase();

/** The games with every word of `query` in their title, whatever the case and the accents. */
export function matching(apps: readonly AppEntry[], query: string): readonly AppEntry[] {
  const words = plain(query).split(/\s+/).filter(Boolean);
  return words.length ? apps.filter((app) => words.every((word) => plain(app.title).includes(word))) : apps;
}

/** Share the signalling socket with launch. Only the latest visible tiles wait behind a request. */
export function coverQueue(load: (app: AppEntry) => Promise<void>) {
  let pending = new Map<string, AppEntry>();
  let busy = false;
  async function drain() {
    busy = true;
    try {
      while (pending.size) {
        const app = pending.values().next().value!;
        pending.delete(app.id);
        await load(app);
      }
    } finally {
      busy = false;
    }
  }
  return (tiles: AppEntry[]) => {
    pending = new Map(tiles.filter(app => app.artworkAvailable).map(app => [app.id, app]));
    if (!busy) void drain();
  };
}
