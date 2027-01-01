/** The Control Center as the apps have it: the row over the game, the strip for the picture and the areas under More.
 *  Nothing here is made up. The row is that of client/protocol/desktop-ui/src/stream_menu.rs, the strip's settings are in
 *  client/protocol/desktop/src/app/control_center/tuning.rs, and which tile is on which page in which order is in
 *  client/protocol/policy/src/control_center.rs. The words are the Android app's (client/app/src/main/res/values*, by the
 *  name of the string) and the computer's (client/protocol/desktop-config/src/strings/de.jsonl), the icons are drawables.
 *  tests/nightjar-center.test.ts compares all of it with the app. */

/** A text of the app: the name of its string on Android, then English and German. Null where only the computer's app has it. */
export type Word = readonly [string: string | null, en: string, de: string]

interface Tile {
  /** The tile's name in the app's own list, which says on which page it is. */
  id: string
  icon: keyof typeof icons
  name: Word
  /** A switch, and how it stands when the menu opens. */
  on?: boolean
  /** The controller button that does the same. */
  key?: string
}

/** A tile of the row beside Return to stream. */
export interface RowTile extends Tile {
  /** Where the row is short of room, the highest goes first. Without a number it always stays. */
  yields?: number
  /** What stands under its name: how loud it is, or the bitrate. */
  shows?: 'sound' | 'bitrate'
  /** What the app says about it. */
  tells?: Word
}

export interface Area {
  id: string
  icon: keyof typeof icons
  name: Word
  shows?: 'sound' | 'bitrate'
  tiles: Tile[]
  /** The demo's single control for this setting. */
  slider?: { id: string; name: Word }
  /** A heading with a line of text. */
  note?: { title: Word; text: Word }
  /** What opens a page of its own. */
  rows?: { id: string; name: Word; key?: string }[]
}

export const say = {
  title: ['stream_menu_settings', 'Control Center', 'Kontrollzentrum'],
  on: ['native_on', 'On', 'An'],
  off: ['native_off', 'Off', 'Aus'],
  auto: ['bitrate_mode_auto', 'Auto', 'Automatisch'],
  muted: ['stream_audio_muted', 'Muted', 'Stummgeschaltet'],
  good: ['overlay_health_good', 'Stream good', 'Stream läuft gut'],
  battery: ['control_center_battery', 'Battery 76%', 'Akku 76 %'],
  back: ['stream_tile_return', 'Return to stream', 'Zurück zum Stream'],
  up: ['sheet_back', 'Back', 'Zurück'],
  less: ['seekbar_decrease', 'Decrease', 'Verringern'],
  greater: ['seekbar_increase', 'Increase', 'Erhöhen'],
  undo: ['stream_tip_undo', 'Undo', 'Rückgängig'],
  done: ['pad_edit_done', 'Done', 'Fertig'],
  resume: ['stream_tile_resume_game', 'Resume game', 'Spiel fortsetzen'],
} as const satisfies Record<string, Word>

const more: Word = ['stream_tile_more', 'More', 'Mehr']

/** At the left of Return to stream: what is switched while playing, the outermost first. */
export const left: RowTile[] = [
  { id: 'pc_keyboard', icon: 'keyboard', name: ['stream_tile_pc_keyboard', 'PC keyboard', 'PC-Tastatur'], yields: 4 },
  {
    id: 'screenshot',
    icon: 'camera',
    name: ['stream_screenshot', 'Screenshot', 'Bildschirmfoto'],
    yields: 3,
    tells: ['stream_screenshot_saved', 'Screenshot saved to Pictures/Nightjar', 'Bildschirmfoto gespeichert unter Pictures/Nightjar'],
  },
  { id: 'overlay', icon: 'overlay', name: ['stream_tile_overlay', 'Overlay', 'Overlay'], on: true, yields: 2 },
  { id: 'microphone', icon: 'mic', name: ['stream_tile_microphone', 'Microphone', 'Mikrofon'], on: false, yields: 1 },
  { id: 'mute_audio', icon: 'speaker', name: ['settings_quick_sound', 'Sound', 'Ton'], shows: 'sound' },
]

