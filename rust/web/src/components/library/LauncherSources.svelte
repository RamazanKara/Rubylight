<script lang="ts" module>
  import { posixHost } from '../../lib/platform';
  import type { LibraryDiscovery, LibrarySource } from '../../lib/api';
  import { LAUNCHER_GROUPS } from '../../lib/schema/library';
  import { groupAnchor } from '../../lib/settings-schema';

  /** The setting that turns each launcher on, the same switch for every launcher. */
  export const LAUNCHER_KEYS: Record<LibrarySource, string | null> = {
    steam: 'steam_enabled',
    epic: 'library_epic_enabled',
    battlenet: 'library_battlenet_enabled',
    ea: 'library_ea_enabled',
    ubisoft: 'library_ubisoft_enabled',
    gog: 'library_gog_enabled',
    microsoft: 'library_microsoft_enabled',
    // Game folders and ROM folders are on when configured.
    local: null,
    rom: null,
  };
  /** A launcher's own sync switch of earlier releases, kept as an override of the shared Library sync one (`library_auto_sync`) where it differed. */
  export const AUTO_SYNC_KEYS: Record<LibrarySource, string> = {
    steam: 'steam_auto_sync',
    epic: 'epic_auto_sync',
    battlenet: 'battlenet_auto_sync',
    ea: 'ea_auto_sync',
    ubisoft: 'ubisoft_auto_sync',
    gog: 'gog_auto_sync',
    microsoft: 'microsoft_auto_sync',
    local: 'library_local_auto_sync',
    rom: 'library_rom_auto_sync',
  };
  /** Shown order: the big launchers first, game folders and ROM folders last. */
  export const LAUNCHER_ORDER: LibrarySource[] = posixHost ? ['steam', 'epic', 'gog', 'local', 'rom'] : ['steam', 'epic', 'battlenet', 'microsoft', 'ea', 'ubisoft', 'gog', 'local', 'rom'];
  /** Settings › Games, where the games' settings are. */
  export const GAMES_SETTINGS = '/settings/games';
  /** A launcher's options: its own group in Settings › Games, as Steam's. */
  export const optionsHref = (source: LibrarySource | 'playnite' | 'playcaddy') =>
    `${GAMES_SETTINGS}#${groupAnchor(LAUNCHER_GROUPS[source] ?? 'Steam options')}`;

  export type Source = LibraryDiscovery['sources'][number];
  /** A launcher the PC does not have: read, and found with no games. Its switch can do nothing. */
  export const notInstalled = (source: Source, games: LibraryDiscovery['games']) =>
    source.state === 'unavailable' && !games.some((game) => game.source === source.source);
  /** One line for a launcher, in the same words for every launcher. */
  export function describe(source: Source, games: LibraryDiscovery['games']): { text: string; tone: 'ok' | 'muted' | 'warn' } {
    const mine = games.filter((game) => game.source === source.source);
    const added = mine.filter((game) => game.already_added).length;
    if (source.state === 'disabled') {
      if (source.source === 'local') return { text: 'No game folders chosen', tone: 'muted' };
      if (source.source === 'rom') return { text: 'No ROM folders configured', tone: 'muted' };
      return { text: 'Off', tone: 'muted' };
    }
    if (notInstalled(source, games)) return { text: 'Not installed on this PC', tone: 'muted' };
    if (source.state === 'error') {
      return { text: `Some games could not be read${mine.length ? `; ${added} of ${mine.length} in your library` : ''}`, tone: 'warn' };
    }
    if (mine.length === 0) return { text: 'No games installed', tone: 'muted' };
    const all = `${mine.length} ${mine.length === 1 ? 'game' : 'games'}, all in your library`;
    return { text: added === mine.length ? all : `${added} of ${mine.length} ${mine.length === 1 ? 'game' : 'games'} in your library`, tone: 'ok' };
  }
</script>

