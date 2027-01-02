// The settings the Rust host reads, with its real defaults. Each part file
// covers some categories.
import { sourceText } from './i18n';
import type { Category, CategoryId, Schema, Setting } from './settings-types';
import { settings as basics } from './schema/basics';
import { settings as video } from './schema/video';
import { settings as display } from './schema/display';
import { settings as library } from './schema/library';
import { settings as extensions } from './schema/extensions';
import { ALWAYS_ON, DIAGNOSTICS, TRAILING_GROUPS, DEBUG_GROUP, asDebugSwitch, asDiagnostic } from './schema/main';
import { AUTOMATIC_KEYS, GAMES_PAGE_KEY_SET, tierOf } from './schema/tiers';
import { linuxHost, macHost } from './platform';
import { linuxOnly, linuxSettings } from './schema/linux';
import { macSettings } from './schema/macos';

// Topics for search: a setting is found by its topic's name too. What people
// see is the settings tabs below, which gather these topics.
const categories: Category[] = [
  { id: 'general', label: 'This PC', description: 'Name, updates, sleep and the tray' },
  { id: 'network', label: 'Network', description: 'Discovery, encryption and sharing' },
  { id: 'video', label: 'Video', description: 'Capture, codecs, bitrate and frame pacing' },
  { id: 'encoders', label: 'Encoders', description: 'Which GPU and encoder compress the video' },
  { id: 'display', label: 'Display', description: 'Which screen streams and virtual displays' },
  { id: 'frame-limiting', label: 'Frame limiting', description: 'Frame rate caps for games' },
  { id: 'hdr', label: 'HDR', description: 'HDR on the streamed display and in the video' },
  { id: 'audio', label: 'Audio', description: 'Sound, speakers and microphone' },
  { id: 'input', label: 'Input', description: 'Keyboard, mouse, controllers and USB' },
  { id: 'commands', label: 'Commands', description: 'Commands run around apps or from a device' },
  { id: 'library', label: 'Games', description: 'Game sources, app behavior and co-op' },
  { id: 'advanced', label: 'Advanced', description: 'Sign-in, logs, compatibility and custom keys' },
  { id: 'assistant', label: 'AI assistant', description: 'Connect an assistant and review its requests' },
];

const basicKeys = new Set([
  'sunshine_name',
  'enable_pairing',
  'system_tray',
  'hide_tray_controls',
  'update_check_interval',
  'update_check_time',
  'updates',
  'notify_pre_releases',
  'sleep_after_idle_minutes',
  'stream_preset',
  'max_bitrate',
  'bitrate_adaptation',
  'frame_limiter_enable',
  'frame_limiter_fps_limit',
  'output_name',
  'virtual_display_mode',
  'virtual_display_layout',
  'dd_configuration_option',
  'dd_resolution_option',
  'dd_manual_resolution',
  'dd_refresh_rate_option',
  'dd_manual_refresh_rate',
  'dd_hdr_option',
  'stream_audio',
  'audio_capture_mode',
  'audio_sink',
  'stream_mic',
  'keyboard',
  'mouse',
  'controller',
  'gamepad',
  'forward_rumble',
  'dualsense_rumble',
  'couch_menu',
  'terminate_on_pause',
  'enable_discovery',
  'internet_play',
  'webrtc_server',
  'file_transfer',
  'usb_forwarding',
  'origin_web_ui_allowed',
  'playnite_enabled',
  'library_auto_sync',
  'playnite_sync_categories',
  'playnite_fullscreen_entry_enabled',
  'steam_enabled',
]);

const catalog = [...basics, ...video, ...display, ...library, ...extensions];
const available = macHost ? macSettings(catalog) : linuxHost ? linuxSettings(catalog) : catalog.filter(({ key }) => !linuxOnly(key));

/** A known setting in a profile moved from the other host is never a custom key. */
export const otherPlatform = new Set(catalog.map(({ key }) => key));
for (const { key } of available) otherPlatform.delete(key);

