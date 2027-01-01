/**
 * Named monitor arrangements stored in `sunshine.conf` under `saved_display_layouts`.
 *
 * Loading a layout rechecks every saved display id against the displays the host reports now
 * and either refuses cleanly or hands a validated draft to `DisplayTopologyCanvas` without
 * moving any monitor.
 */
import { joinNames } from '../../lib/i18n';
import type { DisplayDevice } from '../../lib/api';
import {
  boxesFromDisplays,
  displayIdOf,
  normalizeOrigin,
  validateBoxes,
  type LayoutBox,
} from './display-topology';

export const SAVED_DISPLAY_LAYOUTS_KEY = 'saved_display_layouts';
export const MAX_SAVED_DISPLAY_LAYOUTS = 32;
export const MAX_SAVED_LAYOUT_NAME_CHARS = 64;
export const MAX_SAVED_LAYOUT_DISPLAYS = 32;

export interface SavedDisplaySlot {
  device_id: string;
  display_name?: string;
  label?: string;
  x: number;
  y: number;
  width: number;
  height: number;
  primary: boolean;
}

export interface SavedDisplayLayout {
  id: string;
  name: string;
  displays: SavedDisplaySlot[];
}

export interface SavedLayoutList {
  layouts: SavedDisplayLayout[];
  problem: string;
}

export interface MiniTile {
  index: number;
  left: number;
  top: number;
  width: number;
  height: number;
  primary: boolean;
}

export interface MiniPreview {
  /** Inner map size as percentages of the preview frame. */
  widthPct: number;
  heightPct: number;
  tiles: MiniTile[];
}

const reservedIds: ReadonlySet<string> = new Set(['__proto__', 'constructor', 'prototype']);
const hasControl = (value: string): boolean => /[\u0000-\u001f\u007f]/.test(value);
const finiteInt = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value) && Number.isInteger(value);

export function validLayoutId(id: string): boolean {
  return /^[A-Za-z0-9_-]{1,64}$/.test(id) && !reservedIds.has(id);
}

/** Generate a stable id from the name and random letters so renames never break references. */
export function newLayoutId(name: string, taken: ReadonlySet<string>): string {
  const slug =
    name
      .normalize('NFKD')
      .replace(/[\u0300-\u036f]/g, '')
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, 40)
      .replace(/-+$/, '') || 'layout';
  let tag = '';
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    const bytes = crypto.getRandomValues(new Uint8Array(4));
    tag = Array.from(bytes, (byte) => 'abcdefghijklmnopqrstuvwxyz234567'[byte % 32]).join('');
  }
  const base = tag ? `${slug}-${tag}` : slug;
  let id = base;
  for (let n = 2; taken.has(id) || reservedIds.has(id); n++) id = `${base}-${n}`;
  return id;
}

/** Parse `saved_display_layouts` as GET /api/config returns it: array, JSON text, or absent. */
export function readSavedLayouts(value: unknown): SavedLayoutList {
  let list = value;
  if (list === null || list === undefined) return { layouts: [], problem: '' };
  if (typeof list === 'string') {
    if (list.trim() === '') return { layouts: [], problem: '' };
    try {
      list = JSON.parse(list);
    } catch {
      return { layouts: [], problem: 'The saved display layouts setting could not be read.' };
    }
  }
  if (!Array.isArray(list)) {
    return { layouts: [], problem: 'The saved display layouts setting could not be read.' };
  }
  const layouts: SavedDisplayLayout[] = [];
  const seenIds = new Set<string>();
  const seenNames = new Set<string>();
  for (const raw of list as unknown[]) {
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
      return { layouts: [], problem: 'The saved display layouts setting could not be read.' };
    }
    const item = raw as Record<string, unknown>;
    const id = typeof item.id === 'string' ? item.id : '';
    const name = typeof item.name === 'string' ? item.name.trim() : '';
    if (!validLayoutId(id) || seenIds.has(id) || !name || seenNames.has(name.toLowerCase())) {
      return { layouts: [], problem: 'The saved display layouts setting could not be read.' };
    }
    if (!Array.isArray(item.displays) || item.displays.length === 0 || item.displays.length > MAX_SAVED_LAYOUT_DISPLAYS) {
      return { layouts: [], problem: 'The saved display layouts setting could not be read.' };
    }
    const displays: SavedDisplaySlot[] = [];
    for (const rawSlot of item.displays as unknown[]) {
      if (!rawSlot || typeof rawSlot !== 'object' || Array.isArray(rawSlot)) {
        return { layouts: [], problem: 'The saved display layouts setting could not be read.' };
      }
      const slot = rawSlot as Record<string, unknown>;
      const deviceId = typeof slot.device_id === 'string' ? slot.device_id.trim() : '';
      if (
        !deviceId ||
        !finiteInt(slot.x) ||
        !finiteInt(slot.y) ||
        !finiteInt(slot.width) ||
        !finiteInt(slot.height) ||
        slot.width <= 0 ||
        slot.height <= 0 ||
        typeof slot.primary !== 'boolean'
      ) {
        return { layouts: [], problem: 'The saved display layouts setting could not be read.' };
      }
      const entry: SavedDisplaySlot = {
        device_id: deviceId,
        x: slot.x,
        y: slot.y,
        width: slot.width,
        height: slot.height,
        primary: slot.primary,
      };
      if (typeof slot.display_name === 'string' && slot.display_name.trim()) {
        entry.display_name = slot.display_name.trim();
      }
      if (typeof slot.label === 'string' && slot.label.trim()) {
        entry.label = slot.label.trim();
      }
      displays.push(entry);
    }
    seenIds.add(id);
    seenNames.add(name.toLowerCase());
    layouts.push({ id, name, displays });
  }
  return { layouts, problem: '' };
}

