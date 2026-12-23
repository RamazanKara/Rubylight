/** The Control Center as the app has it: its nine areas, what is on each page, the words and the icons. Nothing here is
 *  made up. Which tile is on which page and in which order is in client/protocol/policy/src/control_center.rs, the words are
 *  the Android app's (client/app/src/main/res/values*, by the name of the string), the icons are its drawables.
 *  tests/nightjar-center.test.ts compares all of it with the app. */

import type { Lang } from '@/i18n/routes.ts'

/** A text of the app: the name of its string, then English and German. */
export type Word = readonly [string: string, en: string, de: string]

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

export interface Area {
  id: string
  name: Word
  tiles: Tile[]
  /** A slider below the tiles: its value in words and how far it is pulled, from 0 to 1. */
  slider?: { name: Word; value: Record<Lang, string>; at: number }
  /** A heading with a line of text. */
  note?: { title: Word; text: Word }
  /** What opens a page of its own. */
  rows?: { id: string; name: Word; key?: string }[]
}

export const say = {
  title: ['stream_menu_settings', 'Control Center', 'Kontrollzentrum'],
  on: ['native_on', 'On', 'An'],
  off: ['native_off', 'Off', 'Aus'],
  back: ['stream_tile_return', 'Return to stream', 'Zurück zum Stream'],
  leave: ['stream_tile_disconnect', 'Disconnect', 'Trennen'],
  quit: ['stream_tile_quit_game', 'Quit game', 'Spiel beenden'],
} as const satisfies Record<string, Word>

