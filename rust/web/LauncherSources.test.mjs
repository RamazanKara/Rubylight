import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

// The router reads the page's address when the component loads.
globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const source = readFileSync(new URL('./src/components/library/LauncherSources.svelte', import.meta.url), 'utf8');
const marks = readFileSync(new URL('./src/components/library/LauncherMark.svelte', import.meta.url), 'utf8');
const server = await createTestServer();
const sources = await server.ssrLoadModule('/src/components/library/LauncherSources.svelte');
const { schema, groupAnchor } = await server.ssrLoadModule('/src/lib/settings-schema.ts');
const { LAUNCHER_GROUPS } = await server.ssrLoadModule('/src/lib/schema/library.ts');

test('every launcher’s Options is a gear beside its switch, named for the launcher, and leaves the status line its width', () => {
  // The same gear for each launcher that has a setting, and for Playnite.
  assert.match(source, /\{#if key\}\s*\{@render options\(source\.source, source\.name\)\}\s*<label/);
  assert.match(source, /\{#snippet options\([^\n]*\)\}\s*<a class="options" href=\{optionsHref\(source\)\} use:link aria-label="\{name\} options" title="\{name\} options"><Icon name="settings"[^\n]*<\/a>\s*\{\/snippet\}/);
  // A fixed square: the text column takes the rest of the row.
  assert.match(source, /\.options \{[^}]*flex: none;[^}]*width: var\(--control-height\);\s*height: var\(--control-height\);/);
  assert.match(source, /<strong id="launcher-\{source\.source\}">\{source\.name\}<\/strong>\s*<span class="state /);
});

test('each launcher’s Options opens its own group in Settings › Games', () => {
  const groups = new Set(schema.settings.filter((setting) => setting.category === 'library').map((setting) => setting.group));
  for (const launcher of [...sources.LAUNCHER_ORDER, 'playnite', 'playcaddy']) {
    const group = LAUNCHER_GROUPS[launcher];
    assert.ok(groups.has(group), `${launcher}: ${group} is a group of the Games tab`);
    assert.equal(sources.optionsHref(launcher), `/settings/games#${groupAnchor(group)}`);
  }
  assert.equal(sources.optionsHref('epic'), '/settings/games#epic-games-options');
  assert.equal(sources.optionsHref('local'), '/settings/games#game-folders');
  assert.equal(sources.optionsHref('rom'), '/settings/games#rom-folders');
  assert.equal(sources.optionsHref('playnite'), '/settings/games#playnite');
  assert.equal(sources.optionsHref('playcaddy'), '/settings/games#playcaddy');
  // Every launcher syncs by itself under the shared Library sync switch.
  const keys = new Set(schema.settings.map((setting) => setting.key));
  assert.ok(keys.has('library_auto_sync'));
});

// Nightjar issue 7: Steam turned off here came back on after a reload while Steam library stayed
// off. Each switch saves the same setting its launcher's group in Settings › Games shows.
test('each launcher’s switch saves the setting its options group shows', () => {
  const byKey = new Map(schema.settings.map((setting) => [setting.key, setting]));
  for (const launcher of sources.LAUNCHER_ORDER) {
    const key = sources.LAUNCHER_KEYS[launcher];
    if (launcher === 'local' || launcher === 'rom') {
      assert.equal(key, null, `${launcher} is on while configured`);
      continue;
    }
    const setting = byKey.get(key);
    assert.ok(setting, `${launcher}: ${key} is a setting`);
    assert.equal(setting.control.kind, 'toggle', key);
    assert.equal(setting.group, LAUNCHER_GROUPS[launcher], key);
    assert.equal(setting.default, true, key);
  }
  assert.equal(sources.LAUNCHER_KEYS.steam, 'steam_enabled');
  assert.equal(byKey.get('steam_enabled').label, 'Steam library');
  // The switch shows the host's scan, which skips a launcher whose setting is off.
  assert.match(source, /onchange=\{\(on\) => toggle\(key, on\)\}/);
  assert.match(source, /api\.config\.patch\(\{ \[key\]: on \}\)/);
});

test('a launcher the PC does not have shows its switch off and disabled', () => {
  const missing = { source: 'gog', name: 'GOG', state: 'unavailable' };
  assert.equal(sources.notInstalled(missing, []), true);
  assert.deepEqual(sources.describe(missing, []), { text: 'Not installed on this PC', tone: 'muted' });
  // A launcher that could not be read but has games is installed.
  assert.equal(sources.notInstalled(missing, [{ source: 'gog', id: '1', name: 'Gwent' }]), false);
  assert.equal(sources.notInstalled({ ...missing, state: 'available' }, []), false);
  assert.match(source, /checked=\{source\.state !== 'disabled' && !absent\}\s*disabled=\{absent\}/);
  assert.match(source, /title=\{absent \? `\$\{source\.name\} is not installed on this PC`/);
});

test('launcher tiles show each launcher’s mark, not letters', () => {
  assert.match(source, /<LauncherMark source=\{source\.source\} \/>/);
  assert.match(source, /<LauncherMark source="playnite" \/>/);
  assert.match(source, /<LauncherMark source="playcaddy" \/>/);
  assert.doesNotMatch(source, /MONOGRAM|monogram/);
  // Game folders take the last branch, a folder.
  for (const launcher of [...sources.LAUNCHER_ORDER.filter((id) => id !== 'local'), 'playnite', 'playcaddy']) {
    assert.match(marks, new RegExp(`\\{(#|:else )if source === '${launcher}'\\}`), launcher);
  }
  assert.doesNotMatch(marks, /<text\b/, 'marks are drawn, never lettered');
});

test('Playnite shows once, in the launcher list, and keeps its plugin, options and version', () => {
  const page = readFileSync(new URL('./src/pages/Library.svelte', import.meta.url), 'utf8');
  assert.doesNotMatch(page, /PlayniteSource/, 'no second Playnite bar under the panel');
  assert.match(source, /api\.playnite\.install\(\)/);
  // A connector without the script can sync games but still needs Install plugin.
  assert.match(source, /playnite\.enabled && \(!playnite\.complete \|\| playnite\.update_available\)/);
  assert.match(source, /playnite\.complete \? 'Update plugin' : 'Install plugin'/);
  assert.match(source, /\{@render options\('playnite', 'Playnite'\)\}/);
  assert.match(source, /plugin \$\{playnite\.installed_version\}/);
  // The panel's Sync now still syncs Playnite while it runs.
  assert.match(source, /playnite\?\.active && playnite\.enabled \? api\.playnite\.sync\(\)/);
});

test('the panel links to Settings › Games, not the old tab names', () => {
  assert.match(source, /<a href=\{GAMES_SETTINGS\} use:link>Change this in Settings<\/a>/);
  assert.equal(sources.GAMES_SETTINGS, '/settings/games');
  for (const file of ['src/components/library/LauncherSources.svelte', 'src/pages/LibraryImport.svelte', 'src/components/library/AppEditor.svelte', 'src/components/library/LosslessSettings.svelte']) {
    const text = readFileSync(new URL(`./${file}`, import.meta.url), 'utf8');
    assert.doesNotMatch(text, /Games & automation|Settings → (Games|Library)/, file);
  }
});
