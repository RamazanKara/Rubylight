// AI troubleshooting as the console shows it: the types of `/api/assistant`,
// the owner's clicks, and the assistant's calls in plain words.
import type { WorkstationAgentState } from './workstations';

// Translate keycaps for display only, keeping the registered chord intact.
export function hotkey(shortcut: string): string {
  const caps: Record<string, string> = { Ctrl: 'Ctrl', Shift: 'Shift', Enter: 'Enter', Del: 'Del' };
  return shortcut.split('+').map((cap) => Object.hasOwn(caps, cap) ? caps[cap] : cap).join('+');
}

export interface AssistantRequest {
  id: string;
  /** Both are the assistant's own words. */
  client: string;
  reason: string;
  remaining_seconds: number;
}
/** What an access covers only once the owner turns it on. */
export type AssistantRight = 'log' | 'suggest';
export interface AssistantGrant {
  id: string;
  rights: Record<AssistantRight, boolean>;
  client: string;
  reason: string;
  remaining_seconds: number;
}
export interface AssistantCall {
  seconds_ago: number;
  call: string;
  ok: boolean;
  /** How often since the access began. */
  times: number;
}
export type ProposalState = 'waiting' | 'applied' | 'declined' | 'undone' | 'lapsed';
export interface AssistantProposal {
  id: string;
  state: ProposalState;
  /** The device it is for; absent for all devices. */
  device?: string;
  changes: { setting: string; label: string; from: string; to: string }[];
  reason: string;
}
export interface AssistantStatus {
  requests: boolean;
  notice: number;
  connected: boolean;
  local: boolean;
  setup?: { cursor: string; vscode: string; claude_code: string; codex: string; other: string } | null;
  target?: 'ask' | 'desktop' | 'isolated';
  separate_available?: boolean;
  agent?: (WorkstationAgentState & { enabled: boolean; reason: string; remaining_seconds: number; signed_in: boolean }) | null;
  enabled: boolean;
  pending: AssistantRequest | null;
  grant: AssistantGrant | null;
  /** Newest first. */
  activity: AssistantCall[];
  /** Newest first. */
  proposals: AssistantProposal[];
  /** Which device the assistant means by `device-2`. */
  devices: { mark: string; name: string }[];
}

export type AssistantClick =
  | { action: 'allow' | 'deny' | 'apply' | 'decline' | 'undo'; id: string }
  | { action: 'right'; id: string; right: AssistantRight; on: boolean }
  | { action: 'end' | 'acknowledge' | 'restore_shortcut' }
  | { action: 'requests'; on: boolean }
  | { action: 'signed_in'; id: string };

export const ASSISTANT_PATH = '/api/assistant';
/** Where the console shows the requests. */
export const ASSISTANT_PAGE = '/settings/assistant';

type Json = <T>(method: 'GET' | 'POST', path: string, body?: unknown) => Promise<T>;

export function assistantEndpoints(json: Json) {
  return {
    status: () => json<AssistantStatus>('GET', ASSISTANT_PATH),
    click: (click: AssistantClick) => json<AssistantStatus>('POST', ASSISTANT_PATH, click),
  };
}

const CALLS: Record<string, string> = {
  request: 'Asked for access',
  overview: 'Read the overview of this PC',
  streams: 'Read the last streams',
  live: 'Watched the running stream',
  doctor: 'Asked what limits a stream',
  logs: 'Read the log, without the names and addresses Rubylight knows',
  settings: 'Read the streaming settings',
  propose: 'Suggested a settings change',
  proposals: 'Checked your answer to a suggestion',
};
/** A call in plain words; one from a newer host by its name. */
export const callText = (call: string) => CALLS[call] ?? call;

export interface RightText {
  right: AssistantRight;
  /** What it means while it is on, and while it is off. */
  on: string;
  off: string;
  allow: string;
  withdraw: string;
}
/** Both are off when an access starts. */
export const RIGHTS: readonly RightText[] = [
  {
    right: 'log',
    on: 'It can read the log. Names, addresses and paths Rubylight recognizes are left out, but a filter can miss one.',
    off: 'It cannot read the log.',
    allow: 'Let it read the log',
    withdraw: 'Stop it reading the log',
  },
  {
    right: 'suggest',
    on: 'It can suggest settings. Nothing changes until you press Apply.',
    off: 'It cannot suggest settings.',
    allow: 'Let it suggest settings',
    withdraw: 'Stop its suggestions',
  },
];

const STATES: Record<ProposalState, string> = {
  waiting: 'Waiting for you',
  applied: 'Applied',
  declined: 'Declined',
  undone: 'Undone',
  lapsed: 'No longer open',
};
export const stateText = (state: ProposalState) => STATES[state] ?? state;

/** "42 min", or "less than a minute". */
export function timeLeft(seconds: number): string {
  return seconds < 60 ? 'less than a minute' : `${Math.ceil(seconds / 60)} min`;
}