export const schema: Schema = {
  categories,
  // Always-on features keep their keys, shown only under Debug switches.
  settings: available
    .filter(setting => !setting.pending || ALWAYS_ON.includes(setting.key))
    .map(setting => (ALWAYS_ON.includes(setting.key) ? asDebugSwitch(setting) : setting))
    .map(setting => (DIAGNOSTICS.includes(setting.key) ? asDiagnostic(setting) : setting))
    .map(setting => !linuxHost && setting.key === 'virtual_sink' ? {
      ...setting,
      details: 'PC playback requests bypass the virtual device. Background streams use it even when PC playback is requested.',
    } : setting)
    .map(setting => ({ ...setting, advanced: !basicKeys.has(setting.key) })),
};

/** The settings tabs after Quick settings, in order. */
export type TabId = 'pc' | 'picture' | 'sound' | 'games' | 'network' | 'expert' | 'advanced' | 'assistant';

export interface SettingsTab {
  id: TabId;
  label: string;
  description: string;
}

export const settingGroups: SettingsTab[] = [
  { id: 'pc', label: 'This PC', description: 'Name, updates, sleep and wake' },
  { id: 'picture', label: 'Picture', description: 'Quality, screens, HDR and frame rate' },
  { id: 'sound', label: 'Sound & controls', description: 'Sound, microphone, keyboard, mouse and controllers' },
  { id: 'games', label: 'Games', description: 'Game sources, app behavior and commands' },
  { id: 'network', label: 'Network', description: 'Discovery, encryption and sharing with devices' },
  { id: 'expert', label: 'Expert', description: 'Encoder, capture and codecs' },
  { id: 'advanced', label: 'Advanced', description: 'Sign-in, logs, compatibility and custom keys' },
  { id: 'assistant', label: 'AI assistant', description: 'Connect an assistant and review its requests' },
];

const TAB_IDS: ReadonlySet<string> = new Set(settingGroups.map((tab) => tab.id));

/**
 * The tab a category's settings show under. Also reads a tab's own id, and
 * the ids older links used (/settings/general, /settings/video, …), so they
 * keep opening the tab that now holds those settings.
 */
export function settingsGroup(id: string): TabId {
  if (TAB_IDS.has(id)) return id as TabId;
  switch (id) {
    case 'general': return 'pc';
    case 'encoders': return 'expert';
    case 'video': case 'frame-limiting': case 'display': case 'hdr': return 'picture';
    case 'audio': case 'input': return 'sound';
    case 'library': case 'commands': return 'games';
    case 'network': return 'network';
    case 'advanced': return 'advanced';
    default: return 'pc';
  }
}

/** The tab a /settings/:section link opens: its own, or the one an older id now means. */
export function tabOf(section: string): SettingsTab {
  return settingGroups.find((tab) => tab.id === settingsGroup(section)) ?? settingGroups[0]!;
}

/** The categories a setting shows under: its tab, then its own topic. */
export function categoriesOf(setting: { category: CategoryId }): { id: string; label: string; description: string }[] {
  return [
    settingGroups.find((group) => group.id === settingsGroup(setting.category)),
    categories.find((category) => category.id === setting.category),
  ].filter((category): category is SettingsTab | Category => !!category);
}

/**
 * The order of each tab's groups: the ones people look for first. Groups not
 * listed follow in the order the schema first uses them; the trailing groups,
 * which start folded, come last, Debug switches at the very end.
 */
const GROUP_ORDER: Record<TabId, readonly string[]> = {
  pc: ['Name and language', 'Updates', 'Sleep and wake', 'Privacy', 'Tray', 'Hardware metrics', 'Stream tips'],
  picture: [
    'Preset', 'Streamed display', 'Resolution and refresh rate', 'HDR', 'RTX HDR', 'Bitrate and network',
    'Frame pacing', 'Frame limiter', 'RTX Video enhancement', 'After a stream',
    'Remote monitors', 'Stream DVR and clips',
  ],
  sound: [
    'Sound', 'Voice chat', 'Audio devices', 'Virtual speakers', 'Microphone', 'Input devices', 'Keyboard',
    'Mouse, pen and touch', 'Controllers', 'Couch menu', 'Steam Deck and back grips', 'USB devices',
  ],
  games: [
    'App behavior', 'Game sources', 'Library sync', 'Steam options', 'Epic Games options', 'Battle.net options', 'Microsoft Store and Xbox options',
    'EA app options', 'Ubisoft Connect options', 'GOG options', 'Playnite', 'Playnite launch focus', 'Game folders', 'ROM folders',
    'Covers', 'Play together', 'Lossless Scaling', 'Commands around every app', 'Commands from devices',
  ],
  network: ['Pairing', 'Discovery and internet', 'Streams', 'WebRTC', 'File transfer', 'Shared folders', 'Clipboard'],
  expert: ['Encoder', 'Capture', 'Codecs', 'AMD AMF', 'NVIDIA NVENC'],
  advanced: ['Logging'],
  assistant: ['AI assistant'],
};