export const areas: Area[] = [
  {
    id: 'quick',
    name: ['control_center_quick', 'Quick', 'Schnell'],
    tiles: [
      { id: 'keyboard', icon: 'keyboard', name: ['stream_tile_keyboard', 'Keyboard', 'Tastatur'], key: 'Y' },
      { id: 'controller_mouse', icon: 'mouse_pointer', name: ['stream_tile_mouse', 'Mouse', 'Maus'], on: false, key: 'X' },
      { id: 'overlay', icon: 'overlay', name: ['stream_tile_overlay', 'Overlay', 'Overlay'], on: false, key: 'RB' },
      { id: 'touch_mode', icon: 'touch', name: ['stream_tile_touch_mode', 'Touch mode', 'Touch-Modus'] },
    ],
    rows: [{ id: 'shortcuts', name: ['stream_tile_shortcuts', 'Shortcuts', 'Kürzel'], key: 'LB' }],
  },
  {
    id: 'picture',
    name: ['control_center_picture', 'Picture', 'Bild'],
    tiles: [
      { id: 'zoom', icon: 'zoom_in', name: ['stream_tile_zoom', 'Zoom', 'Zoom'], on: false },
      { id: 'magnifier', icon: 'magnifier', name: ['stream_tile_magnifier', 'Magnifier', 'Lupe'], on: false },
      { id: 'picture_in_picture', icon: 'picture_in_picture', name: ['stream_picture_in_picture', 'Picture-in-picture', 'Bild im Bild'] },
    ],
    slider: { name: ['stream_bitrate', 'Bitrate', 'Bitrate'], value: { en: '20 Mbps', de: '20 Mbit/s' }, at: 0.42 },
    rows: [{ id: 'overlay_page', name: ['stream_tile_diagnostics', 'Diagnostics', 'Diagnose'] }],
  },
  {
    id: 'audio',
    name: ['control_center_audio', 'Audio', 'Audio'],
    tiles: [
      { id: 'microphone', icon: 'mic', name: ['stream_tile_microphone', 'Microphone', 'Mikrofon'], on: true },
      { id: 'mic_button', icon: 'mic_button', name: ['stream_mic_button_show', 'Show microphone button', 'Mikrofontaste einblenden'] },
      { id: 'night_mode', icon: 'night_mode', name: ['stream_night_mode', 'Night mode', 'Nachtmodus'], on: true },
      { id: 'headphone_surround', icon: 'headphones', name: ['stream_headphone_surround', 'Headphone surround', 'Kopfhörer-Surround'], on: true },
      { id: 'stream_volume', icon: 'speaker', name: ['stream_audio_mute', 'Mute audio', 'Ton stummschalten'], on: false },
    ],
    slider: { name: ['stream_audio_volume', 'Stream volume', 'Stream-Lautstärke'], value: { en: '100%', de: '100 %' }, at: 1 },
  },
  {
    id: 'clips',
    name: ['control_center_clips', 'Clips', 'Clips'],
    tiles: [
      { id: 'save_clip', icon: 'download', name: ['stream_dvr_save', 'Save clip', 'Clip speichern'] },
      { id: 'record', icon: 'video', name: ['stream_dvr_record_start', 'Start recording', 'Aufnahme starten'] },
    ],
    note: { title: ['stream_dvr_title', 'Instant Replay', 'Sofortwiederholung'], text: ['stream_dvr_buffered', 'Last 60 s ready', 'Letzte 60 s bereit'] },
  },
  {
    id: 'pc',
    name: ['control_center_pc', 'PC', 'PC'],
    tiles: [
      { id: 'clipboard_send', icon: 'clipboard_send', name: ['stream_tile_send_clipboard', 'Send clipboard', 'Text senden'] },
      { id: 'clipboard_receive', icon: 'clipboard_receive', name: ['stream_tile_get_clipboard', 'Get clipboard', 'Text holen'] },
      { id: 'image_clipboard_send', icon: 'image_send', name: ['stream_clipboard_image_send', 'Send clipboard image to PC', 'Bild an PC senden'] },
      { id: 'image_clipboard_receive', icon: 'image_receive', name: ['stream_clipboard_image_receive', 'Copy PC clipboard image', 'Bild vom PC kopieren'] },
      { id: 'privacy_curtain', icon: 'visibility', name: ['stream_privacy_curtain', 'Privacy curtain', 'Sichtschutz'], on: false },
    ],
    rows: [
      { id: 'native_page', name: ['stream_tile_session_graphics', 'Session and graphics', 'Sitzung und Grafik'] },
      { id: 'files', name: ['files_menu', 'Files', 'Dateien'] },
    ],
  },
  {
    id: 'controller',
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
  { id: 'guests', name: ['control_center_guests', 'Guests', 'Gäste'], tiles: [], rows: [{ id: 'guests', name: ['guests_title', 'Guests', 'Gäste'] }] },
  {
    id: 'power',
    name: ['control_center_power', 'Power', 'Ein/Aus'],
    tiles: [
      { id: 'suspend_game', icon: 'pause', name: ['stream_tile_suspend_game', 'Suspend game', 'Spiel pausieren'] },
      { id: 'reconnect', icon: 'refresh', name: ['stream_reconnect', 'Reconnect stream', 'Stream neu verbinden'] },
      { id: 'end_host_session', icon: 'stop', name: ['stream_end_session', 'End session', 'Sitzung beenden'] },
    ],
  },
  // only where the device can show two streams and a second PC is paired
  {
    id: 'split',
    name: ['split_screen', 'Split screen', 'Geteilter Bildschirm'],
    tiles: [{ id: 'split_screen', icon: 'split_screen', name: ['split_screen', 'Split screen', 'Geteilter Bildschirm'] }],
  },
]

/** The app's own drawables, client/app/src/main/res/drawable/ic_<name>.xml: 24 by 24, drawn with a line. */
export const icons = {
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
  image_send: 'M4,7h9a1,1 0,0 1,1 1v9a1,1 0,0 1,-1 1H4a1,1 0,0 1,-1 -1V8a1,1 0,0 1,1 -1z M3,16l3.5,-3.5 3,3 1.5,-1.5 3,3 M19,18V6 M16,9l3,-3 3,3',
  image_receive: 'M4,7h9a1,1 0,0 1,1 1v9a1,1 0,0 1,-1 1H4a1,1 0,0 1,-1 -1V8a1,1 0,0 1,1 -1z M3,16l3.5,-3.5 3,3 1.5,-1.5 3,3 M19,6v12 M16,15l3,3 3,-3',
  visibility: 'M2.5,12C4.6,7.8 8,5.5 12,5.5s7.4,2.3 9.5,6.5C19.4,16.2 16,18.5 12,18.5S4.6,16.2 2.5,12z M15,12a3,3 0,1 1,-6 0a3,3 0,1 1,6 0z',
  keyboard_keys:
    'M2,4h20v16H2z M5.5,7.5h0.1 M8.5,7.5h0.1 M11.5,7.5h0.1 M14.5,7.5h0.1 M17.5,7.5h0.1 M5.5,10.5h0.1 M8.5,10.5h0.1 M11.5,10.5h0.1 M14.5,10.5h0.1 M17.5,10.5h0.1 M5.5,13.5h0.1 M8.5,13.5h0.1 M11.5,13.5h0.1 M14.5,13.5h0.1 M17.5,13.5h0.1 M8,16.5h8',
  gamepad:
    'M7 7.2h10a4.7 4.7 0 0 1 4.6 3.8l0.8 4.1a2.7 2.7 0 0 1-4.7 2.3l-1.6-1.8H7.9l-1.6 1.8a2.7 2.7 0 0 1-4.7-2.3l0.8-4.1A4.7 4.7 0 0 1 7 7.2Z M8.3 10v3M6.8 11.5h3 M15.2 12.8h0.01M17.3 10.6h0.01',
  keys: 'M2,9h5.5v6H2z M9.25,9h5.5v6h-5.5z M16.5,9H22v6h-5.5z',
  menu_button: 'M12,2.5a9.5,9.5 0,1 1,0 19a9.5,9.5 0,1 1,0 -19z M8,8.8h8 M8,12h8 M8,15.2h8',
  pause: 'M8,5.5v13M16,5.5v13',
  refresh: 'M19.6 12a7.6 7.6 0 1 1-2.3-5.4L20 9 M20 4.4V9h-4.6',
  stop: 'M8.5,6.5h7a2,2 0 0 1 2,2v7a2,2 0 0 1 -2,2h-7a2,2 0 0 1 -2,-2v-7a2,2 0 0 1 2,-2z',
  stream_leave: 'M10 4H7a3 3 0 0 0-3 3v10a3 3 0 0 0 3 3h3 M15.5 8l4 4-4 4M19.2 12H10',
  power: 'M12 3.6v7.6 M7 6.6a7.8 7.8 0 1 0 10 0',
  split_screen: 'M3,5h18v14H3z M12,5v14',
} as const