<script lang="ts">
  import FailureText from '../FailureText.svelte';
  // Where the library's games come from: every launcher in one list, with the same switch,
  // the same status words and one Sync now, Steam no different from the others.
  import { onMount } from 'svelte';
  import Button from '../Button.svelte';
  import Dialog from '../Dialog.svelte';
  import Panel from '../Panel.svelte';
  import Icon from '../Icon.svelte';
  import Switch from '../settings/Switch.svelte';
  import RomProfilesControl from '../settings/RomProfilesControl.svelte';
  import LauncherMark from './LauncherMark.svelte';
  import { api, type Config, type ConfigValue, type PlayCaddyStatus, type PlayniteStatus } from '../../lib/api';
  import { failed, notify } from '../../lib/feedback.svelte';
  import { hasRomProfileErrors, newRomProfile, readRomProfiles, storedRomProfiles, type RomProfile } from '../../lib/rom-profiles';
  import { link } from '../../lib/router.svelte';
  import { counted, removedGames, restoreMessage, toggled } from './selection.svelte';

  let {
    removed = [],
    onsynced,
  }: {
    /** The removed games' `launcher-dismissed` keys, from the app list. */
    removed?: string[];
    onsynced?: () => void;
  } = $props();

  let catalog = $state<LibraryDiscovery | null>(null);
  let config = $state<Config>({});
  let playnite = $state<PlayniteStatus | null>(null);
  let playcaddy = $state<PlayCaddyStatus | null>(null);
  let error = $state('');
  let loading = $state(true);
  let syncing = $state(false);
  let saving = $state<string | null>(null);

  const rows = $derived(
    LAUNCHER_ORDER.map((id) => catalog?.sources.find((source) => source.source === id)).filter((source): source is Source => Boolean(source)),
  );
  const flag = (key: string, fallback: boolean) => {
    const value = config[key];
    if (value === undefined || value === null || value === '') return fallback;
    return !['false', 'no', '0', 'off', 'disabled'].includes(String(value).trim().toLowerCase());
  };
  /** Every launcher that is on keeps itself in step; one that does not syncs with Sync now. */
  const automatic = $derived(
    rows.every((source) => source.state === 'disabled' || flag(AUTO_SYNC_KEYS[source.source], flag('library_auto_sync', true))),
  );

  /** Off, only the games played last are kept in the library. */
  const everything = $derived(flag('library_sync_all_installed', true));
  const syncNote = $derived(
    !automatic
      ? 'Not every launcher here syncs by itself. After you install a game, press Sync now.'
      : everything
        ? 'Every installed game is added by itself and removed when you uninstall it.'
        : 'The games you played last are added by themselves. Older ones are removed again.',
  );

  async function load() {
    loading = true;
    try {
      const [found, stored, plugin, caddy] = await Promise.all([
        api.library.discovery(),
        api.config.get(),
        posixHost ? null : api.playnite.status().catch(() => null),
        posixHost ? null : api.playcaddy.status().catch(() => null),
      ]);
      // A host that has not read its launchers yet answers without lists.
      catalog = { ...found, sources: found.sources ?? [], games: found.games ?? [] };
      config = stored;
      playnite = plugin;
      playcaddy = caddy;
      error = '';
    } catch (reason) {
      error = reason instanceof Error ? reason.message : String(reason);
    } finally {
      loading = false;
    }
  }
  onMount(() => {
    void load();
  });

  async function toggle(key: string, on: boolean) {
    saving = key;
    try {
      await api.config.patch({ [key]: on });
      config = { ...config, [key]: on };
      if (key === 'playcaddy_enabled') {
        await api.playcaddy.sync().catch(() => null);
        onsynced?.();
      }
      await load();
      if (on && key !== 'playcaddy_enabled') await syncAll(false);
    } catch (reason) {
      failed('Saving the launcher setting failed', reason, 'danger');
    } finally {
      saving = null;
    }
  }

  // Manage generic ROM-folder emulator profiles directly from the Library page.
  let romOpen = $state(false);
  let romSaving = $state(false);
  let romDraft = $state<ConfigValue>([]);
  const romDraftList = $derived(readRomProfiles(romDraft));
  const romInvalid = $derived(hasRomProfileErrors(romDraftList.profiles));

  function openRomProfiles() {
    const read = readRomProfiles(config.library_rom_profiles);
    if (read.problem) {
      romDraft = config.library_rom_profiles ?? '';
    } else {
      romDraft = (read.profiles.length ? read.profiles : [newRomProfile()]) as unknown as ConfigValue;
    }
    romOpen = true;
  }

  async function saveRomProfiles() {
    if (romInvalid || romSaving) return;
    romSaving = true;
    try {
      const cleaned: RomProfile[] = storedRomProfiles(romDraftList.profiles);
      const nextValue: ConfigValue = cleaned.length > 0 ? (cleaned as unknown as ConfigValue) : null;
      await api.config.patch({ library_rom_profiles: nextValue });
      config = { ...config, library_rom_profiles: nextValue };
      romOpen = false;
      await syncAll(true);
    } catch (reason) {
      failed('Saving ROM folder profiles failed', reason, 'danger');
    } finally {
      romSaving = false;
    }
  }

  // Restore removed games: all ticked to start with, the usual wish after a change of mind.
  let restoreOpen = $state(false);
  let restoring = $state(false);
  let restorePicked = $state.raw<Set<string>>(new Set());
  const removedList = $derived(removedGames(removed, catalog?.games ?? []));
  const restoreKeys = $derived(removed.filter((key) => restorePicked.has(key)));

  function openRestore() {
    restorePicked = new Set(removed);
    restoreOpen = true;
  }

  async function restore() {
    if (restoreKeys.length === 0) return;
    restoring = true;
    try {
      const { restored } = await api.library.restore(restoreKeys);
      restoreOpen = false;
      const synced = await syncAll(false);
      // The removed list is shorter now, whatever the sync did.
      if (!synced) onsynced?.();
      const message = restoreMessage(restored, synced);
      notify(message.text, message.tone);
    } catch (reason) {
      failed('Restoring the games failed', reason, 'danger');
    } finally {
      restoring = false;
    }
  }

  const playcaddyState = $derived.by(() => {
    if (!playcaddy?.enabled) return 'Off';
    if (!playcaddy.available) return 'Not installed on this PC';
    if (!playcaddy.entry_present) return 'PlayCaddy (Fullscreen) is hidden — restore it below';
    if (playcaddy.active) return 'Running — PlayCaddy (Fullscreen) is in your library';
    return 'Installed — adds PlayCaddy (Fullscreen) to your library';
  });

  /** Playnite's line, with the plugin version: the details its own bar used to show. */
  const playniteState = $derived.by(() => {
    if (!playnite?.enabled) return 'Off';
    if (!playnite.installed) return 'Install the plugin to add individual games from Playnite.';
    const plugin = playnite.installed_version ? ` · plugin ${playnite.installed_version}` : '';
    if (!playnite.active) return `Syncs while Playnite runs${plugin}`;
    return `${counted(playnite.game_count, 'game')}, kept in step while Playnite runs${plugin}`;
  });

  // The Rubylight plugin is how Playnite hands over its games; its row installs and updates it.
  let installing = $state(false);
  async function installPlugin() {
    installing = true;
    try {
      const result = await api.playnite.install();
      notify(
        result.restart_required ? 'Plugin installed. Restart Playnite to load it.' : 'Plugin installed. It loads when Playnite starts.',
        'ok',
      );
      await load();
    } catch (reason) {
      failed('Installing the Playnite plugin failed', reason);
    } finally {
      installing = false;
    }
  }

  /** Whether the launchers synced; a failure is shown here. A Playnite failure is
   *  shown too, beside the other sources' result, since this is its only sync. */
  async function syncAll(announce = true): Promise<boolean> {
    syncing = true;
    const playniteRun = playnite?.active && playnite.enabled ? api.playnite.sync().then(
      (result) => ({ result, error: null as unknown }),
      (error: unknown) => ({ result: null, error }),
    ) : Promise.resolve(null);
    const reportPlaynite = async () => {
      const run = await playniteRun;
      if (run?.error && playnite?.installed) failed('Syncing Playnite failed', run.error);
      else if (run?.error && announce) notify('Install the plugin to add individual games from Playnite.');
      return run?.result ?? null;
    };
    let steamError: unknown = null;
    const steamSource = catalog?.sources.find((source) => source.source === 'steam');
    const steamEnabled = flag('steam_enabled', steamSource ? steamSource.state !== 'disabled' : false);
    const syncSteam = Boolean(steamEnabled && (!steamSource || !notInstalled(steamSource, catalog?.games ?? [])));
    try {
      const [steam, launchers] = await Promise.all([
        syncSteam
          ? api.steam.sync().catch((err: unknown) => {
              steamError = err;
              return null;
            })
          : Promise.resolve(null),
        api.library.sync(),
      ]);
      const played = await reportPlaynite();
      onsynced?.();
      if (steamError) {
        failed('Syncing Steam failed', steamError);
      } else if (announce) {
        if (launchers?.playnite && !playnite?.active) {
          notify('Playnite manages your library — open Playnite to sync games.');
        } else {
          const changed = (steam?.changed ?? false) || launchers.added + launchers.removed > 0 || (played?.changed ?? false);
          notify(changed ? 'Your library is up to date with your launchers.' : 'Nothing new: your library already has every game.', 'ok');
        }
      }
      await load();
      return true;
    } catch (reason) {
      failed('Syncing the launchers failed', reason);
      await reportPlaynite();
      return false;
    } finally {
      syncing = false;
    }
  }
