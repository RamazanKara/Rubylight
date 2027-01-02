// The one-click fixes of Home's checks (host-readiness.ts): the hero and the checks list
// share what runs, so a fix started in one shows busy in the other.
import { api, ApiError, type GamepadDriverStatus, type PowerStatus } from './api';
import { failed, notify } from './feedback.svelte';
import { marked } from './format';
import { warningKey, type Check, type Fix } from './host-readiness';
import { checkPowerStatus } from './power';
import { refreshMetadata } from './session.svelte';

export const fixes = $state({
  /** The id of the check whose fix or dismissal runs. */
  running: '',
  /** `warningKey`s dismissed here: hidden at once; the host keeps them hidden until their text changes. */
  dismissed: [] as string[],
});

/** What a fix that isn't a setting says when it failed. */
const FAILED: Partial<Record<Fix['kind'], string>> = {
  driver: 'The gamepad driver was not set up',
  firewall: 'Windows Firewall still blocks Rubylight',
};

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * Applies the adapter changes, then waits for the host's result as the Power panel does:
 * it applies them about a second after it answers, and the adapters' restart may drop
 * this page's connection for a moment. The new wake status, or null when there's none.
 */
async function wake(changes: string[], previous: number | null): Promise<PowerStatus | null> {
  let result;
  try {
    result = await api.power.fixWake(changes, false);
  } catch (error) {
    failed('Wake settings not changed', error);
    // The adapters changed since the check: show what a fix would do now.
    const refresh = error instanceof ApiError && error.status === 409;
    return checkPowerStatus(await api.power.status(refresh));
  }
  if (!result.changes.length) {
    return checkPowerStatus(await api.power.status());
  }
  let power: PowerStatus | null = null;
  const started = Date.now();
  while (Date.now() - started < 60_000) {
    await wait(2000);
    try {
      power = checkPowerStatus(await marked(() => api.power.status()));
    } catch {
      continue;
    }
    if (!power.fix.running) break;
  }
  const done = power?.fix.last;
  if (!power || power.fix.running) notify('The wake settings are still changing. Check again in a minute.', 'info');
  else if (!done || done.at === previous) notify('Rubylight restarted before it reported the wake settings. Open Wake settings to see them now.', 'danger');
  else if (done.errors.length) notify(`Some wake settings could not be changed: ${done.errors.join(' ')}`, 'danger');
  return power;
}

/**
 * Has setup set the gamepad or virtual display driver up again and waits for how it went. The
 * connection may drop for a moment: the driver's devices come and go.
 */
async function driver(which: 'gamepad' | 'display' = 'gamepad'): Promise<void> {
  const endpoint = which === 'display' ? api.displayDriver : api.gamepadDriver;
  await endpoint.repair();
  const started = Date.now();
  let status: GamepadDriverStatus | null = null;
  while (Date.now() - started < 180_000) {
    await wait(2000);
    status = await marked(() => endpoint.status()).catch(() => null);
    if (status && !status.repairing) break;
  }
  if (which === 'display') {
    if (!status || status.repairing) notify('The virtual display driver is still being set up. Check again in a minute.', 'info');
    else if (!status.last) notify('Rubylight restarted before it reported how the setup went. The checks on Home show it now.', 'info');
    else if (status.last.error) notify(`The virtual display driver could not be set up: ${status.last.error}`, 'danger');
    else if (status.last.restart) notify('The virtual display driver is set up. Restart Windows to finish.', 'warn');
    return;
  }
  if (!status || status.repairing) notify('The gamepad driver is still being set up. Check again in a minute.', 'info');
  else if (!status.last) notify('Rubylight restarted before it reported how the setup went. The checks on Home show it now.', 'info');
  else if (status.last.error) notify(`The gamepad driver could not be set up: ${status.last.error}`, 'danger');
  else if (status.last.restart) notify('The gamepad driver is set up. Restart Windows to finish.', 'warn');
}

/**
 * Runs a check's fix on a click; never on its own. `after` gets the new wake status when
 * the fix changed it, so the page shows it without polling.
 */
export async function applyFix(check: Check, after?: (power: PowerStatus | null) => void): Promise<void> {
  const fix = check.fix;
  if (!fix || fixes.running) return;
  fixes.running = check.id;
  try {
    if (fix.kind === 'wake') {
      const power = await wake(fix.changes, fix.previous).catch(() => null);
      after?.(power);
      return;
    }
    if (fix.kind === 'driver') {
      await driver(fix.driver);
    } else if (fix.kind === 'firewall') {
      // The rules are still there, only off: their names are how somebody undoes it.
      const names = (await api.allowThroughFirewall()).turned_off.join(', ');
      if (names) notify(`Turned off in Windows Firewall: ${names}`, 'ok', 0);
    } else if (fix.kind === 'retry') {
      await api.retryWarning(fix.code);
    } else {
      await api.config.patch(fix.values);
    }
    await refreshMetadata().catch(() => {});
    after?.(null);
  } catch (error) {
    const title = fix.kind === 'driver' && fix.driver === 'display'
      ? 'The virtual display driver was not set up'
      : FAILED[fix.kind] ?? 'Changing the setting failed';
    failed(title, error, 'danger');
  } finally {
    fixes.running = '';
  }
}

/** Hides a host warning until its text changes. */
export async function dismissWarning(check: Check, after?: () => void): Promise<void> {
  if (!check.warning || fixes.running) return;
  fixes.running = check.id;
  try {
    await api.dismissWarning(check.warning);
    fixes.dismissed = [...fixes.dismissed, warningKey({ code: check.warning, message: check.text })];
    after?.();
  } catch (error) {
    failed('Dismissing the warning failed', error);
  } finally {
    fixes.running = '';
  }
}
