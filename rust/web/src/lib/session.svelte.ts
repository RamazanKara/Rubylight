// Who is signed in, and what the host is: shared by the shell and pages.
import {
  ApiError,
  api,
  type Metadata,
  type PendingPairing,
  type SessionGuestsStatus,
  type SessionStatus,
} from './api';
import { marked } from './format';
import { navigate, route } from './router.svelte';
import type { LiveState } from './shell';

const STATUS_FRESH_MS = 2500;
let lastStatusAt = 0;
let statusFlight: Promise<SessionStatus> | null = null;
let metadataFlight: Promise<Metadata> | null = null;

export const session = $state({
  state: 'checking' as 'checking' | 'unavailable' | 'signed-out' | 'needs-setup' | 'signed-in',
  error: '',
  metadata: null as Metadata | null,
  pending: [] as PendingPairing[],
  /** Waiting/active guest joins for the running game, shown as a global banner outside Home. */
  guestStatus: null as SessionGuestsStatus | null,
  /**
   * Signed in, but the host stopped answering (it stopped or restarts): the shell shows
   * "Cannot connect" over the page, which keeps its unsaved edits, until the host answers.
   */
  reconnecting: false,
  /** What plays now, for the shell's live badge; null until the host said, and when it could not. */
  live: null as LiveState | null,
});

const PUBLIC = ['/login', '/setup'];

/** A request that never got an answer: the host is not running or not reachable. A refusal is an answer. */
export function unreachable(error: unknown): boolean {
  return error instanceof TypeError || (error instanceof ApiError && error.status === 0);
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

export async function checkSession() {
  try {
    const status = await api.auth.status();
    session.error = '';
    session.reconnecting = false;
    if (!status.credentials_configured) {
      session.state = 'needs-setup';
      if (route.path !== '/setup') navigate('/setup', { replace: true });
      return;
    }
    if (!status.authenticated) {
      signedOut();
      return;
    }
    await api.auth.resume();
    session.state = 'signed-in';
    if (PUBLIC.includes(route.path)) navigate('/', { replace: true });
    refreshMetadata().catch(() => {});
    // A device waiting for a PIN shows at once, not on the shell's next poll.
    refreshPending().catch(() => {});
    void refreshLive(true).then(() => refreshGuests());
  } catch (error) {
    session.error = message(error);
    // A signed-in console keeps its page under the notice; it is back when the host answers.
    if (session.state === 'signed-in' && unreachable(error)) session.reconnecting = true;
    else session.state = 'unavailable';
  }
}

export function signedOut() {
  session.state = 'signed-out';
  session.metadata = null;
  session.pending = [];
  session.live = null;
  session.guestStatus = null;
  lastStatusAt = 0;
  statusFlight = null;
  metadataFlight = null;
  if (route.path !== '/login') {
    const hash = typeof location === 'undefined' ? '' : location.hash;
    const target = route.path + route.search + hash;
    const back = target === '/' ? '' : `?next=${encodeURIComponent(target)}`;
    navigate(`/login${back}`, { replace: true, force: true });
  }
}

export function refreshMetadata(): Promise<Metadata> {
  if (metadataFlight) return metadataFlight;
  const run = api
    .metadata()
    .then((metadata) => {
      session.metadata = metadata;
      return metadata;
    })
    .finally(() => {
      if (metadataFlight === run) metadataFlight = null;
    });
  metadataFlight = run;
  return run;
}

/** Pairing requests waiting for a PIN, shown on every page. */
export async function refreshPending() {
  if (session.state !== 'signed-in') return;
  session.pending = (await api.clients.pending()).requests;
}

/**
 * Reads `/api/session/status` once for concurrent callers (Home, Sessions and Library polls
 * alongside the shell heartbeat) and keeps `session.live` fresh so the heartbeat skips redundant polls.
 */
export function fetchSessionStatus(): Promise<SessionStatus> {
  if (statusFlight) return statusFlight;
  const run = api.sessions
    .status()
    .then((status) => {
      lastStatusAt = Date.now();
      session.live = { streams: status.activeSessions, app: status.appRunning ? status.appName : '' };
      return status;
    })
    .finally(() => {
      if (statusFlight === run) statusFlight = null;
    });
  statusFlight = run;
  return run;
}

/** What plays now, for the command bar's live badge. Never an error of its own: the pages report those. */
export async function refreshLive(force = false) {
  if (session.state !== 'signed-in') return;
  if (!force && session.live !== null && Date.now() - lastStatusAt < STATUS_FRESH_MS) return;
  try {
    if (!force && statusFlight) {
      await statusFlight;
      return;
    }
    // After the pairing requests' await, so marked here: the poll's own mark covers only its first request.
    const status = await marked(() => api.sessions.status());
    lastStatusAt = Date.now();
    session.live = { streams: status.activeSessions, app: status.appRunning ? status.appName : '' };
  } catch {
    session.live = null;
  }
}

/** Waiting guest joins for the running game, shown on every page outside Home. */
export async function refreshGuests() {
  if (session.state !== 'signed-in') return;
  if (!session.live?.app) {
    session.guestStatus = null;
    return;
  }
  try {
    session.guestStatus = await marked(() => api.sessionGuests.status());
  } catch {
    session.guestStatus = null;
  }
}

/**
 * The shell's poll: the pairing requests and what plays now while the host answers. A request that gets no
 * answer at all asks the host for the sign-in state, which shows "Cannot connect" if that
 * fails too; from then on the poll asks until the host is back.
 */
export async function heartbeat(): Promise<void> {
  if (session.state === 'unavailable' || session.reconnecting) return checkSession();
  try {
    await refreshPending();
  } catch (error) {
    if (unreachable(error)) await checkSession();
    return;
  }
  await refreshLive();
  // Home polls /api/session-guests itself; the shell banner only appears outside Home.
  if (route.path !== '/') await refreshGuests();
}
