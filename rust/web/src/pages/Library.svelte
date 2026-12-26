<script lang="ts">
  import { onMount } from 'svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import PageHeader from '../components/PageHeader.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import { runningName } from '../components/library/app';
  import AppEditor from '../components/library/AppEditor.svelte';
  import LibraryGrid from '../components/library/LibraryGrid.svelte';
  import LauncherSources from '../components/library/LauncherSources.svelte';
  import { errorMessage as reason } from '../lib/errors';
  import { api, type App, type SessionStatus } from '../lib/api';
  import { failed } from '../lib/feedback.svelte';
  import { poll } from '../lib/format';
  import { fetchSessionStatus, refreshMetadata, session } from '../lib/session.svelte';
  import { match, navigate } from '../lib/router.svelte';

  let apps = $state<App[] | null>(null);
  /** The synced games removed from the library, which a restore can bring back. */
  let removed = $state<string[]>([]);
  let loadError = $state('');
  let status = $state<SessionStatus | null>(null);
  const running = $derived(runningName(status));
  // Only a game that runs changes what can be done here; the covers need no instructions.
  const guidance = $derived(running ? `Quit ${running} to start another game.` : undefined);
  let reordering = $state(false);
  let latestLoad = 0;

  /** null on the grid, 'new' for a new app, otherwise the app's uuid. */
  const editing = $derived(match('/library/new') ? 'new' : (match('/library/:uuid')?.uuid ?? null));


  async function load() { await reload(); }

  async function reload(keepEditor?: string) {
    // A slow reload must not put an older list back.
    const id = ++latestLoad;
    try {
      const library = await api.apps.list();
      if (id !== latestLoad) return;
      // Deleted between a save conflict and this read. Publishing the list would unmount the
      // editor and lose its unsaved draft. The next Save can offer to add the game again.
      const kept = keepEditor ? library.apps?.find(app => app.uuid === keepEditor) : undefined;
      if (keepEditor && !kept) return;
      apps = library.apps ?? [];
      removed = library['launcher-dismissed'] ?? [];
      loadError = '';
      return kept?.revision;
    } catch (error) {
      if (id === latestLoad) loadError = reason(error);
    }
  }

  async function refreshStatus() {
    try {
      status = await fetchSessionStatus();
    } catch {
      // The Running badge keeps its last state.
    }
  }

  onMount(() => {
    void load();
    // Opened directly, the editor still needs what the host offers, such as RTX HDR and RTX Video.
    if (!session.metadata) refreshMetadata().catch(() => {});
    return poll(refreshStatus, 5000);
  });

  async function reorder(next: App[]) {
    if (reordering) return;
    reordering = true;
    apps = next;
    try {
      await api.apps.reorder(next.flatMap((app) => (app.uuid ? [app.uuid] : [])));
    } catch (error) {
      failed('Saving the order failed', error, 'danger');
      await load();
    } finally {
      reordering = false;
    }
  }

  const current = $derived(editing && editing !== 'new' ? apps?.find((app) => app.uuid === editing) : undefined);
  // Moving needs every app's uuid; the host puts apps it is not given at the end.
  const position = $derived.by(() => {
    if (!apps || !current || apps.some((app) => !app.uuid)) return null;
    return { index: apps.findIndex((app) => app.uuid === current.uuid), count: apps.length };
  });

  async function move(uuid: string, delta: -1 | 1) {
    if (!apps) return;
    const from = apps.findIndex((app) => app.uuid === uuid);
    const to = from + delta;
    if (from < 0 || to < 0 || to >= apps.length) return;
    const next = apps.slice();
    const [moved] = next.splice(from, 1);
    if (moved) next.splice(to, 0, moved);
    await reorder(next);
  }

  async function saved(uuid: string, created: boolean) {
    await load();
    if (created) navigate(`/library/${encodeURIComponent(uuid)}`, { replace: true });
  }

  function deleted(uuid: string) {
    // The app is gone, so its unsaved edits are too: no "Discard changes?" on the way out.
    navigate('/library', { force: true });
    if (apps) apps = apps.filter((app) => app.uuid !== uuid);
    void load();
  }
