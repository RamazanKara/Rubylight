/**
 * The accounts Steam remembers on the PC, for the controls that choose one. Read whenever such a
 * control opens, which also lets the host try an expired sign-in again; the names stay in this page.
 */
import { api, type SteamAccount, type SteamAccounts, type SteamLeft } from './api';
import { errorMessage } from './errors';

/** What the host stores for "leave Steam as it is" where a layer below has an account. */
export const NO_ACCOUNT = 'none';

export const steamAccounts = $state<{ list: SteamAccount[] | null; problem: string; left: SteamLeft | null }>({
  list: null,
  problem: '',
  left: null,
});
let reading: Promise<void> | null = null;

/** Controls that open together share one request. */
export function readSteamAccounts(): Promise<void> {
  reading ??= api.steam
    .accounts()
    .then(take)
    .catch((error: unknown) => {
      steamAccounts.list = null;
      steamAccounts.left = null;
      steamAccounts.problem = `The Steam accounts could not be read: ${errorMessage(error)}`;
    })
    .finally(() => {
      reading = null;
    });
  return reading;
}

function take(answer: SteamAccounts): void {
  steamAccounts.list = answer.accounts;
  steamAccounts.problem = answer.problem ?? '';
  steamAccounts.left = answer.left;
}

export async function clearSteamLeft(): Promise<void> {
  take(await api.steam.clearAccounts());
}

/** What is left behind, in words; empty for nothing. */
export function leftText(left: SteamLeft | null): string[] {
  if (!left) return [];
  const text: string[] = [];
  if (left.change) text.push('A device changed the Steam account, and the earlier one has not come back yet.');
  if (left.other_users) text.push('The same waits for another Windows user of this PC.');
  if (left.games) text.push(`Steam still marks ${left.games === 1 ? 'a game' : `${left.games} games`} as running, but names none that runs. A crash can leave that behind.`);
  return text;
}

/** An account in the menu: its shown name, with the sign-in name where two share it. */
export function accountLabel(account: SteamAccount, all: readonly SteamAccount[]): string {
  const shared = all.some((other) => other.id !== account.id && other.name === account.name);
  const name = shared && account.login !== account.name ? `${account.name} (${account.login})` : account.name;
  return account.remembered ? name : `${name} · needs a new sign-in on the PC`;
}

/** A stored value in words; an id only while its name is not known. */
export function accountText(value: string, all: readonly SteamAccount[] | null): string {
  if (value === '' || value === NO_ACCOUNT) return 'Leave Steam as it is';
  const account = all?.find((known) => known.id === value);
  if (account) return accountLabel(account, all ?? []);
  return all ? 'An account this PC no longer knows' : 'Chosen account';
}
