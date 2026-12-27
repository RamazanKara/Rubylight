// Helpers shared by the library grid and the app editor.
import { ApiError, api, type App, type SessionStatus } from '../../lib/api';
import { confirm, failed } from '../../lib/feedback.svelte';
import { isCoverStyle, type CoverStyle } from './cover-generator';

/** The cover placeholder's letters, shared with the play page (lib/initials.ts). */
export { initials } from '../../lib/initials';

export { broughtPicture, coverPath, coverVersion, placeholder } from './cover-art';

/** Optional user-selected auto-generated cover template; '' means automatic from title hash. */
export function coverStyle(app: App): CoverStyle | '' {
  const style = app['cover-style'];
  return isCoverStyle(style) ? style : '';
}

/** The running app's name, or '' when nothing runs. */
export function runningName(status: SessionStatus | null): string {
  if (!status?.appRunning) return '';
  return status.app?.name || status.appName || '';
}

/** Whether `app` is the one that runs: by uuid when the host names it, since two apps may share a name. */
export function isRunningApp(status: SessionStatus | null, app: { uuid?: string; name: string }): boolean {
  if (!status?.appRunning) return false;
  const uuid = status.app?.uuid;
  if (uuid && app.uuid) return uuid === app.uuid;
  return app.name === runningName(status);
}

/**
 * Saves `record` over the version it was opened from. When somebody else has changed or deleted the
 * app since, asks first; null means it was not saved. `onchanged` fetches a newer version that exists.
 */
export async function saveApp(record: App, onchanged: () => Promise<string | undefined>) {
  try {
    return await api.apps.save(record, record.revision);
  } catch (error) {
    if (!(error instanceof ApiError) || error.status !== 409) throw error;
    const name = record.name.trim();
    const deleted = error.reason === 'deleted';
    // Not after a deletion: the page would leave with the edits.
    const expected = deleted ? 'absent' : await onchanged();
    if (!expected) throw error;
    const wanted = await confirm(
      deleted
        ? {
            title: `Add ${name} again?`,
            message: `${error.message} Your edits are not saved yet.`,
            confirm: 'Add it again',
          }
        : {
            title: `Replace the newer version of ${name}?`,
            message: `${error.message} Your edits are not saved yet, and saving them undoes that change. To see it first, cancel and discard your edits.`,
            confirm: 'Replace it',
            danger: true,
          },
    );
    return wanted ? await api.apps.save(record, expected) : null;
  }
}

export async function launchApp(app: App): Promise<boolean> {
  if (!app.uuid) return false;
  try {
    await api.apps.launch(app.uuid);
    return true;
  } catch (error) {
    failed('Launching the app failed', error);
    return false;
  }
}

export function confirmClose(name: string): Promise<boolean> {
  return confirm({
    title: `Quit ${name}?`,
    message: 'The game quits on this PC and every stream ends. Unsaved progress may be lost.',
    confirm: 'Quit game',
    danger: true,
  });
}

/** Ask with confirmClose() first. `launch` is the one that was running when it asked. */
export async function closeApp(launch: string | null | undefined): Promise<boolean> {
  try {
    await api.apps.close(launch);
    return true;
  } catch (error) {
    failed('Quitting the game failed', error);
    return false;
  }
}