/** Validate a new or edited layout name against existing layouts. */
export function layoutNameError(
  rawName: string,
  layouts: readonly SavedDisplayLayout[],
  ignoreId?: string,
): string {
  const name = rawName.trim();
  if (!name) return 'Enter a name.';
  if (Array.from(name).length > MAX_SAVED_LAYOUT_NAME_CHARS) {
    return 'Use 64 characters or fewer.';
  }
  if (hasControl(name)) return 'Remove control characters from the name.';
  const lower = name.toLowerCase();
  if (layouts.some((layout) => layout.id !== ignoreId && layout.name.trim().toLowerCase() === lower)) {
    return 'Another layout has this name.';
  }
  return '';
}

/**
 * Snapshot the active display arrangement into storable slots.
 * Returns `null` if there is no usable spatial display or the arrangement is invalid.
 */
export function snapshotFromDisplays(
  displays: readonly DisplayDevice[] | null,
  boxes?: readonly LayoutBox[] | null,
): SavedDisplaySlot[] | null {
  if (!displays || displays.length === 0) return null;
  const source = boxes && boxes.length > 0 ? boxes : boxesFromDisplays(displays);
  if (!source || source.length === 0 || source.length !== displays.length) return null;
  const normalized = normalizeOrigin(source);
  if (validateBoxes(normalized) !== null) return null;

  const byId = new Map(normalized.map((box) => [box.id, box]));
  const seenDeviceIds = new Set<string>();
  const slots: SavedDisplaySlot[] = [];
  for (let i = 0; i < displays.length; i++) {
    const display = displays[i]!;
    const box = byId.get(displayIdOf(display, i));
    const deviceId = (box?.deviceId || display.device_id || '').trim();
    if (!box || !deviceId || seenDeviceIds.has(deviceId) || box.width <= 0 || box.height <= 0) {
      return null;
    }
    seenDeviceIds.add(deviceId);
    const slot: SavedDisplaySlot = {
      device_id: deviceId,
      x: Math.round(box.x),
      y: Math.round(box.y),
      width: Math.round(box.width),
      height: Math.round(box.height),
      primary: box.primary,
    };
    const displayName = display.display_name?.trim();
    if (displayName) slot.display_name = displayName;
    const label = display.friendly_name?.trim();
    if (label) slot.label = label;
    slots.push(slot);
  }
  return slots;
}

/** Create a new saved layout from the present displays or valid draft. */
export function buildSavedLayout(
  rawName: string,
  displays: readonly DisplayDevice[] | null,
  boxes: readonly LayoutBox[] | null | undefined,
  existing: readonly SavedDisplayLayout[],
): { ok: true; layout: SavedDisplayLayout } | { ok: false; error: string } {
  if (existing.length >= MAX_SAVED_DISPLAY_LAYOUTS) {
    return { ok: false, error: 'Delete a saved layout before adding another.' };
  }
  const nameProblem = layoutNameError(rawName, existing);
  if (nameProblem) return { ok: false, error: nameProblem };
  const slots = snapshotFromDisplays(displays, boxes);
  if (!slots) {
    return { ok: false, error: 'Connect a usable display before saving a layout.' };
  }
  const name = rawName.trim();
  const id = newLayoutId(name, new Set(existing.map((layout) => layout.id)));
  return { ok: true, layout: { id, name, displays: slots } };
}

/** Rename one saved layout without touching its displays or order. */
export function renameSavedLayout(
  layouts: readonly SavedDisplayLayout[],
  id: string,
  rawName: string,
): { ok: true; layouts: SavedDisplayLayout[] } | { ok: false; error: string } {
  const nameProblem = layoutNameError(rawName, layouts, id);
  if (nameProblem) return { ok: false, error: nameProblem };
  const name = rawName.trim();
  return {
    ok: true,
    layouts: layouts.map((layout) => (layout.id === id ? { ...layout, name } : layout)),
  };
}