</script>

<Panel title="Where your games come from" flush>
  {#snippet actions()}
    <Button icon="refresh" busy={syncing} disabled={loading && !catalog} onclick={() => syncAll()}>Sync now</Button>
  {/snippet}
  {#if error}
    <div class="problem"><div class="notice danger" role="alert"><FailureText title="Could not read the launchers." detail={error} /><Button size="sm" onclick={load}>Retry</Button></div></div>
  {/if}
  {#if !catalog && loading}
    <ul class="sources" aria-busy="true" aria-label="Launchers">
      {#each LAUNCHER_ORDER as id (id)}<li class="source placeholder"><span class="tile"></span><span class="line"></span></li>{/each}
    </ul>
  {:else if catalog}
    <ul class="sources" aria-label="Launchers">
      {#each rows as source (source.source)}
        {@const state = describe(source, catalog.games)}
        {@const key = LAUNCHER_KEYS[source.source]}
        {@const absent = notInstalled(source, catalog.games)}
        <li class="source" class:off={source.state === 'disabled' || absent}>
          <span class="tile" aria-hidden="true"><LauncherMark source={source.source} /></span>
          <span class="text">
            <strong id="launcher-{source.source}">{source.name}</strong>
            <span class="state {state.tone}">{#if state.tone === 'warn'}<Icon name="alert" size={14} />{/if}{state.text}</span>
          </span>
          {#if key}
            {@render options(source.source, source.name)}
            <label
              class="switch-label"
              class:disabled={absent}
              title={absent ? `${source.name} is not installed on this PC` : `${source.name}: ${source.state === 'disabled' ? 'off' : 'on'}`}
            >
              <span class="visually-hidden">Add games from {source.name}</span>
              <Switch
                checked={source.state !== 'disabled' && !absent}
                disabled={absent}
                describedby="launcher-{source.source}"
                onchange={(on) => toggle(key, on)}
              />
            </label>
          {:else if source.source === 'rom'}
            <Button size="sm" onclick={openRomProfiles}>Manage profiles</Button>
          {:else}
            <Button size="sm" href={optionsHref(source.source)}>Choose folders</Button>
          {/if}
          {#if saving === key && key}<span class="visually-hidden" role="status">Saving…</span>{/if}
        </li>
      {/each}
      {#if playnite?.available || playnite?.installed}
        <li class="source" class:off={!playnite.enabled}>
          <span class="tile" aria-hidden="true"><LauncherMark source="playnite" /></span>
          <span class="text">
            <strong id="launcher-playnite">Playnite</strong>
            <span class="state {playnite.enabled ? (playnite.installed ? 'ok' : 'muted') : 'muted'}">
              {playniteState}
            </span>
            {#if playnite.enabled && (!playnite.complete || playnite.update_available)}
              <span class="plugin">
                <Button size="sm" icon="download" busy={installing} disabled={syncing} onclick={installPlugin}>
                  {playnite.complete ? 'Update plugin' : 'Install plugin'}
                </Button>
              </span>
            {/if}
          </span>
          {@render options('playnite', 'Playnite')}
          <label class="switch-label">
            <span class="visually-hidden">Add games from Playnite</span>
            <Switch checked={playnite.enabled} describedby="launcher-playnite" onchange={(on) => toggle('playnite_enabled', on)} />
          </label>
        </li>
      {/if}
      {#if playcaddy?.available}
        <li class="source" class:off={!playcaddy.enabled}>
          <span class="tile" aria-hidden="true"><LauncherMark source="playcaddy" /></span>
          <span class="text">
            <strong id="launcher-playcaddy">PlayCaddy</strong>
            <span class="state {playcaddy.enabled ? 'ok' : 'muted'}">
              {playcaddyState}
            </span>
          </span>
          {@render options('playcaddy', 'PlayCaddy')}
          <label class="switch-label">
            <span class="visually-hidden">Enable PlayCaddy Fullscreen</span>
            <Switch checked={playcaddy.enabled} describedby="launcher-playcaddy" onchange={(on) => toggle('playcaddy_enabled', on)} />
          </label>
        </li>
      {/if}
    </ul>
    <p class="foot muted note">
      {syncNote}
      {#if playnite?.active && playnite.enabled && playnite.installed}While Playnite runs, it adds the games of every launcher.{/if}
      <a href={GAMES_SETTINGS} use:link>Change this in Settings</a>
    </p>
    {#if removed.length > 0}
      <div class="foot muted removed">
        <span>{counted(removed.length, 'game')} you removed {removed.length === 1 ? 'stays' : 'stay'} out of your library.</span>
        <Button size="sm" icon="refresh" disabled={syncing} onclick={openRestore}>Restore removed games</Button>
      </div>
    {/if}
  {/if}
</Panel>

{#snippet options(source: Parameters<typeof optionsHref>[0], name: string)}
  <a class="options" href={optionsHref(source)} use:link aria-label="{name} options" title="{name} options"><Icon name="settings" size={18} /></a>
{/snippet}

<Dialog
  bind:open={restoreOpen}
  title="Restore removed games"
  description="The games you pick join your library again if they are still installed."
  dismissible={!restoring}
>
  <div class="pick-all">
    <Button size="sm" variant="ghost" onclick={() => (restorePicked = new Set(removed))}>Select all</Button>
    <Button size="sm" variant="ghost" disabled={restoreKeys.length === 0} onclick={() => (restorePicked = new Set())}>Select none</Button>
  </div>
  <ul class="removed-list" aria-label="Removed games">
    {#each removedList as game (game.key)}
      <li>
        <label class="check">
          <input type="checkbox" checked={restorePicked.has(game.key)} onchange={() => (restorePicked = toggled(restorePicked, game.key))} />
          <span>{game.name} <span class="muted">· {game.launcher}</span></span>
        </label>
      </li>
    {/each}
  </ul>
  {#snippet actions()}
    <Button disabled={restoring} onclick={() => (restoreOpen = false)}>Cancel</Button>
    <Button variant="primary" busy={restoring} disabled={restoreKeys.length === 0} onclick={restore}>
      Restore {counted(restoreKeys.length, 'game')}
    </Button>
  {/snippet}
</Dialog>

<Dialog
  bind:open={romOpen}
  title="ROM folder profiles"
  description="For each emulator, choose its program and the folder with its games."
  dismissible={!romSaving}
>
  <div class="rom-dialog-body">
    <RomProfilesControl
      id="library-rom-profiles"
      value={romDraft}
      onchange={(next) => (romDraft = next)}
    />
  </div>
  {#snippet actions()}
    <Button disabled={romSaving} onclick={() => (romOpen = false)}>Cancel</Button>
    <Button variant="primary" busy={romSaving} disabled={romInvalid} onclick={saveRomProfiles}>
      Save &amp; rescan
    </Button>
  {/snippet}
</Dialog>

<style>
  .problem {
    padding: var(--space-4) var(--inset) 0;
  }
  .sources {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 21rem), 1fr));
    gap: 0 var(--space-7);
    margin: 0;
    padding: var(--space-2) var(--inset);
    list-style: none;
  }
  .source {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-width: 0;
    min-height: 60px;
    padding-block: var(--space-2);
  }
  .tile {
    display: grid;
    flex: none;
    place-items: center;
    width: 38px;
    height: 38px;
    border-radius: var(--radius-sm);
    background: var(--control);
    color: var(--ink);
  }
  .off .tile {
    background: var(--sunken);
    color: var(--muted);
  }
  .off .text strong {
    color: var(--ink-2);
  }
  .text {
    display: grid;
    flex: 1;
    gap: 2px;
    min-width: 0;
    line-height: var(--leading-snug);
  }
  /* Longer languages: the button goes under the words instead of squeezing them. */
  :global(:root:not(:lang(en))) .source:has(> :global(.button)) {
    flex-wrap: wrap;
  }
  :global(:root:not(:lang(en))) .source:has(> :global(.button)) .text {
    flex-basis: 9rem;
  }
  :global(:root:not(:lang(en))) .source > :global(.button) {
    margin-inline-start: auto;
  }
  .text strong {
    font-weight: var(--weight-semibold);
  }
  .state {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--muted);
    font-size: var(--text-xs);
  }
  .state.ok {
    color: var(--ink-2);
  }
  .state.warn {
    color: var(--warn);
  }
  .plugin {
    display: flex;
    margin-top: var(--space-1);
  }
  .options {
    display: grid;
    flex: none;
    place-items: center;
    width: var(--control-height);
    height: var(--control-height);
    margin-inline-end: calc(-1 * var(--space-2));
    border-radius: var(--radius);
    color: var(--muted);
  }
  .options:hover {
    background: var(--sunken);
    color: var(--ink);
  }
  .switch-label {
    display: inline-flex;
    align-items: center;
    min-height: var(--control-height);
    cursor: pointer;
  }
  .switch-label.disabled {
    cursor: not-allowed;
  }
  .placeholder .tile {
    background: var(--skeleton);
    border-color: transparent;
  }
  .placeholder .line {
    flex: 1;
    height: 14px;
    max-width: 180px;
    border-radius: var(--radius-sm);
    background: var(--skeleton);
  }
  .foot {
    padding: var(--space-3) var(--inset);
    border-top: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .note a {
    white-space: nowrap;
  }
  .removed {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2) var(--space-3);
  }
  .pick-all {
    display: flex;
    gap: var(--space-2);
  }
  .removed-list {
    display: grid;
    gap: var(--space-1);
    max-height: 50vh;
    overflow-y: auto;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-height: var(--control-height);
    padding: var(--space-1) var(--space-2);
    border-radius: var(--radius-sm);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .check:hover {
    background: var(--sunken);
  }
  .rom-dialog-body {
    max-height: 60vh;
    overflow-y: auto;
  }
</style>
