// Pure presentation rules for UpdatesPanel: which update buttons to show and how to repair
// drivers left behind after an update, with zero release-page detours.
import type { UpdatesState } from '../../lib/api';
import type { Check } from '../../lib/host-readiness';
import type { LiveState } from '../../lib/shell';

export type UpdateButtonsMode = 'none' | 'queued' | 'idle' | 'playing';

/** True when a stream, game or other active work is running on this PC. */
export function isPlaying(updates: Pick<UpdatesState, 'busy'> | null, live: LiveState | null): boolean {
  return Boolean(updates?.busy || (live?.streams ?? 0) > 0 || live?.app);
}

/** Which update action row to render for the current host state. */
export function updateButtonsMode(
  updates: Pick<UpdatesState, 'update_available' | 'install_supported' | 'phase' | 'busy'> | null,
  live: LiveState | null,
): UpdateButtonsMode {
  if (!updates) return 'none';
  if (['waiting', 'downloading', 'ready', 'installing'].includes(updates.phase ?? '')) return 'queued';
  if (!updates.update_available || !updates.install_supported) return 'none';
  return isPlaying(updates, live) ? 'playing' : 'idle';
}

type LastInstall = NonNullable<UpdatesState['last_install']>;

/** Plain-English summary when an update succeeded but one or more drivers stayed behind. */
export function driverWarningSummary(lastInstall: LastInstall): string {
  const failed = lastInstall.drivers_failed;
  const display = Boolean(failed?.display);
  const gamepad = Boolean(failed?.gamepad);
  if (display && !gamepad) {
    return `Rubylight ${lastInstall.version} is installed, but the virtual display driver is not set up for this version.`;
  }
  if (gamepad && !display) {
    return `Rubylight ${lastInstall.version} is installed, but the virtual gamepad driver is not set up for this version.`;
  }
  if (display && gamepad) {
    return `Rubylight ${lastInstall.version} is installed, but the virtual display and gamepad drivers are not set up for this version.`;
  }
  return `Rubylight ${lastInstall.version} is installed, but a driver is not set up for this version.`;
}

/** One-click Repair check entries for the drivers left behind after `lastInstall`. */
export function driverRepairChecks(lastInstall: LastInstall | null): Check[] {
  if (!lastInstall || lastInstall.phase !== 'installed' || !lastInstall.drivers_failed) return [];
  const failed = lastInstall.drivers_failed;
  const both = Boolean(failed.display && failed.gamepad);
  const checks: Check[] = [];
  if (failed.display) {
    checks.push({
      id: 'updates:display-driver',
      title: 'Virtual display driver',
      tone: 'warn',
      state: 'Warning',
      headline: 'The virtual display driver is not set up for this version',
      text: driverWarningSummary(lastInstall),
      fix: { kind: 'driver', driver: 'display', label: both ? 'Repair display driver' : 'Repair' },
    });
  }
  if (failed.gamepad) {
    checks.push({
      id: 'updates:gamepad-driver',
      title: 'Virtual gamepad driver',
      tone: 'warn',
      state: 'Warning',
      headline: 'The virtual gamepad driver is not set up for this version',
      text: driverWarningSummary(lastInstall),
      fix: { kind: 'driver', driver: 'gamepad', label: both ? 'Repair gamepad driver' : 'Repair' },
    });
  }
  return checks;
}