/** At its right: the picture, the clipboard, More and the ways out, the innermost first. */
export const right: RowTile[] = [
  { id: 'picture', icon: 'picture', name: ['control_center_picture', 'Picture', 'Bild'], shows: 'bitrate' },
  {
    id: 'clipboard_send',
    icon: 'clipboard_send',
    name: ['stream_tile_send_clipboard', 'Send clipboard', 'Text senden'],
    yields: 5,
    tells: ['stream_clipboard_sent', 'Clipboard text sent to PC', 'Text an PC gesendet'],
  },
  { id: 'more', icon: 'glass_more', name: more },
  {
    id: 'disconnect',
    icon: 'stream_leave',
    name: ['stream_tile_disconnect', 'Leave', 'Verlassen'],
    tells: [null, 'Ends the stream. The game keeps running on the PC.', 'Beendet den Stream. Das Spiel läuft auf dem PC weiter.'],
  },
  {
    id: 'quit_game',
    icon: 'power',
    name: ['stream_tile_quit_game', 'Quit game', 'Spiel beenden'],
    tells: [null, 'Racing Game quits on the PC. Unsaved progress is lost.', 'Racing Game wird auf dem PC beendet. Nicht gespeicherter Fortschritt geht verloren.'],
  },
]

/** What the strip for the picture sets, one after the other, and the values there are. The bitrate has its slider. */
export const settings: { id: string; name: Word; first?: string; values?: { id: string; name: Word }[] }[] = [
  { id: 'bitrate', name: ['stream_bitrate', 'Bitrate', 'Bitrate'] },
  {
    id: 'scaling',
    name: ['video_scaling_title', 'Video scaling', 'Videoskalierung'],
    first: 'fill',
    values: [
      { id: 'fit', name: ['video_scaling_modes[0]', 'Fit', 'Einpassen'] },
      { id: 'fill', name: ['video_scaling_modes[1]', 'Fill (crop)', 'Ausfüllen (zuschneiden)'] },
      { id: 'stretch', name: ['video_scaling_modes[2]', 'Stretch', 'Strecken'] },
      { id: 'native', name: ['video_scaling_modes[3]', '1:1 pixels', '1:1-Pixel'] },
    ],
  },
  {
    id: 'frame_generation',
    name: [null, 'Frame generation', 'Bildgenerierung'],
    first: 'off',
    values: [
      { id: 'off', name: ['settings_choice_off', 'Off', 'Aus'] },
      { id: 'device', name: ['frame_generation_source_device', 'This device', 'Dieses Gerät'] },
      { id: 'pc', name: ['frame_generation_source_pc', 'The PC', 'Der PC'] },
    ],
  },
]

const keyboard: Tile = { id: 'keyboard', icon: 'keyboard', name: ['stream_tile_keyboard', 'Keyboard', 'Tastatur'], key: 'Y' }

