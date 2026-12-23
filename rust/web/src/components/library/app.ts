// Helpers shared by the library grid and the app editor.
import { api, type App, type SessionStatus } from '../../lib/api';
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

/** Ask with confirmClose() first. */
export async function closeApp(name: string): Promise<boolean> {
  try {
    await api.apps.close();
    return true;
  } catch (error) {
    failed('Quitting the game failed', error);
    return false;
  }
}
