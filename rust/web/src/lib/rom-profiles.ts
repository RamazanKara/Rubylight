// Generic ROM-folder emulator profiles (`library_rom_profiles`).
//
// Mirrors rust/core/session/src/library/rom.rs so every validation rule is
// checked inline before PATCH /api/config is sent to the host.

import { validFolderId } from './shared-folders';

export interface RomProfile {
  /** Stable identifier stored by the host. Empty for a newly added profile until saved. */
  id: string;
  name: string;
  emulator: string;
  args: string;
  rom_dir: string;
  extensions: string[];
  recursive: boolean;
  /** Random suffix for a newly added profile so its id is unique and never reused. Not stored. */
  fresh?: string;
}

export interface RomProfileList {
  profiles: RomProfile[];
  problem: string;
}

export interface RomProfileProblems {
  id: string;
  name: string;
  emulator: string;
  args: string;
  rom_dir: string;
  extensions: string;
}

export const MAX_ROM_PROFILES = 64;
export const MAX_ROM_EXTENSIONS = 64;
export const ROM_PLACEHOLDER = '{rom}';

const reservedIds: ReadonlySet<string> = new Set(['__proto__', 'constructor', 'prototype']);
const text = (value: unknown) => (typeof value === 'string' ? value : value === undefined || value === null ? '' : String(value));

/** Splits a user-typed extensions string (e.g. ".nsp, .xci .iso") into raw tokens. */
export function parseExtensionsText(raw: string): string[] {
  return raw
    .split(/[\s,;]+/)
    .map((part) => part.trim())
    .filter((part) => part !== '');
}

/** Formats a list of extensions for a single text field. */
export function formatExtensions(extensions: readonly string[]): string {
  return extensions.join(', ');
}

/** Normalizes one extension to lowercase `.ext`, or returns null if invalid. */
export function normalizeExtension(raw: string): string | null {
  const trimmed = raw.trim().toLowerCase();
  const body = trimmed.startsWith('.') ? trimmed.slice(1) : trimmed;
  if (!body || body.length > 16) return null;
  if (body.startsWith('.') || body.endsWith('.') || body.includes('..')) return null;
  if (!/^[a-z0-9._-]+$/.test(body)) return null;
  return `.${body}`;
}