/** Sort key of a group within its tab (see GROUP_ORDER); ties keep schema order. */
export function groupRank(tab: TabId, name: string): number {
  if (name === DEBUG_GROUP) return 3000;
  if (TRAILING_GROUPS.has(name)) return 2000;
  const at = GROUP_ORDER[tab].indexOf(name);
  return at === -1 ? 1000 : at;
}

/** The id of a group's section on its tab, for links such as /settings/pc#updates. */
export function groupAnchor(name: string): string {
  return (
    sourceText(name)
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-|-$/g, '') || 'settings'
  );
}

// ---------- where a setting shows: its tier (schema/tiers.ts) placed on the tabs ----------

/** The row that stands in for the launchers' option groups in the Games tab. */
export const GAME_SOURCES = 'Game sources';

/** The tab a setting belongs to by topic: its own, or where a Debug switch came from. */
export const topicTab = (setting: Pick<Setting, 'category' | 'origin'>): TabId => settingsGroup((setting.origin ?? setting).category);
/** The group a setting has in its topic tab. */
export const topicGroup = (setting: Pick<Setting, 'group' | 'origin'>): string => (setting.origin ? setting.origin.group : setting.group) ?? '';

const tabLabel = (id: TabId): string => settingGroups.find((tab) => tab.id === id)?.label ?? id;

/** Where a setting is found by default: the tab and group it shows in while it is not changed. */
export function placeOf(setting: Setting): { tab: TabId; group: string } {
  switch (tierOf(setting.key)) {
    case 'always-on':
    case 'diagnostic':
      return { tab: 'advanced', group: DEBUG_GROUP };
    default:
      return { tab: topicTab(setting), group: topicGroup(setting) };
  }
}

/** Where a setting is, as one line: "Expert › AMD AMF". */
export function placeText(setting: Setting): string {
  const place = placeOf(setting);
  return [tabLabel(place.tab), place.group].filter(Boolean).join(' › ');
}

export interface LayoutGroup {
  name: string;
  settings: Setting[];
  /** Applicable rows reached through Automatic settings in this group. */
  automatic?: Setting[];
}

export interface TabLayout {
  /** The groups of the tab itself, in page order. */
  groups: LayoutGroup[];
  /** The Games tab: the launchers' groups are one link to the Games page. */
  gameSources: boolean;
}

export interface LayoutInput {
  /** Changed from the default, saved or not: such a setting always shows in its topic tab. */
  changed: (setting: Setting) => boolean;
  /** Whether to list a setting at its default. Customized and pending rows stay reachable. */
  visible?: (setting: Setting) => boolean;
  /** A direct link can open an automatic setting without changing it. */
  requested?: string;
  /** Keep controls in the open fold while they are being edited. */
  automaticOpen?: Readonly<Record<string, boolean>>;
  /** Launcher groups to list in full (opened by a link to the group or to one of its settings). */
  revealed?: ReadonlySet<string>;
}

function grouped(list: readonly Setting[], tab: TabId, name: (setting: Setting) => string, input: LayoutInput): LayoutGroup[] {
  const groups: LayoutGroup[] = [];
  for (const setting of list) {
    const key = name(setting);
    let group = groups.find((candidate) => candidate.name === key);
    if (!group) groups.push((group = { name: key, settings: [] }));
    if (AUTOMATIC_KEYS.has(setting.key) && setting.key !== input.requested && (input.automaticOpen?.[key] || !input.changed(setting))) {
      (group.automatic ??= []).push(setting);
    } else {
      // Pair the physical display with its action, after the virtual display choices.
      if (!linuxHost && setting.key === 'dd_configuration_option' && group.settings[0]?.key === 'output_name') {
        group.settings.push(group.settings.shift()!);
      }
      group.settings.push(setting);
    }
  }
  return groups.sort((a, b) => groupRank(tab, a.name) - groupRank(tab, b.name));
}