</script>

{#snippet addApp()}
  <Button variant="primary" icon="plus" href="/library/import">Add games</Button>
  <!-- On a phone this waits on the Add games page. -->
  <span class="wide"><Button href="/library/new">Add manually</Button></span>
{/snippet}

{#if editing === null}
  <PageHeader title="Games" subtitle={apps?.length ? guidance : undefined} actions={apps?.length === 0 ? undefined : addApp} inline />

  {#if loadError}
    <div class="notice danger load-error" role="alert">
      <span>{apps ? 'Could not refresh the library' : 'Could not load the library'}: {loadError}</span>
      <Button size="sm" onclick={load}>Retry</Button>
    </div>
  {/if}


  {#if apps === null}
    {#if !loadError}
      <div class="loading">
        <Skeleton shape="block" width="min(380px, 100%)" height="var(--control-height)" label="Loading your games" />
        <ul class="covers" aria-hidden="true">
          {#each [0, 1, 2, 3, 4, 5] as index (index)}
            <li><Skeleton shape="block" height="100%" /><Skeleton width="70%" /></li>
          {/each}
        </ul>
      </div>
    {/if}
  {:else if apps.length === 0}
    <section class="empty-library" aria-label="Empty library">
      <EmptyState icon="library" title="No games yet">
        <p>Installed games from the launchers below appear here automatically. You can also choose games to add, or add any program.</p>
        <div class="empty-actions">
          <Button variant="primary" icon="plus" href="/library/import">Add games</Button>
          <Button href="/library/new">Add manually</Button>
        </div>
      </EmptyState>
    </section>
  {:else}
    <LibraryGrid {apps} {status} {reordering} onreorder={reorder} onstatus={refreshStatus} onremoved={load} />
  {/if}
  <div class="origins"><LauncherSources {removed} onsynced={load} /></div>
{:else}
  {#key editing}
    {#if editing === 'new'}
      <AppEditor
        position={null}
        {status}
        {reordering}
        onsaved={saved}
        onmove={move}
        ondeleted={deleted}
        onstatus={refreshStatus}
      />
    {:else if current}
      <AppEditor
        app={current}
        onconflict={reload}
        {position}
        {status}
        {reordering}
        onsaved={saved}
        onmove={move}
        ondeleted={deleted}
        onstatus={refreshStatus}
      />
    {:else if apps === null}
      {#if loadError}
        <div class="notice danger load-error" role="alert">
          <span>Could not load the app: {loadError}</span>
          <Button size="sm" onclick={load}>Retry</Button>
        </div>
      {:else}
        <p class="muted">Loading the app…</p>
      {/if}
    {:else}
      <section class="empty-library" aria-label="App not found">
        <EmptyState icon="library" title="App not found">
          <p>It may have been deleted.</p>
          <div class="empty-actions">
            <Button href="/library">Back to Games</Button>
          </div>
        </EmptyState>
      </section>
    {/if}
  {/key}
{/if}

<style>
  /* A part of its own, further from the covers than their rows are from each other. */
  .origins {
    margin-block-start: var(--space-5);
  }
  .wide {
    display: contents;
  }
  @media (max-width: 600px) {
    .wide {
      display: none;
    }
  }
  .empty-library {
    border-radius: var(--radius-lg);
    background: var(--panel);
    box-shadow: var(--edge), var(--shadow);
  }
  .empty-actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: var(--space-2);
    margin-top: var(--space-1);
  }
  .loading {
    display: grid;
    gap: var(--space-6);
  }
  /* The covers' own grid, so nothing moves when the games arrive. */
  .covers {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 158px), 1fr));
    gap: var(--space-5) var(--space-4);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .covers li {
    display: grid;
    gap: var(--space-3);
  }
  .covers li > :global(:first-child) {
    aspect-ratio: 2 / 3;
    border-radius: var(--radius);
  }
  .load-error {
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
  }
</style>