/** Mirrors rom.rs `valid_profile_path`: absolute drive path or UNC share, no device paths or traversal. */
export function validProfilePath(path: string): boolean {
  const trimmed = path.trim();
  if (!trimmed || /[\0\r\n"]/.test(trimmed)) return false;
  if (/^(\\\\[.?]\\|\/\/[.?]\/)/.test(trimmed)) return false;
  if (/^[A-Za-z]:[\\/]/.test(trimmed)) {
    return !trimmed.slice(2).includes(':') && !trimmed.slice(3).split(/[\\/]/).some((part) => part === '.' || part === '..');
  }
  if (trimmed.startsWith('\\\\') || trimmed.startsWith('//')) {
    const rest = trimmed.slice(2);
    if (rest.includes(':')) return false;
    const parts = rest.split(/[\\/]/).filter(Boolean);
    return parts.length >= 2 && !parts.some((part) => part === '.' || part === '..');
  }
  return false;
}

/** Mirrors rom.rs `tokenize_args` quote balance rules. */
export function hasBalancedQuotes(template: string): boolean {
  let inQuotes = false;
  for (let i = 0; i < template.length; i++) {
    const ch = template[i];
    if (ch === '\\') {
      let slashes = 1;
      while (template[i + 1] === '\\') {
        i++;
        slashes++;
      }
      if (template[i + 1] === '"') {
        i++;
        if (slashes % 2 === 0) inQuotes = !inQuotes;
      }
    } else if (ch === '"') {
      inQuotes = !inQuotes;
    }
  }
  return !inQuotes;
}

/** Parses `library_rom_profiles` as GET /api/config returns it: array, JSON text, or empty. */
export function readRomProfiles(value: unknown): RomProfileList {
  let list = value;
  if (list === null || list === undefined) return { profiles: [], problem: '' };
  if (typeof list === 'string') {
    if (list.trim() === '') return { profiles: [], problem: '' };
    try {
      list = JSON.parse(list);
    } catch (error) {
      return { profiles: [], problem: `it is not JSON (${error instanceof Error ? error.message : String(error)})` };
    }
  }
  if (!Array.isArray(list)) return { profiles: [], problem: 'it is not a list' };
  const profiles: RomProfile[] = [];
  for (const entry of list as unknown[]) {
    if (!entry || typeof entry !== 'object' || Array.isArray(entry)) {
      return { profiles: [], problem: 'an entry is not a profile' };
    }
    const raw = entry as Record<string, unknown>;
    const extensions = Array.isArray(raw.extensions)
      ? raw.extensions.map((item) => text(item))
      : typeof raw.extensions === 'string'
        ? parseExtensionsText(raw.extensions)
        : [];
    const profile: RomProfile = {
      id: text(raw.id),
      name: text(raw.name),
      emulator: text(raw.emulator),
      args: text(raw.args),
      rom_dir: text(raw.rom_dir),
      extensions,
      recursive: raw.recursive === true,
    };
    if (!profile.id && typeof raw.fresh === 'string') profile.fresh = raw.fresh;
    profiles.push(profile);
  }
  return { profiles, problem: '' };
}

const isBlank = (profile: RomProfile) =>
  profile.id === '' &&
  profile.name.trim() === '' &&
  profile.emulator.trim() === '' &&
  (profile.args.trim() === '' || profile.args.trim() === ROM_PLACEHOLDER) &&
  profile.rom_dir.trim() === '' &&
  profile.extensions.length === 0;

const emptyProblems = (): RomProfileProblems => ({
  id: '',
  name: '',
  emulator: '',
  args: '',
  rom_dir: '',
  extensions: '',
});

/** Per-field validation problems for each profile. A blank new row is dropped on save. */
export function romProfileErrors(profiles: readonly RomProfile[]): RomProfileProblems[] {
  const ids = new Map<string, number>();
  for (const profile of profiles) {
    if (profile.id) {
      const key = profile.id.toLowerCase();
      ids.set(key, (ids.get(key) ?? 0) + 1);
    }
  }
  return profiles.map((profile) => {
    if (isBlank(profile)) return emptyProblems();
    const name = profile.name.trim();
    const emulator = profile.emulator.trim();
    const args = profile.args.trim();
    const romDir = profile.rom_dir.trim();
    const rawExts = profile.extensions.map((ext) => ext.trim()).filter(Boolean);
    const badExt = rawExts.find((ext) => normalizeExtension(ext) === null);
    return {
      id: !profile.id
        ? ''
        : !validFolderId(profile.id)
          ? `The host refuses the saved id “${profile.id}”. Remove this profile and add it again.`
          : (ids.get(profile.id.toLowerCase()) ?? 0) > 1
            ? `Another profile has the saved id “${profile.id}”. Remove one and add it again.`
            : '',
      name: !name
        ? 'Enter a profile name.'
        : name.length > 120
          ? 'Profile name must be at most 120 characters.'
          : '',
      emulator: !emulator
        ? 'Enter the emulator executable path (ending in .exe).'
        : !validProfilePath(emulator)
          ? 'Enter a full path on this PC or network share (no relative paths or ..).'
          : !emulator.toLowerCase().endsWith('.exe')
            ? 'Emulator path must point to an .exe executable.'
            : '',
      args: !args || !args.includes(ROM_PLACEHOLDER)
        ? `Arguments must include ${ROM_PLACEHOLDER} where the ROM path goes.`
        : /[\0\r\n]/.test(args)
          ? 'Arguments cannot contain line breaks.'
          : !hasBalancedQuotes(args)
            ? 'Close every double quote in the arguments template.'
            : '',
      rom_dir: !romDir
        ? 'Enter the ROM folder path.'
        : !validProfilePath(romDir)
          ? 'Enter a full folder path on this PC or network share (no relative paths or ..).'
          : '',
      extensions: rawExts.length === 0
        ? 'Enter at least one file extension, such as .nsp, .iso, .gba.'
        : rawExts.length > MAX_ROM_EXTENSIONS
          ? `Enter at most ${MAX_ROM_EXTENSIONS} extensions.`
          : badExt
            ? `Invalid extension “${badExt}”. Use letters and digits only, such as .nsp or .chd.`
            : '',
    };
  });
}

export function hasRomProfileErrors(profiles: readonly RomProfile[]): boolean {
  if (profiles.filter((profile) => !isBlank(profile)).length > MAX_ROM_PROFILES) return true;
  return romProfileErrors(profiles).some(
    (problem) => problem.id || problem.name || problem.emulator || problem.args || problem.rom_dir || problem.extensions,
  );
}

/** A freshly added ROM profile pre-filled with `{rom}` and a random id suffix. */
export function newRomProfile(): RomProfile {
  const bytes = crypto.getRandomValues(new Uint8Array(4));
  const fresh = Array.from(bytes, (byte) => 'abcdefghijklmnopqrstuvwxyz234567'[byte % 32]).join('');
  return {
    id: '',
    name: '',
    emulator: '',
    args: ROM_PLACEHOLDER,
    rom_dir: '',
    extensions: [],
    recursive: false,
    fresh,
  };
}

export function profileId(name: string, fresh: string, taken: ReadonlySet<string>): string {
  const slug =
    name
      .normalize('NFKD')
      .replace(/[\u0300-\u036f]/g, '')
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, 40)
      .replace(/-+$/, '') || 'profile';
  const tag = fresh.replace(/[^a-z0-9]/g, '').slice(0, 16);
  const base = tag ? `${slug}-${tag}` : slug;
  let id = base;
  for (let n = 2; taken.has(id.toLowerCase()) || reservedIds.has(id); n++) id = `${base}-${n}`;
  return id;
}

/** Profiles normalized for saving to `library_rom_profiles`. */
export function storedRomProfiles(profiles: readonly RomProfile[]): RomProfile[] {
  const kept = profiles.filter((profile) => !isBlank(profile));
  const taken = new Set(kept.map((profile) => profile.id.toLowerCase()).filter(Boolean));
  return kept.map((profile) => {
    const id = profile.id || profileId(profile.name, profile.fresh ?? '', taken);
    taken.add(id.toLowerCase());
    const seen = new Set<string>();
    const extensions: string[] = [];
    for (const raw of profile.extensions) {
      const normalized = normalizeExtension(raw);
      if (normalized && !seen.has(normalized)) {
        seen.add(normalized);
        extensions.push(normalized);
      }
    }
    return {
      id,
      name: profile.name.trim(),
      emulator: profile.emulator.trim(),
      args: profile.args.trim(),
      rom_dir: profile.rom_dir.trim(),
      extensions,
      recursive: Boolean(profile.recursive),
    };
  });
}