/**
 * Automatic choices, debug switches and launcher options stay out of topic
 * tabs until explicitly requested or changed. The same schema supports search, so
 * nothing a user changed is hidden. Advanced shows its own settings and the
 * Debug switches. `settings` are the described ones without those edited
 * inside another row (partOf).
 */
export function tabLayout(tab: TabId, settings: readonly Setting[], input: LayoutInput): TabLayout {
  const visible = (setting: Setting) => (input.visible?.(setting) ?? true) || input.changed(setting);
  const revealed = input.revealed ?? new Set<string>();
  if (tab === 'advanced') {
    const own = settings.filter((setting) => {
      const tier = tierOf(setting.key);
      const native = topicTab(setting) === 'advanced' && (tier === 'everyday' || tier === 'home');
      return visible(setting) && (tier === 'always-on' || tier === 'diagnostic' || native);
    });
    return { groups: grouped(own, tab, (setting) => setting.group ?? '', input), gameSources: false };
  }
  const inTopic = settings.filter((setting) => topicTab(setting) === tab);
  const shown = inTopic.filter((setting) => {
    if (!visible(setting)) return false;
    const tier = tierOf(setting.key);
    if (tier === 'home' || tier === 'everyday' || input.changed(setting)) return true;
    return tier === 'games-page' && revealed.has(topicGroup(setting));
  });
  const groups = grouped(shown, tab, topicGroup, input);
  const sources = tab === 'games' && inTopic.some((setting) => GAMES_PAGE_KEY_SET.has(setting.key) && !revealed.has(topicGroup(setting)));
  if (sources) {
    groups.push({ name: GAME_SOURCES, settings: [] });
    groups.sort((a, b) => groupRank(tab, a.name) - groupRank(tab, b.name));
  }
  return { groups, gameSources: sources };
}

/**
 * Where an older link to a group now leads. A topic group with only Debug
 * switches (/settings/picture#capture-troubleshooting) leads to them; a group
 * Advanced once gave a topic group (/settings/advanced#picture-amd-amf) leads
 * back to its topic tab. Null for a group that is where
 * the link says.
 */
export function movedAnchor(tab: TabId, anchor: string): { tab: TabId; anchor: string } | null {
  if (tab === 'advanced' && ['ai-troubleshooting', 'mcp-computer-use'].includes(anchor)) {
    return { tab: 'assistant', anchor: 'ai-assistant' };
  }
  // Keep bookmarked groups from both generations of the Picture tab.
  if (tab === 'picture' || tab === 'advanced') {
    const group = tab === 'advanced' ? anchor.replace(/^picture-/, '') : anchor;
    if (GROUP_ORDER.expert.some((name) => groupAnchor(name) === group)) return { tab: 'expert', anchor: group };
  }
  if (tab === 'advanced') {
    const home = schema.settings.find((setting) => {
      const tier = tierOf(setting.key);
      if (tier === 'always-on' || tier === 'diagnostic') return false;
      const group = topicGroup(setting);
      const label = tabLabel(topicTab(setting));
      return (group ? `${groupAnchor(label)}-${groupAnchor(group)}` : groupAnchor(label)) === anchor;
    });
    if (home) return { tab: topicTab(home), anchor: groupAnchor(topicGroup(home) || tabLabel(topicTab(home))) };
  }
  const inGroup = schema.settings.filter((setting) => topicTab(setting) === tab && groupAnchor(topicGroup(setting) || tabLabel(tab)) === anchor);
  if (inGroup.length === 0 || inGroup.some((setting) => ['home', 'everyday', 'games-page'].includes(tierOf(setting.key)))) return null;
  return { tab: 'advanced', anchor: groupAnchor(DEBUG_GROUP) };
}