/** What is under More. */
export const areas: Area[] = [
  {
    id: 'quick',
    icon: 'tune',
    name: ['control_center_quick', 'Quick', 'Schnell'],
    tiles: [
      keyboard,
      { id: 'controller_mouse', icon: 'mouse_pointer', name: ['stream_tile_mouse', 'Mouse', 'Maus'], on: false, key: 'X' },
      { id: 'overlay', icon: 'overlay', name: ['stream_tile_overlay', 'Overlay', 'Overlay'], on: true, key: 'RB' },
      { id: 'touch_mode', icon: 'touch', name: ['stream_tile_touch_mode', 'Touch mode', 'Touch-Modus'] },
    ],
    rows: [{ id: 'shortcuts', name: ['stream_tile_shortcuts', 'Shortcuts', 'Kürzel'], key: 'LB' }],
  },
  {
    id: 'picture',
    icon: 'picture',
    name: ['control_center_picture', 'Picture', 'Bild'],
    shows: 'bitrate',
    tiles: [
      { id: 'video_output', icon: 'monitor', name: [null, 'Video output', 'Videoausgabe'] },
      { id: 'zoom', icon: 'zoom_in', name: ['stream_tile_zoom', 'Zoom', 'Zoom'], on: false },
      { id: 'magnifier', icon: 'magnifier', name: ['stream_tile_magnifier', 'Magnifier', 'Lupe'], on: false },
      { id: 'picture_in_picture', icon: 'picture_in_picture', name: ['stream_picture_in_picture', 'Picture-in-picture', 'Bild im Bild'] },
    ],
    slider: { id: 'rate_change', name: ['stream_bitrate', 'Bitrate', 'Bitrate'] },
    rows: [{ id: 'overlay_page', name: ['stream_tile_diagnostics', 'Diagnostics', 'Diagnose'] }],
  },
  {
    id: 'audio',
    icon: 'speaker',
    name: ['control_center_audio', 'Audio', 'Audio'],
    shows: 'sound',
    tiles: [
      { id: 'microphone', icon: 'mic', name: ['stream_tile_microphone', 'Microphone', 'Mikrofon'], on: false },
      { id: 'mic_button', icon: 'mic_button', name: ['stream_mic_button_show', 'Show microphone button', 'Mikrofontaste einblenden'] },
      { id: 'night_mode', icon: 'night_mode', name: ['stream_night_mode', 'Night mode', 'Nachtmodus'], on: true },
      { id: 'headphone_surround', icon: 'headphones', name: ['stream_headphone_surround', 'Headphone surround', 'Kopfhörer-Surround'], on: true },
      { id: 'stream_volume', icon: 'speaker', name: ['stream_audio_mute', 'Mute audio', 'Ton stummschalten'], on: false },
    ],
    slider: { id: 'stream_volume', name: ['stream_audio_volume', 'Stream volume', 'Stream-Lautstärke'] },
  },
  {
    id: 'clips',
    icon: 'video',
    name: ['control_center_clips', 'Clips', 'Clips'],
    tiles: [
      { id: 'save_clip', icon: 'download', name: ['stream_dvr_save', 'Save clip', 'Clip speichern'] },
      { id: 'record', icon: 'video', name: ['stream_dvr_record_start', 'Start recording', 'Aufnahme starten'] },
    ],
    note: { title: ['stream_dvr_title', 'Instant Replay', 'Sofortwiederholung'], text: ['stream_dvr_buffered', 'Last 60 s ready', 'Letzte 60 s bereit'] },
  },
  {
    id: 'pc',
    icon: 'computer',
    name: ['control_center_pc', 'PC', 'PC'],
    tiles: [
      { id: 'clipboard_send', icon: 'clipboard_send', name: ['stream_tile_send_clipboard', 'Send clipboard', 'Text senden'] },
      { id: 'clipboard_receive', icon: 'clipboard_receive', name: ['stream_tile_get_clipboard', 'Get clipboard', 'Text holen'] },
      { id: 'privacy_curtain', icon: 'visibility', name: ['stream_privacy_curtain', 'Privacy curtain', 'Sichtschutz'], on: false },
    ],
    rows: [
      { id: 'native_page', name: ['stream_tile_session_graphics', 'Session and graphics', 'Sitzung und Grafik'] },
      { id: 'host_menu', name: ['stream_host_menu', 'Couch menu', 'Sofamenü'] },
      { id: 'files', name: ['files_menu', 'Files', 'Dateien'] },
    ],
  },
  {
    id: 'controller',
    icon: 'gamepad',
    name: ['control_center_controller', 'Controller', 'Controller'],
    tiles: [
      { id: 'pc_keyboard', icon: 'keyboard_keys', name: ['stream_tile_pc_keyboard', 'PC keyboard', 'PC-Tastatur'] },
      { id: 'onscreen_controls', icon: 'gamepad', name: ['stream_tile_onscreen_controls', 'On-screen controls', 'Bildschirmtasten'], on: true },
      { id: 'mouse_cursor', icon: 'mouse_pointer', name: ['stream_cursor_show', 'Show mouse cursor', 'Mauszeiger einblenden'] },
      { id: 'keyboard_keys', icon: 'keys', name: ['desktop_controls_open', 'Keyboard & mouse', 'Tastatur & Maus'] },
      { id: 'menu_button', icon: 'menu_button', name: ['stream_menu_button_show', 'Show menu button', 'Menütaste einblenden'] },
    ],
    rows: [
      { id: 'usb_devices', name: ['stream_usb_devices', 'USB devices', 'USB-Geräte'] },
      { id: 'controller_settings', name: ['controller_settings_menu', 'Controller settings', 'Controller-Einstellungen'] },
    ],
  },
  {
    id: 'guests',
    icon: 'guests',
    name: ['control_center_guests', 'Guests', 'Gäste'],
    tiles: [],
    rows: [{ id: 'guests', name: ['guests_title', 'Guests', 'Gäste'] }],
  },
  {
    id: 'power',
    icon: 'power',
    name: ['control_center_power', 'Power', 'Ein/Aus'],
    tiles: [
      { id: 'suspend_game', icon: 'pause', name: ['stream_tile_suspend_game', 'Pause', 'Pausieren'] },
      { id: 'reconnect', icon: 'refresh', name: ['stream_reconnect', 'Reconnect stream', 'Stream neu verbinden'] },
      { id: 'end_host_session', icon: 'stop', name: ['stream_end_session', 'Leave and restore PC', 'Verlassen und PC wiederherstellen'] },
    ],
  },
  // only where the device can show two streams and a second PC is paired
  {
    id: 'split',
    icon: 'split_screen',
    name: ['split_screen', 'Split screen', 'Geteilter Bildschirm'],
    tiles: [{ id: 'split_screen', icon: 'split_screen', name: ['split_screen', 'Split screen', 'Geteilter Bildschirm'] }],
  },
]

