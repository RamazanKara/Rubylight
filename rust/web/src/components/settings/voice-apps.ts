// The program label is for display only. Match on the host's id so two
// installations with the same file description stay separate choices.
export type PlaybackApp = { id: string; name: string; file: string };

export function voiceChoices(defaults: string[], selected: string[], playing: PlaybackApp[]) {
  const running = new Map(playing.map(app => [app.id, app]));
  const keys = new Set([...defaults, ...running.keys(), ...selected]);
  const rows = [...keys].map(id => {
    const file = id.split('|', 1)[0] ?? id;
    const app = running.get(id);
    return { ...(app ?? { id, file, name: file.replace(/\.exe$/i, '') }), running: !!app };
  });
  const names = new Set<string>();
  const repeated = new Set<string>();
  for (const { name } of rows) {
    if (names.has(name)) repeated.add(name);
    names.add(name);
  }
  return rows.map(row => ({ ...row, detail: repeated.has(row.name) ? row.file : '' }));
}

export function includesBrowser(items: string[]): boolean {
  return items.some(id => /^(?:chrome|chromium|msedge|firefox|brave|opera|vivaldi|waterfox|librewolf|zen|arc)\.exe(?:\||$)/i.test(id));
}
