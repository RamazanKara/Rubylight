// The graphics card check under Help: the types of `/api/graphics-check` and what the panel says.

export interface GraphicsCheck {
  running: boolean;
  done: number;
  total: number;
  /** The stream being tried. */
  now: string | null;
  /** The finished report, word for word what is copied or saved. */
  report: string | null;
}
export type GraphicsCheckAction = 'start' | 'stop' | 'forget';

type Json = <T>(method: 'GET' | 'POST', path: string, body?: unknown) => Promise<T>;
const PATH = '/api/graphics-check';

export function graphicsCheckEndpoints(json: Json) {
  return {
    get: async () => (await json<{ check: GraphicsCheck }>('GET', PATH)).check,
    send: async (action: GraphicsCheckAction) => (await json<{ check: GraphicsCheck }>('POST', PATH, { action })).check,
  };
}

/** "Trying HEVC 1920x1080 at 60 fps (3 of 8)". */
export function progressText(check: GraphicsCheck): string {
  if (!check.now) return 'Starting the check';
  const step = Math.min(check.done + 1, check.total);
  // The host's "HEVC 1920x1080 at 60 fps", taken apart so that the sentence can be translated.
  const [, picture, fps] = check.now.match(/^(.+) at (\d+) fps$/) ?? [];
  if (!picture) return `Trying ${check.now} (${step} of ${check.total})`;
  return `Trying ${picture} at ${fps} fps (${step} of ${check.total})`;
}

/** Saves the report as a text file through the browser. */
export function saveReport(report: string) {
  const url = URL.createObjectURL(new Blob([report], { type: 'text/plain;charset=utf-8' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = 'rubylight-graphics-check.txt';
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