/** The app's own drawables, client/app/src/main/res/drawable/ic_<name>.xml: 24 by 24, drawn with a line. */
export const icons = {
  refresh: 'M19.6 12a7.6 7.6 0 1 1-2.3-5.4L20 9 M20 4.4V9h-4.6',
  stop: 'M8.5,6.5h7a2,2 0 0 1 2,2v7a2,2 0 0 1 -2,2h-7a2,2 0 0 1 -2,-2v-7a2,2 0 0 1 2,-2z',
  arrow_back: 'M14.5 6.5L9 12l5.5 5.5',
  glass_more: 'M3.7 12a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0ZM10.3 12a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0ZM16.9 12a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0Z',
  keyboard:
    'M5.2 6h13.6a2.4 2.4 0 0 1 2.4 2.4v7.2a2.4 2.4 0 0 1 -2.4 2.4h-13.6a2.4 2.4 0 0 1 -2.4 -2.4v-7.2a2.4 2.4 0 0 1 2.4 -2.4Z M6.6 10h0.01M10.2 10h0.01M13.8 10h0.01M17.4 10h0.01 M8.4 14.2h7.2',
  mouse_pointer: 'M6,3.5V18.5L10,14.8L12.8,20.5L15.3,19.3L12.6,13.8H18Z',
  overlay: 'M3,5h18v14H3z M6,8.5h6 M6,11.5h4',
  touch:
    'M9.2 13.6V5.9a1.6 1.6 0 0 1 3.2 0v5.2 M12.4 11.2a1.5 1.5 0 0 1 3 0v0.9a1.5 1.5 0 0 1 3 0v3.3a5.1 5.1 0 0 1-5.1 5.1h-0.7a5.1 5.1 0 0 1-4.1-2.1L5.6 14.6a1.5 1.5 0 0 1 2.3-1.9l1.3 1.5',
  zoom_in: 'M16,10.5a5.5,5.5 0,1 1,-11 0a5.5,5.5 0,1 1,11 0z M14.5,14.5L20,20 M10.5,8v5 M8,10.5h5',
  magnifier: 'M10,18H5a2,2 0,0 1,-2 -2V7a2,2 0,0 1,2 -2h14a2,2 0,0 1,2 2v2 M11,12h10v8h-10z M16,14v4 M14,16h4',
  picture_in_picture: 'M3,5h18v14H3z M12,12h6v4.5h-6z',
  mic: 'M12 3h0a3 3 0 0 1 3 3v5a3 3 0 0 1 -3 3h0a3 3 0 0 1 -3 -3v-5a3 3 0 0 1 3 -3Z M5.6 11.4a6.4 6.4 0 0 0 12.8 0M12 17.8V21',
  mic_button:
    'M12,2.5a9.5,9.5 0,1 1,0 19a9.5,9.5 0,1 1,0 -19z M12,6.8a1.9,1.9 0,0 1,1.9 1.9v2.8a1.9,1.9 0,0 1,-3.8 0V8.7a1.9,1.9 0,0 1,1.9 -1.9z M8.6,11.4a3.4,3.4 0,0 0,6.8 0 M12,14.8v2.2',
  night_mode: 'M20,14.5A8,8 0,1 1,9.5 4a6.5,6.5 0,0 0,10.5 10.5z',
  headphones: 'M4,15v-3a8,8 0,0 1,16 0v3 M4,15h3v5H5a1,1 0,0 1,-1 -1z M20,15h-3v5h2a1,1 0,0 0,1 -1z',
  speaker: 'M4 9.7v4.6h3.1l4.9 3.9V5.8L7.1 9.7Z M15.7 9.1a4.1 4.1 0 0 1 0 5.8M18.3 6.6a7.7 7.7 0 0 1 0 10.8',
  download: 'M12,4v11 M7,10l5,5 5,-5 M5,20h14',
  video: 'M5.4 5.5h13.2a2.4 2.4 0 0 1 2.4 2.4v8.2a2.4 2.4 0 0 1 -2.4 2.4h-13.2a2.4 2.4 0 0 1 -2.4 -2.4v-8.2a2.4 2.4 0 0 1 2.4 -2.4Z M10.2 9.4v5.2l4.4-2.6Z',
  clipboard_send: 'M8,5H5v16h14V5h-3 M8,3h8v5H8z M12,18v-7 M9,14l3,-3 3,3',
  clipboard_receive: 'M8,5H5v16h14V5h-3 M8,3h8v5H8z M12,11v7 M9,15l3,3 3,-3',
  visibility: 'M2.5,12C4.6,7.8 8,5.5 12,5.5s7.4,2.3 9.5,6.5C19.4,16.2 16,18.5 12,18.5S4.6,16.2 2.5,12z M15,12a3,3 0,1 1,-6 0a3,3 0,1 1,6 0z',
  keyboard_keys:
    'M2,4h20v16H2z M5.5,7.5h0.1 M8.5,7.5h0.1 M11.5,7.5h0.1 M14.5,7.5h0.1 M17.5,7.5h0.1 M5.5,10.5h0.1 M8.5,10.5h0.1 M11.5,10.5h0.1 M14.5,10.5h0.1 M17.5,10.5h0.1 M5.5,13.5h0.1 M8.5,13.5h0.1 M11.5,13.5h0.1 M14.5,13.5h0.1 M17.5,13.5h0.1 M8,16.5h8',
  gamepad:
    'M7 7.2h10a4.7 4.7 0 0 1 4.6 3.8l0.8 4.1a2.7 2.7 0 0 1-4.7 2.3l-1.6-1.8H7.9l-1.6 1.8a2.7 2.7 0 0 1-4.7-2.3l0.8-4.1A4.7 4.7 0 0 1 7 7.2Z M8.3 10v3M6.8 11.5h3 M15.2 12.8h0.01M17.3 10.6h0.01',
  keys: 'M2,9h5.5v6H2z M9.25,9h5.5v6h-5.5z M16.5,9H22v6h-5.5z',
  menu_button: 'M12,2.5a9.5,9.5 0,1 1,0 19a9.5,9.5 0,1 1,0 -19z M7,7.4L13.1,10.7L14.6,9.4L15.5,9.8L17,10.9L15.2,10.7L14.2,13.4L12.6,14.1L7.5,16.6L10.7,13.1z',
  camera: 'M4 8.4A1.9 1.9 0 0 1 5.9 6.5h2l1.4-2.1h5.4l1.4 2.1h2A1.9 1.9 0 0 1 20 8.4v8.7a1.9 1.9 0 0 1-1.9 1.9H5.9A1.9 1.9 0 0 1 4 17.1Z M8.8 12.6a3.2 3.2 0 1 0 6.4 0a3.2 3.2 0 1 0 -6.4 0Z',
  picture: 'M6,4h12a2,2 0,0 1,2 2v12a2,2 0,0 1,-2 2H6a2,2 0,0 1,-2 -2V6a2,2 0,0 1,2 -2z M4.4,16.6l4.6,-4.6 4,4 2.4,-2.4 4.2,4.2 M14.5,8.5h0.01',
  volume_off: 'M4 9.7v4.6h3.1l4.9 3.9V5.8L7.1 9.7Z M16 9.7l4.6 4.6M20.6 9.7L16 14.3',
  play: 'M7.5 5.6c0-1 1.1-1.6 1.9-1.1l10 6.4a1.3 1.3 0 0 1 0 2.2l-10 6.4c-0.8 0.5-1.9-0.1-1.9-1.1Z',
  minus: 'M5.5 12h13',
  plus: 'M12 5.5v13M5.5 12h13',
  tune: 'M4 7.5h9M18.5 7.5H20M4 16.5h1.5M11 16.5h9 M13.3 7.5a2.4 2.4 0 1 0 4.8 0a2.4 2.4 0 1 0 -4.8 0Z M5.9 16.5a2.4 2.4 0 1 0 4.8 0a2.4 2.4 0 1 0 -4.8 0Z',
  monitor: 'M5.4 4h13.2a2.4 2.4 0 0 1 2.4 2.4v7.6a2.4 2.4 0 0 1 -2.4 2.4h-13.2a2.4 2.4 0 0 1 -2.4 -2.4v-7.6a2.4 2.4 0 0 1 2.4 -2.4Z M12 16.4V20M8.4 20h7.2',
  computer: 'M5.4 4h13.2a2.4 2.4 0 0 1 2.4 2.4v7.6a2.4 2.4 0 0 1 -2.4 2.4h-13.2a2.4 2.4 0 0 1 -2.4 -2.4v-7.6a2.4 2.4 0 0 1 2.4 -2.4Z M12 16.4V20M8.4 20h7.2',
  guests: 'M6,8a3,3 0,1 0,6 0a3,3 0,1 0,-6 0 M3,19c0,-3 2.5,-5 6,-5s6,2 6,5 M15,5.5a2.5,2.5 0,1 1,0 5 M17,14c2.5,0.5 4,2.3 4,5',
  pause: 'M8,5.5v13M16,5.5v13',
  stream_leave: 'M10 4H7a3 3 0 0 0-3 3v10a3 3 0 0 0 3 3h3 M15.5 8l4 4-4 4M19.2 12H10',
  power: 'M12 3.6v7.6 M7 6.6a7.8 7.8 0 1 0 10 0',
  split_screen: 'M3,5h18v14H3z M12,5v14',
} as const