/** Remove one saved layout by id. */
export function deleteSavedLayout(
  layouts: readonly SavedDisplayLayout[],
  id: string,
): SavedDisplayLayout[] {
  return layouts.filter((layout) => layout.id !== id);
}

/**
 * Recheck every saved monitor id against the displays connected now.
 * Refuses cleanly on any missing or extra display or invalid geometry — never a partial load.
 */
export function resolveSavedLayout(
  layout: SavedDisplayLayout,
  displays: readonly DisplayDevice[] | null,
): { ok: true; boxes: LayoutBox[] } | { ok: false; error: string } {
  if (!layout.displays.length) {
    return { ok: false, error: `Can’t load ${layout.name}. This layout has no usable display.` };
  }
  const liveDisplays = displays ?? [];
  const liveByDeviceId = new Map<string, { display: DisplayDevice; index: number }>();
  for (let i = 0; i < liveDisplays.length; i++) {
    const display = liveDisplays[i]!;
    const key = display.device_id?.trim();
    if (key) liveByDeviceId.set(key, { display, index: i });
  }

  const missing: number[] = [];
  for (let i = 0; i < layout.displays.length; i++) {
    const slot = layout.displays[i]!;
    if (!liveByDeviceId.has(slot.device_id)) {
      missing.push(i + 1);
    }
  }
  if (missing.length === 1) {
    return {
      ok: false,
      error: `Can’t load ${layout.name}. Reconnect display ${missing[0]} and try again.`,
    };
  }
  if (missing.length > 1) {
    return {
      ok: false,
      error: `Can’t load ${layout.name}. Reconnect displays ${joinNames(missing.map(String))} and try again.`,
    };
  }

  const currentBoxes = boxesFromDisplays(liveDisplays);
  if (!currentBoxes || currentBoxes.length === 0) {
    return {
      ok: false,
      error: `Can’t load ${layout.name}. No usable display arrangement is available right now.`,
    };
  }

  const extraCount = liveDisplays.length - layout.displays.length;
  if (extraCount === 1) {
    return {
      ok: false,
      error: `Can’t load ${layout.name}. Disconnect the extra display and try again.`,
    };
  }
  if (extraCount > 1) {
    return {
      ok: false,
      error: `Can’t load ${layout.name}. Disconnect the extra displays and try again.`,
    };
  }

  const savedByDeviceId = new Map(layout.displays.map((slot) => [slot.device_id, slot]));
  const proposed: LayoutBox[] = [];
  for (const box of currentBoxes) {
    const saved = savedByDeviceId.get(box.deviceId);
    if (!saved) {
      return {
        ok: false,
        error: `Can’t load ${layout.name}. Disconnect the extra display and try again.`,
      };
    }
    proposed.push({
      ...box,
      x: saved.x,
      y: saved.y,
      primary: saved.primary,
    });
  }

  const normalized = normalizeOrigin(proposed);
  if (validateBoxes(normalized) !== null) {
    return {
      ok: false,
      error: `Can’t load ${layout.name}. The current display sizes no longer fit this arrangement.`,
    };
  }
  return { ok: true, boxes: normalized };
}

/** Proportional miniature preview geometry that fits cleanly inside the card's preview frame. */
export function miniPreview(
  layout: SavedDisplayLayout,
  frameWidth = 56,
  frameHeight = 30,
): MiniPreview {
  if (!layout.displays.length) return { widthPct: 100, heightPct: 100, tiles: [] };
  const minX = Math.min(...layout.displays.map((d) => d.x));
  const minY = Math.min(...layout.displays.map((d) => d.y));
  const maxX = Math.max(...layout.displays.map((d) => d.x + Math.max(1, d.width)));
  const maxY = Math.max(...layout.displays.map((d) => d.y + Math.max(1, d.height)));
  const spanX = Math.max(1, maxX - minX);
  const spanY = Math.max(1, maxY - minY);
  const ratio = spanX / spanY;
  const frameRatio = frameWidth / frameHeight;
  let widthPct = 100;
  let heightPct = 100;
  if (ratio >= frameRatio) {
    heightPct = Math.max(42, (frameRatio / ratio) * 100);
  } else {
    widthPct = Math.max(42, (ratio / frameRatio) * 100);
  }
  const tiles: MiniTile[] = layout.displays.map((slot, index) => ({
    index: index + 1,
    left: ((slot.x - minX) / spanX) * 100,
    top: ((slot.y - minY) / spanY) * 100,
    width: (Math.max(1, slot.width) / spanX) * 100,
    height: (Math.max(1, slot.height) / spanY) * 100,
    primary: slot.primary,
  }));
  return { widthPct, heightPct, tiles };
}
