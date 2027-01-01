// What the build step cannot know from the code alone.

/** Written strings that look like words but are identifiers: everywhere (`true`) or in files whose path starts so. */
export const NOT_TEXT = {
  Rubylight: true,
  Cursor: ['components/settings/McpSetupCard.svelte'],
  'VS Code': ['components/settings/McpSetupCard.svelte'],
  'Claude Code': ['components/settings/McpSetupCard.svelte'],
  Codex: ['components/settings/McpSetupCard.svelte'],
  // Pasted into Steam as it is.
  'RUBYLIGHT_LIMITER=1 %command%': true,
  // The page names of App.svelte's loader.
  Setup: ['App.svelte'],
  Login: ['App.svelte'],
  Overview: ['App.svelte'],
  Library: ['App.svelte'],
  Stream: ['App.svelte'],
  Devices: ['App.svelte'],
  Workstations: ['App.svelte'],
  Settings: ['App.svelte'],
  Logs: ['App.svelte'],
  Help: ['App.svelte'],
  Troubleshoot: ['App.svelte'],
  Sessions: ['App.svelte'],
  Clips: ['App.svelte'],
  Tokens: ['App.svelte'],
  Webhooks: ['App.svelte'],
  // Key names of the browser's keyboard events.
  Escape: true,
  Space: ['lib/webrtc/'],
  Pause: ['lib/webrtc/work.ts'],
  Tab: ['lib/webrtc/'],
  Enter: ['lib/webrtc/'],
  Backspace: ['lib/webrtc/'],
  Delete: ['lib/webrtc/'],
  Insert: ['lib/webrtc/'],
  Home: ['lib/webrtc/'],
  End: ['lib/webrtc/'],
  // What `sideOf` answers; the shown texts name the display too.
  'Left of': ['components/devices/display-topology.ts'],
  'Right of': ['components/devices/display-topology.ts'],
  Above: ['components/devices/display-topology.ts'],
  Below: ['components/devices/display-topology.ts'],
  'On top of': ['components/devices/display-topology.ts'],
  // Websites with covers.
  IGDB: true,
  SteamGridDB: true,
  // Kernel module and hardware API names.
  vhci_hcd: true,
  'AMD (VA-API)': true,
  'Intel (VA-API)': true,
  // Names Windows, Steam or a file gives something.
  'Steam Streaming Speakers': true,
  'steam streaming speakers': true,
  'big picture': true,
  'windows nt': true,
  'command processor': true,
  'active setup': true,
  FramerateLimit: true,
  'X-CSRF-Token': true,
  'Content-Type': true,
  'CSRF token required': true,
  // The host's own words for a state, compared before they are shown.
  'waiting for quiet': true,
  'waiting for local input': true,
  'waiting for console activity': true,
  'Another app is running; switch to this one or stop the host session first': ['lib/webrtc/client.ts'],
  'This device may not start streams': ['lib/webrtc/access.ts'],
  // The words printed on a controller's buttons.
  View: ['play/play-input-source.ts', 'play/PlayScreenPad.svelte'],
  Guide: ['play/PlayScreenPad.svelte'],
  Menu: ['play/PlayScreenPad.svelte'],
  Create: ['play/play-input-source.ts'],
  // Languages are listed by their own names.
  English: ['lib/schema/'],
  'English (UK)': true,
  'English (US)': true,
  'Português (Brasil)': true,
  Deutsch: true,
  Français: true,
  Español: true,
  Italiano: true,
  Polski: true,
  Português: true,
  Magyar: true,
  Svenska: true,
  Türkçe: true,
  Čeština: true,
  Български: true,
  Русский: true,
  Українська: true,
  'Tiếng Việt': true,
};

/** Texts that look like identifiers or paths: the files that show them. */
export const SMALL_WORDS = {
  // Localized examples in platform-dependent placeholders, never stored file names.
  'game.exe': ['components/library/DisplaySettings.svelte'],
  '%LOCALAPPDATA%\\Game\\Saved\\Config\\GameUserSettings.ini': ['components/library/GameSettingsFiles.svelte'],
  'D:\\Games': ['components/settings/FoldersControl.svelte'],
  'D:\\ROMs': ['components/settings/RomProfilesControl.svelte'],
  'C:\\Emulators\\emu.exe': ['components/settings/RomProfilesControl.svelte'],
  never: ['lib/format.ts', 'components/maintenance/SessionsPanel.svelte'],
  yesterday: ['lib/format.ts'],
  now: ['components/overview/TelemetrySparklines.svelte'],
  forwarded: ['lib/guests.ts', 'components/stream/InternetReach.svelte'],
  them: ['work/WorkFilesPanel.svelte'],
  nothing: ['components/settings/AssistantCard.svelte'],
  capture: ['components/overview/LiveCommandStage.svelte', 'components/overview/StreamCard.svelte'],
  conversion: ['components/overview/LiveCommandStage.svelte', 'components/overview/StreamCard.svelte'],
  encoding: ['components/overview/LiveCommandStage.svelte', 'components/overview/StreamCard.svelte'],
  packetizing: ['components/overview/LiveCommandStage.svelte', 'components/overview/StreamCard.svelte'],
  sending: ['components/overview/LiveCommandStage.svelte', 'components/overview/StreamCard.svelte'],
  and: ['lib/workstations.ts', 'components/devices/device.ts'],
};

/** One English text with several meanings: key, then sense, then the files it has that meaning in, or a file and the property. */
export const AMBIGUOUS = {
  // Here the copy button means another assistant, not a group of settings.
  Other: { assistant: ['components/settings/McpSetupCard.svelte'] },
  // Everywhere else "Never" is a choice.
  Never: { notYet: ['components/maintenance/UpdatesPanel.svelte'] },
  // Titles of the commands that run when a device connects or disconnects; elsewhere they are buttons.
  Connect: { event: ['components/devices/DeviceEditor.svelte'] },
  Disconnect: { event: ['components/devices/DeviceEditor.svelte'] },
  // Forgets what an earlier change left behind; elsewhere it empties or deletes something.
  Clear: { tidy: ['components/settings/SteamAccountSelect.svelte'] },
  // What kind of clip it is; as a `label` and in the browser desktop it says that something records now.
  Recording: { kind: [{ file: 'components/dvr/dvr-view.ts', place: '' }] },
};
