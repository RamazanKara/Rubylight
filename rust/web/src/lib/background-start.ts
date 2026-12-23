/**
 * Whether a game can start in the background on this PC. The host answers (`Closed` in
 * rust/core/session/src/nucleus/mode.rs) and refuses a launch by the same rule, so the console never
 * guesses from the mode's name. Both sides' tests read that folder's `offers.json`.
 */
import { settingLink } from './quick-switch';

const CLOSED = ['invalid_mode', 'helper_cant_run', 'no_helper', 'windows_home', 'no_workstation', 'games_off', 'no_driver', 'checking', 'not_ready'] as const;

export interface BackgroundStart {
  open: boolean;
  closed?: (typeof CLOSED)[number];
  /** The host's own sentence for `closed`, in the reader's language. */
  reason?: string;
}

/** `background_start` of GET /api/config or /api/workstations. Undefined until the host has answered. */
export function readBackgroundStart(answer: unknown): BackgroundStart | undefined {
  if (!answer || typeof answer !== 'object') return undefined;
  const { open, closed, reason } = answer as Record<string, unknown>;
  if (open === true) return { open };
  if (open !== false || typeof reason !== 'string') return undefined;
  const known = CLOSED.find((name) => name === closed);
  return { open, reason, ...(known ? { closed: known } : {}) };
}

/** The guide's part about the installer, for a Rubylight that runs without its Windows service. */
const INSTALL_GUIDE = 'https://github.com/RamazanKara/Rubylight/blob/main/docs/getting-started.md#install-or-run-portable';

/** Where a person puts right what keeps the background closed. A `guide` is a page outside the console. */
export function backgroundPlace(closed: BackgroundStart['closed']): { href: string; label: string; guide?: true } {
  // No setting repairs this: the helper needs an installed Rubylight, and Workstation, the other mode, needs it too.
  if (closed === 'helper_cant_run') return { href: INSTALL_GUIDE, label: 'How to install Rubylight', guide: true };
  if (closed === 'no_helper') return { href: settingLink('nucleus_path'), label: 'Co-op helper folder' };
  if (closed === 'invalid_mode' || closed === 'windows_home' || closed === 'no_workstation' || closed === 'games_off') return { href: settingLink('background_mode'), label: 'Background game mode' };
  return { href: '/workstations', label: 'Workstations' };
}

/**
 * Whether a "Stream in the background" switch can't be turned on: no game can start that way here, so
 * every normal start would be refused too. A switch that is saved as on moves freely until the change
 * is saved, and it stays usable while the host has not answered.
 */
export function backgroundSwitchLocked(host: Readonly<Record<string, unknown>> | null | undefined, saved: boolean, on: boolean): boolean {
  return !saved && !on && readBackgroundStart(host?.background_start)?.open === false;
}
