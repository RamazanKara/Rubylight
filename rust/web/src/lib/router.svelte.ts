import { tick } from 'svelte';

// History routing for the console's handful of pages.

/**
 * Pages that moved, by their old path. A link or bookmark to one opens the page that took its place,
 * and the address bar shows the new path. /maintenance was the page called Help.
 */
export const MOVED: Readonly<Record<string, string>> = { '/maintenance': '/help' };

/** A console address with trailing slashes trimmed and moved paths replaced. */
export function canonical(to: string): string {
  const end = to.search(/[?#]/);
  const path = end === -1 ? to : to.slice(0, end);
  const trimmed = path.length > 1 ? path.replace(/\/+$/, '') : path;
  const moved = MOVED[trimmed] ?? trimmed;
  return moved !== path ? moved + (end === -1 ? '' : to.slice(end)) : to;
}

let index = typeof history === 'undefined' ? 0 : (history.state?.rubylightIndex ?? 0);
if (typeof history !== 'undefined' && typeof location !== 'undefined') {
  history.replaceState({ ...history.state, rubylightIndex: index }, '', canonical(location.pathname + location.search + location.hash));
}

export const route = $state({
  path: typeof location === 'undefined' ? '/' : location.pathname,
  search: typeof location === 'undefined' ? '' : location.search,
  hash: typeof location === 'undefined' ? '' : location.hash,
});

const TITLES: Record<string, string> = {
  '/': 'Home',
  '/library': 'Games',
  '/library/import': 'Add games',
  '/workstations': 'Second desktop',
  '/devices': 'Devices',
  '/settings': 'Settings',
  '/logs': 'Logs',
  '/help': 'Help',
  '/troubleshoot': 'Troubleshoot',
  '/sessions': 'Sessions',
  '/clips': 'Clips',
  '/stream': 'Stream in the browser',
  '/tokens': 'API tokens',
  '/webhooks': 'Webhooks',
  '/login': 'Sign in',
  '/setup': 'Set up Rubylight',
};

/** The tab title for a path: the page's name, so history and bookmarks read as pages, not one title. */
export function titleFor(path: string): string {
  const clean = canonical(path).split(/[?#]/)[0] ?? path;
  // A game and a settings category have addresses of their own, under their page's name.
  const label = TITLES[clean] ?? TITLES[/^\/(?:library|settings)(?=\/)/.exec(clean)?.[0] ?? ''];
  return label ? `${label} · Rubylight` : 'Rubylight';
}

function applyTitle(path: string) {
  if (typeof document !== 'undefined') document.title = titleFor(path);
}
applyTitle(route.path);

/** Asked before leaving the page in the app (e.g. unsaved changes). */
type Guard = (to: string) => boolean | Promise<boolean>;
let guard: Guard | null = null;
/** The entry a restoring history.go lands on; its popstate is ours and changes nothing. */
let restoring: number | null = null;
let deciding = false;

const indexOf = () => history.state?.rubylightIndex ?? 0;

/** Install a guard; returns a function that removes it. */
export function guardNavigation(check: Guard): () => void {
  guard = check;
  return () => {
    if (guard === check) guard = null;
  };
}

function sync() {
  const moved = canonical(location.pathname);
  if (moved !== location.pathname) history.replaceState(history.state, '', moved + location.search + location.hash);
  route.path = location.pathname;
  route.search = location.search;
  route.hash = location.hash;
  applyTitle(route.path);
}
/** The guard's answer; `moved` is a leave whose page a Back or Forward has already chosen. */
type Answer = 'leave' | 'stay' | 'moved';

/**
 * Ask the guard about leaving for `to`. A Back or Forward pressed while it is open has already moved
 * the address, so the answer settles both: leave adopts the address as the page (`moved`), stay walks
 * the history back to the page shown.
 */
async function ask(to: string, popped: boolean): Promise<Answer> {
  deciding = true;
  let leave = false;
  try {
    leave = (await guard?.(to)) ?? true;
  } catch {
    leave = false;
  } finally {
    deciding = false;
  }
  const current = indexOf();
  const moved = current !== index;
  if (leave && (moved || popped)) {
    index = current;
    // Back and forward swap the page at once, with no transition: the browser restores the
    // scroll position as the entry changes, which a page drawn a frame later would lose.
    sync();
    return 'moved';
  }
  if (!leave && moved) {
    restoring = index;
    history.go(index - current);
  }
  return leave ? 'leave' : 'stay';
}

if (typeof window !== 'undefined') window.addEventListener('popstate', () => {
  const at = indexOf();
  if (restoring !== null) {
    const expected = restoring;
    restoring = null;
    if (at === expected) return;
  }
  if (!guard) {
    index = at;
    sync();
    return;
  }
  // The open question settles this move too.
  if (deciding) return;
  void ask(location.pathname + location.search, true);
});

/** The name a game's cover carries while it morphs into the game's page or back (App.svelte styles it). */
export const MORPH = 'game-cover';

/** The game whose page a path is, or null for every other page. */
export function gamePage(path: string): string | null {
  const uuid = match('/library/:uuid', path)?.uuid;
  return uuid && uuid !== 'new' && uuid !== 'import' ? uuid : null;
}

type Swap = { ready: Promise<void>; finished: Promise<void>; updateCallbackDone: Promise<void>; skipTransition: () => void };
type Transitions = { startViewTransition?: (update: () => Promise<void>) => Swap };

/** The first cover of this game in the window (AppCover's `data-cover`); one off-screen would fly in from outside. */
function coverInView(uuid: string): HTMLElement | null {
  for (const cover of document.querySelectorAll<HTMLElement>(`[data-cover="${CSS.escape(uuid)}"]`)) {
    const box = cover.getBoundingClientRect();
    if (box.width > 0 && box.bottom > 0 && box.right > 0 && box.top < innerHeight && box.left < innerWidth) return cover;
  }
  return null;
}

/**
 * The game whose cover may morph on this move: the one named by the link, or the one opened from the Games
 * grid or left for it. Any other page still has to load its games when it opens, so no cover awaits there.
 */
function morphing(from: string, to: string, cover?: string): string | null {
  if (cover) return cover;
  if (match('/library', from)) return gamePage(to);
  return match('/library', to) ? gamePage(from) : null;
}

/**
 * Draws the next page. A cover in the window morphs into its game's page and back, through a View
 * Transition. That one holds a picture over the whole window which takes every click until it is done, so
 * every other move swaps the page at once and lets it fade up in place (console.css); so does a move whose
 * cover turns out to have no place on the next page. Where the browser has no transitions, or motion is
 * reduced, `update` runs at once too, and one the browser skips still runs it.
 */
function transition(from: string, to: string, update: () => void, cover?: string) {
  // Typed here: a browser without them has no startViewTransition at all.
  const start = (document as unknown as Transitions).startViewTransition;
  const game = from === to ? null : morphing(from, to, cover);
  if (!start || !game || !coverInView(game) || matchMedia('(prefers-reduced-motion: reduce)').matches) {
    update();
    return;
  }
  // A name belongs to one element per snapshot: the cover carries it for its own page only.
  let named: HTMLElement | null = null;
  const name = () => {
    named = coverInView(game);
    if (named) named.style.viewTransitionName = MORPH;
  };
  const unname = () => {
    if (named) named.style.viewTransitionName = '';
    named = null;
  };
  name();
  const swap = start.call(document, async () => {
    unname();
    update();
    await tick();
    name();
    if (!named) {
      swap.skipTransition();
      return;
    }
    for (const part of document.querySelectorAll('main > *')) part.toggleAttribute('data-morphed', true);
  });
  swap.ready.catch(() => {});
  swap.updateCallbackDone.catch(() => {});
  swap.finished.then(unname, unname);
}

function go(to: string, replace: boolean, cover?: string) {
  const from = location.pathname;
  if (replace) history.replaceState({ ...history.state, rubylightIndex: index }, '', to);
  else history.pushState({ rubylightIndex: ++index }, '', to);
  const show = () => {
    sync();
    window.scrollTo(0, 0);
    if (location.hash) void tick().then(() => document.getElementById(location.hash.slice(1))?.scrollIntoView());
  };
  // A replaced entry is the page settling (a redirect, a new app saved): it gets no motion.
  if (replace) show();
  else transition(from, location.pathname, show, cover);
}

/**
 * Check the current draft before an action that leaves the page, such as signing out. A Back pressed
 * while the question is open does not call the action off: the answer was to leave.
 */
export async function mayLeave(to: string): Promise<boolean> {
  if (deciding) return false;
  if (!guard) return true;
  return (await ask(to, false)) !== 'stay';
}

export function navigate(to: string, options: { replace?: boolean; force?: boolean; cover?: string } = {}) {
  to = canonical(to);
  if (to === location.pathname + location.search + location.hash) return;
  if (!guard || options.force) {
    go(to, options.replace ?? false, options.cover);
    return;
  }
  if (deciding) return;
  // After a Back during the question the page is the one the Back chose, not the link's.
  void ask(to, false).then((answer) => {
    if (answer === 'leave') go(to, options.replace ?? false, options.cover);
  });
}

/** Match `/library/:uuid` style patterns; returns the parameters or null. */
export function match(pattern: string, path = route.path): Record<string, string> | null {
  const want = pattern.split('/').filter(Boolean);
  const have = path.split('/').filter(Boolean);
  if (want.length !== have.length) return null;
  const params: Record<string, string> = {};
  for (const [index, part] of want.entries()) {
    const value = have[index] ?? '';
    if (part.startsWith(':')) {
      try {
        params[part.slice(1)] = decodeURIComponent(value);
      } catch {
        return null;
      }
    }
    else if (part !== value) return null;
  }
  return params;
}

export function query(name: string): string | null {
  return new URLSearchParams(route.search).get(name);
}

/** Use on <a href> elements: same-origin clicks stay in the page. */
export function link(node: HTMLAnchorElement) {
  const onclick = (event: MouseEvent) => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const url = new URL(node.href, location.href);
    if (url.origin !== location.origin || node.target || url.pathname.startsWith('/api/')) return;
    event.preventDefault();
    navigate(url.pathname + url.search + url.hash);
  };
  node.addEventListener('click', onclick);
  return { destroy: () => node.removeEventListener('click', onclick) };
}
