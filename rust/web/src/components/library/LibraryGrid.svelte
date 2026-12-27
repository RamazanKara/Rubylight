<script lang="ts">
  import { lower } from '../../lib/i18n';
  import { tick } from 'svelte';
  import { gameOverrides } from './game-overrides';
  import Badge from '../Badge.svelte';
  import Button from '../Button.svelte';
  import Icon from '../Icon.svelte';
  import SearchField from '../SearchField.svelte';
  import AppCover from './AppCover.svelte';
  import { api, type App, type SessionStatus } from '../../lib/api';
  import { confirm, failed, notify } from '../../lib/feedback.svelte';
  import { returnFocus } from '../../lib/design/focus';
  import { link } from '../../lib/router.svelte';
  import { closeApp, confirmClose, coverPath, coverStyle, isRunningApp, launchApp, runningName } from './app';
  import {
    AppSelection,
    availableFilters,
    counted,
    filterApps,
    lastPlayedApps,
    LAUNCHER_NAMES,
    launcherCounts,
    launcherOf,
    mostRecentUuid,
    type Launcher,
    type LibraryFilter,
    type LibrarySort,
  } from './selection.svelte';

  let {
    apps,
    status,
    reordering,
    onreorder,
    onstatus,
    onremoved,
  }: {
    apps: App[];
    status: SessionStatus | null;
    reordering: boolean;
    /** The whole list in its new order. */
    onreorder: (next: App[]) => void;
    /** An app was started or closed. */
    onstatus: () => void;
    /** Apps were removed: one whose game is not installed, or the selected ones. */
    onremoved?: () => void | Promise<void>;
  } = $props();

  const uid = $props.id();
  const VIEW_KEY = 'rubylight.library.view';
  function savedView(): 'grid' | 'list' {
    try {
      return localStorage.getItem(VIEW_KEY) === 'list' ? 'list' : 'grid';
    } catch {
      return 'grid';
    }
  }
  let view = $state<'grid' | 'list'>(savedView());
  function setView(next: 'grid' | 'list') {
    view = next;
    try {
      localStorage.setItem(VIEW_KEY, next);
    } catch {
      // Ignore storage errors in private browsing.
    }
  }
  let query = $state('');
  let filter = $state<LibraryFilter>('all');
  let sort = $state<LibrarySort>('order');
  /** `launch:uuid`, `remove:uuid`, `remove-selected` or `close` while a request is out. */
  let busy = $state('');
  /** Select mode: a card picks its app for Remove instead of opening it. */
  const selection = new AppSelection();
  const selecting = $derived(selection.selecting);

  // While a card is dragged the grid shows this order; dropping saves it.
  let dragging = $state<string | null>(null);
  let preview = $state.raw<App[] | null>(null);

  const running = $derived(runningName(status));
  const needle = $derived(query.trim().toLowerCase());
  const missingIds = $derived(apps.some((app) => !app.uuid));
  const recentApps = $derived(lastPlayedApps(apps, 4));
  const latestUuid = $derived(mostRecentUuid(apps));
  const filterOptions = $derived(availableFilters(apps));
  const activeFilterOption = $derived(filterOptions.find((option) => option.id === filter));
  const filterPhrase = $derived.by(() => {
    if (!activeFilterOption || filter === 'all') return '';
    if (filter === 'recent' || filter === 'not-installed' || filter === 'custom') {
      return lower(activeFilterOption.label);
    }
    return activeFilterOption.label;
  });
  const hasFilters = $derived(Boolean(needle) || filter !== 'all');
  const hasActiveView = $derived(hasFilters || sort !== 'order');
  const canReorder = $derived(
    !selecting && !reordering && filter === 'all' && sort === 'order' && !needle && !missingIds && apps.length > 1,
  );
  const chosen = $derived(selection.chosen(apps));
  const launchers = $derived(launcherCounts(apps));

  // Drop stale filter/sort states if the library changed under us (sync or removal).
  $effect(() => {
    if (filter !== 'all' && !filterOptions.some((option) => option.id === filter)) {
      filter = 'all';
    }
    if (sort === 'recent' && recentApps.length === 0) {
      sort = 'order';
    }
  });

  const shown = $derived(filterApps(preview ?? apps, { query, filter, sort }));

  // Only a state the grid is in; how to drag needs no sentence (a cover under the pointer says it
  // can be moved, and a game's page has Move earlier and Move later).
  const hint = $derived.by(() => {
    if (reordering) return 'Saving the library order…';
    if (missingIds && apps.length > 1 && !selecting) return 'The order is fixed until Rubylight restarts.';
    return '';
  });

  /** Where the keyboard goes on when the pressed button leaves with what it did. */
  let library = $state<HTMLElement>();
  const find = (selector: string) => library?.querySelector<HTMLElement>(selector);
  /** On a touch screen the field would only call up the keyboard over the games. */
  const afterClear = () =>
    matchMedia('(pointer: coarse)').matches ? find('.tools .button') : find('.search input');

  function clearFilters() {
    query = '';
    filter = 'all';
    sort = 'order';
  }

  async function launch(app: App) {
    busy = `launch:${app.uuid}`;
    await launchApp(app);
    busy = '';
    onstatus();
  }

  // The host marks an app `not-installed` when its launcher was read and the game is gone.
  const notInstalled = (app: App) => app['not-installed'] === true;

  /** The button pressed left with its game: the keyboard goes on at the game in its place. */
  async function focusCard(at: number) {
    await tick();
    if (document.activeElement !== document.body) return;
    const cards = document.querySelectorAll<HTMLElement>('.library .card');
    const card = cards[Math.max(0, Math.min(at, cards.length - 1))];
    (card?.querySelector<HTMLElement>('a, input') ?? document.querySelector('main'))?.focus({ preventScroll: true });
  }

  async function remove(app: App) {
    if (!app.uuid) return;
    const name = app.name || 'this game';
    const ok = await confirm({
      title: `Remove ${name}?`,
      message: 'It is not installed on this PC. If you install it again, bring it back with Restore removed games under Where your games come from.',
      confirm: 'Remove',
      danger: true,
    });
    if (!ok) return;
    const at = shown.indexOf(app);
    busy = `remove:${app.uuid}`;
    try {
      await api.apps.remove(app.uuid);
      await onremoved?.();
    } catch (error) {
      failed('Removing the game failed', error, 'danger');
    } finally {
      busy = '';
      void focusCard(at);
    }
  }

  async function removeSelected() {
    const list = chosen;
    if (list.length === 0) return;
    const what = list.length === 1 ? list[0]?.name || 'this game' : counted(list.length, 'game');
    const ok = await confirm({
      title: `Remove ${what}?`,
      message: `${list.length === 1 ? 'It leaves the library, and no sync adds it back' : 'They leave the library, and no sync adds them back'}. A removed game can be restored under Where your games come from.`,
      confirm: 'Remove',
      danger: true,
    });
    if (!ok) return;
    busy = 'remove-selected';
    try {
      const message = await selection.remove(apps, api.apps.removeMany);
      notify(message.text, message.tone);
    } catch (error) {
      failed('Removing the games failed', error, 'danger');
    } finally {
      busy = '';
      // Also after a failure: the host may have removed some before it gave up.
      await onremoved?.();
      void focusCard(0);
    }
  }

  async function close() {
    const launch = status?.launch;
    if (!(await confirmClose(running))) return;
    busy = 'close';
    await closeApp(launch);
    busy = '';
    onstatus();
  }

  function sortable(node: HTMLElement) {
    const uuidAt = (event: DragEvent) =>
      event.target instanceof Element ? event.target.closest<HTMLElement>('[data-uuid]')?.dataset.uuid : undefined;
    const finish = () => {
      dragging = null;
      preview = null;
    };
    const start = (event: DragEvent) => {
      const uuid = uuidAt(event);
      if (!canReorder || !uuid) {
        event.preventDefault();
        return;
      }
      dragging = uuid;
      preview = apps.slice();
      if (event.dataTransfer) {
        event.dataTransfer.effectAllowed = 'move';
        // Firefox starts no drag without data.
        event.dataTransfer.setData('text/plain', uuid);
      }
    };
    const over = (event: DragEvent) => {
      if (!dragging || !preview) return;
      event.preventDefault();
      if (event.dataTransfer) event.dataTransfer.dropEffect = 'move';
      const target = uuidAt(event);
      if (!target || target === dragging) return;
      const from = preview.findIndex((app) => app.uuid === dragging);
      const to = preview.findIndex((app) => app.uuid === target);
      if (from < 0 || to < 0) return;
      // The dragged card takes the slot under the pointer.
      const next = preview.slice();
      const [moved] = next.splice(from, 1);
      if (moved) next.splice(to, 0, moved);
      preview = next;
    };
    const drop = (event: DragEvent) => {
      if (!dragging || !preview) return;
      event.preventDefault();
      const next = preview;
      finish();
      if (next.some((app, index) => app !== apps[index])) onreorder(next);
    };
    node.addEventListener('dragstart', start);
    node.addEventListener('dragover', over);
    node.addEventListener('drop', drop);
    node.addEventListener('dragend', finish);
    return () => {
      node.removeEventListener('dragstart', start);
      node.removeEventListener('dragover', over);
      node.removeEventListener('drop', drop);
      node.removeEventListener('dragend', finish);
    };
  }
</script>

<div class="library" bind:this={library}>
  <div class="toolbar">
    <div class="search"><SearchField label="Search games by name" placeholder="Search by name" bind:value={query} /></div>
    <div class="filters">
      {#if filterOptions.length}
        <select class="select source-filter" aria-label="Filter games" bind:value={filter}>
          {#each filterOptions as option (option.id)}
            <option value={option.id}>{option.id === 'all' ? 'All games' : option.label} ({option.count})</option>
          {/each}
        </select>
      {/if}
      <div class="sort">
        <label for="{uid}-sort">Sort</label>
        <select id="{uid}-sort" class="select" bind:value={sort}>
          <option value="order">Library order</option>
          {#if recentApps.length > 0}<option value="recent">Recently played</option>{/if}
          <option value="name">Name</option>
        </select>
      </div>
    </div>
    {#if !selecting}
      <span class="tools" use:returnFocus={() => find('.selectbar .button')}>
        <div class="view-switch" role="group" aria-label="Library layout">
          <button
            type="button"
            class="view-btn"
            class:active={view === 'grid'}
            aria-pressed={view === 'grid'}
            aria-label="Cover grid"
            title="Cover grid"
            onclick={() => setView('grid')}
          >
            <Icon name="library" size={16} />
          </button>
          <button
            type="button"
            class="view-btn"
            class:active={view === 'list'}
            aria-pressed={view === 'list'}
            aria-label="Compact list"
            title="Compact list"
            onclick={() => setView('list')}
          >
            <Icon name="menu" size={16} />
          </button>
        </div>
        <Button size="sm" icon="check" disabled={busy !== '' || !apps.some((app) => app.uuid)} onclick={() => selection.start()}><span class="word">Select</span></Button>
      </span>
    {/if}
  </div>

  {#if selecting}
    <div class="selectbar" role="group" aria-label="Selected games" use:returnFocus={() => find('.tools .button')}>
      <span class="picked-count" role="status">{chosen.length} selected</span>
      <Button size="sm" variant="ghost" onclick={() => selection.add(shown)}>Select all</Button>
      <Button size="sm" variant="ghost" disabled={chosen.length === 0} onclick={() => selection.clear()}>Select none</Button>
      {#if launchers.length > 0}
        <label class="visually-hidden" for="{uid}-launcher">Select every game of a launcher</label>
        <select
          id="{uid}-launcher"
          class="select"
          value=""
          onchange={(event) => {
            selection.addLauncher(apps, event.currentTarget.value as Launcher);
            event.currentTarget.value = '';
          }}
        >
          <option value="">Select by launcher</option>
          {#each launchers as entry (entry.launcher)}
            <option value={entry.launcher}>{entry.name} ({entry.count})</option>
          {/each}
        </select>
      {/if}
      <span class="push">
        <Button
          size="sm"
          variant="danger"
          icon="trash"
          busy={busy === 'remove-selected'}
          disabled={chosen.length === 0 || busy !== ''}
          onclick={removeSelected}
        >Remove{chosen.length > 0 ? ` ${counted(chosen.length, 'game')}` : ''}</Button>
        <Button size="sm" disabled={busy === 'remove-selected'} onclick={() => selection.stop()}>Done</Button>
      </span>
    </div>
  {/if}

  <!-- The menu above counts the whole library, so this line is for a narrowed one only. It stays in the page: a live region. -->
  <div class="summary-row" class:quiet={!hasActiveView && !hint}>
    <p class="muted summary" role="status">
      {#if hasFilters}
        {#key shown.length}
          <span class="count">{shown.length} of {apps.length} {apps.length === 1 ? 'game' : 'games'}</span>
        {/key}
      {/if}
      {#if filterPhrase}<span>· {activeFilterOption?.label}</span>{/if}
      {#if hint}<span class="dot" aria-hidden="true">·</span> <span>{hint}</span>{/if}
    </p>
    {#if hasActiveView && !selecting && shown.length > 0}
      <button type="button" class="text-action clear-link" use:returnFocus={afterClear} onclick={clearFilters}>Clear filters</button>
    {/if}
  </div>

  {#if shown.length === 0}
    <div class="empty-match" use:returnFocus={afterClear}>
      <p class="none">
        {#if query.trim() && filterPhrase}
          No {filterPhrase} games match “{query.trim()}”.
        {:else if query.trim()}
          No games match “{query.trim()}”.
        {:else if filterPhrase}
          No {filterPhrase} games found.
        {:else}
          No matching games.
        {/if}
      </p>
      <Button size="sm" onclick={clearFilters}>Clear filters</Button>
    </div>
  {:else}
    <ul class="grid" class:covers-grid={view === 'grid'} aria-label="Games" {@attach sortable}>
      {#each shown as app (app.uuid ?? app)}
        {@const isRunning = isRunningApp(status, app)}
        {@const launcher = launcherOf(app)}
        {@const isLatest = app.uuid !== undefined && app.uuid === latestUuid}
        {#snippet title()}
          <span class="title">
            <span class="name">{app.name || 'Unnamed game'}</span>
            {#if !app.uuid}
              <span class="note">Editable after a restart</span>
            {:else if isRunning}
              {#if status?.paused}<Badge tone="warn">Paused</Badge>{:else}<Badge tone="live">Running</Badge>{/if}
            {:else if notInstalled(app)}
              <span class="note">Not installed</span>
            {:else if isLatest}
              <span class="note">Last played{#if launcher}{' · '}{LAUNCHER_NAMES[launcher]}{/if}</span>
            {:else if launcher}
              <span class="note">{LAUNCHER_NAMES[launcher]}</span>
            {/if}
          </span>
        {/snippet}
        <li
          class="card"
          class:dragging={dragging !== null && app.uuid === dragging}
          data-uuid={app.uuid}
          draggable={canReorder && !!app.uuid}
        >
          {#if selecting && app.uuid}
            {@const uuid = app.uuid}
            <label class="open pick" class:picked={selection.selected.has(uuid)}>
              <span class="art"><AppCover name={app.name} {uuid} path={coverPath(app)} style={coverStyle(app)} /></span>
              {@render title()}
              <input class="tick" type="checkbox" aria-label={app.name || 'Unnamed game'} checked={selection.selected.has(uuid)} onchange={() => selection.toggle(uuid)} />
            </label>
          {:else if app.uuid}
            <a class="open" href="/library/{encodeURIComponent(app.uuid)}" use:link draggable="false">
              <span class="art"><AppCover name={app.name} uuid={app.uuid} path={coverPath(app)} style={coverStyle(app)} /></span>
              {@render title()}
            </a>
            {@const overrides = gameOverrides(app)}
            <!-- Only a game with settings of its own says so; the rest use the default ones. -->
            {#if overrides.count}
              <a class="overrides" href="/library/{encodeURIComponent(app.uuid)}?edit=overrides" use:link draggable="false"
                aria-label="{overrides.label} · Edit stream overrides for {app.name}" title={overrides.label}>
                <Icon name="settings" size={15} /><span class="word">{overrides.label}</span>
              </a>
            {/if}
          {:else}
            <div class="open" title="Editable once Rubylight restarts.">
              <span class="art"><AppCover name={app.name} style={coverStyle(app)} /></span>
              {@render title()}
            </div>
          {/if}
          <div class="actions">
            {#if selecting}
              <!-- Select mode only picks apps; Launch and Close come back with Done. -->
            {:else if isRunning}
              <button type="button" class="fab stop" title="Quit game" aria-busy={busy === 'close'} disabled={busy === 'close'} onclick={close}>
                {#if busy === 'close'}<span class="spinner" aria-hidden="true"></span>{:else}<Icon name="stop" size={18} />{/if}
                <span class="visually-hidden">Quit {app.name}</span>
              </button>
            {:else if notInstalled(app)}
              <button
                type="button"
                class="fab reveal"
                class:busy={busy === `remove:${app.uuid}`}
                title="Remove"
                aria-busy={busy === `remove:${app.uuid}`}
                disabled={busy !== ''}
                onclick={() => remove(app)}
              >
                {#if busy === `remove:${app.uuid}`}<span class="spinner" aria-hidden="true"></span>{:else}<Icon name="trash" size={18} />{/if}
                <span class="visually-hidden">Remove {app.name}</span>
              </button>
            {:else if app.uuid}
              <button
                type="button"
                class="fab launch reveal"
                class:busy={busy === `launch:${app.uuid}`}
                title={running ? `Quit ${running} first` : 'Launch on PC'}
                aria-busy={busy === `launch:${app.uuid}`}
                disabled={running !== '' || busy !== ''}
                onclick={() => launch(app)}
              >
                {#if busy === `launch:${app.uuid}`}<span class="spinner" aria-hidden="true"></span>{:else}<Icon name="play" size={18} />{/if}
                <span class="visually-hidden">Launch {app.name} on PC</span>
              </button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .library {
    container-type: inline-size;
    min-width: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
  }
  .text-action {
    display: inline-flex;
    align-items: center;
    padding: 0 var(--space-1);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--ink-2);
    font-weight: var(--weight-semibold);
    text-decoration: underline;
    text-underline-offset: 3px;
    cursor: pointer;
  }
  .text-action:hover {
    color: var(--ink);
  }
  .toolbar {
    display: flex;
    gap: var(--space-2) var(--space-3);
    flex-wrap: wrap;
    align-items: center;
  }
  .search {
    flex: 1 1 240px;
    min-width: 0;
  }
  .sort {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .sort label {
    color: var(--muted);
  }
  .sort .select {
    width: auto;
  }
  .filters { display: contents; }
  .source-filter { flex: 0 1 12rem; }
  @container (max-width: 650px) {
    .toolbar { display: grid; grid-template-columns: minmax(0, 1fr); gap: var(--space-2); }
    .filters {
      display: grid;
      grid-auto-flow: column;
      grid-auto-columns: minmax(0, 1fr);
      gap: var(--space-2);
    }
    .filters:has(.source-filter) .sort label { position: absolute; clip-path: inset(50%); }
    .sort .select { width: 100%; }
    .select { white-space: nowrap; text-overflow: ellipsis; }
    /* Search and the page's tools share the first row; the check says Select without its word. */
    .toolbar { grid-template-columns: minmax(0, 1fr) auto; }
    .filters { grid-column: 1 / -1; grid-row: 2; }
    .tools .word { position: absolute; clip-path: inset(50%); }
  }
  @container (max-width: 300px) {
    .filters { grid-auto-flow: row; }
  }
  .selectbar {
    position: sticky;
    top: var(--space-2);
    z-index: var(--z-raised);
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-4);
    border-radius: var(--radius-lg);
    background: var(--panel-raised);
    box-shadow: var(--edge), var(--shadow-raised);
  }
  @media (max-width: 860px) {
    .selectbar { top: var(--bar-height); }
  }
  @media (max-height: 600px) {
    .selectbar { position: static; }
  }
  .selectbar .select {
    width: auto;
  }
  /* It stays on screen while games are picked, so a phone gets two rows of it and no more:
     the filter above and Select all pick a launcher's games there. */
  @container (max-width: 520px) {
    .selectbar { padding: var(--space-2) var(--space-3); }
    .selectbar .select { display: none; }
    .selectbar .push { width: 100%; }
    .selectbar .push > :global(.button:first-child) { flex: 1; }
  }
  .picked-count {
    font-weight: var(--weight-semibold);
    margin-inline-end: var(--space-2);
  }
  .push {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    margin-inline-start: auto;
  }
  .tools {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  /* Two shapes of one list: the choice is filled, like every other switch. */
  .view-switch {
    display: inline-flex;
    gap: 2px;
  }
  .view-btn {
    display: inline-grid;
    place-items: center;
    padding: 0;
    border: 1px solid transparent;
    border-radius: var(--radius);
    background: none;
    color: var(--muted);
    cursor: pointer;
  }
  .view-btn:hover:not(.active) {
    background: var(--sunken);
    color: var(--ink);
  }
  .view-btn.active {
    background: var(--control);
    color: var(--ink);
  }
  .summary-row {
    min-height: var(--control-height);
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
  }
  .summary-row.quiet {
    position: absolute;
    min-height: 0;
  }
  .summary {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--space-1-5);
  }
  .count {
    animation: console-fade var(--duration-fast) var(--ease-enter);
  }
  /* On a phone the hint gets its own line rather than a separator left hanging. */
  @media (max-width: 520px) {
    .summary {
      flex-direction: column;
    }
    .dot {
      display: none;
    }
  }
  .empty-match {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: var(--space-3);
  }
  .none {
    color: var(--ink-2);
  }
  /* The list: one surface, a row per game. */
  .grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    margin: 0;
    padding: 0;
    background: var(--panel);
    border-radius: var(--radius-lg);
    box-shadow: var(--edge), var(--shadow);
    list-style: none;
  }
  .card {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto var(--control-height);
    align-items: center;
    column-gap: var(--space-5);
    min-width: 0;
    padding: var(--space-2) var(--inset);
    transition: background-color var(--duration-fast) var(--ease-standard);
    animation: console-fade var(--duration-fast) var(--ease-enter);
  }
  .card + .card { border-top: 1px solid var(--line); }
  .card:first-child { border-radius: var(--radius-lg) var(--radius-lg) 0 0; }
  .card:last-child { border-end-start-radius: var(--radius-lg); border-end-end-radius: var(--radius-lg); }
  .card:is(:hover, :focus-within) {
    background: var(--sunken);
  }
  .overrides {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    min-height: var(--control-height);
    border-radius: var(--radius-sm);
    color: var(--ink-2);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    text-decoration: none;
  }
  .overrides:hover {
    color: var(--ink);
  }
  .overrides :global(svg) { flex: none; color: var(--muted); }
  .card[draggable='true'] {
    cursor: grab;
  }
  .dragging .art {
    opacity: 0.45;
    outline: 2px dashed var(--line-strong);
    outline-offset: 2px;
  }
  .open {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-width: 0;
    min-height: var(--control-height);
    border-radius: var(--radius);
    color: inherit;
    text-decoration: none;
  }
  .grid:not(.covers-grid) .open:focus-visible {
    outline-offset: -3px;
  }
  .art {
    flex: none;
    width: 44px;
  }
  .grid:not(.covers-grid) .art {
    border-radius: var(--radius-sm);
    --radius: var(--radius-sm);
  }
  .title {
    display: grid;
    justify-items: start;
    gap: 2px;
    min-width: 0;
  }
  .pick {
    grid-column: 1 / -1;
    cursor: pointer;
    padding-inline-end: var(--space-3);
  }
  .tick {
    flex: none;
    width: 22px;
    height: 22px;
    margin: 0;
    margin-inline-start: auto;
    cursor: pointer;
  }
  .name {
    font-weight: var(--weight-semibold);
    line-height: var(--leading-snug);
    overflow-wrap: anywhere;
  }
  .note {
    font-size: var(--text-xs);
    color: var(--muted);
  }
  /* The round button's icon, not its empty edge, ends with the row. */
  .actions { grid-column: 3; display: flex; margin-inline-end: calc(-1 * var(--space-3)); }
  .actions:empty { display: none; }
  @container (max-width: 610px) {
    .grid:not(.covers-grid) .card { column-gap: var(--space-2); }
    .grid:not(.covers-grid) .card:has(.overrides) {
      grid-template-columns: minmax(0, 1fr) var(--control-height);
      grid-template-rows: auto auto;
    }
    .grid:not(.covers-grid) .card:has(.overrides) .open { align-items: end; padding-inline-start: calc(44px + var(--space-3)); }
    .grid:not(.covers-grid) .card:has(.overrides) .art { position: absolute; inset-inline-start: var(--inset); top: 50%; transform: translateY(-50%); }
    .grid:not(.covers-grid) .overrides { grid-column: 1; margin-inline-start: calc(44px + var(--space-3)); margin-block: calc(-1 * var(--space-2)); justify-self: start; }
    .grid:not(.covers-grid) .card:has(.overrides) .actions { grid-column: 2; grid-row: 1 / span 2; }
  }
  /* The covers, on the page itself: the art is the tile, the words stand under it. */
  .grid.covers-grid {
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 158px), 1fr));
    gap: var(--space-5) var(--space-4);
    background: none;
    border-radius: 0;
    box-shadow: none;
  }
  .covers-grid .card {
    grid-template-columns: minmax(0, 1fr);
    align-content: start;
    align-items: start;
    padding: 0;
    border: 0;
    border-radius: 0;
    background: none;
  }
  .covers-grid .open {
    flex-direction: column;
    align-items: stretch;
    gap: calc(var(--space-2) + 2px);
  }
  .covers-grid .art {
    position: relative;
    width: 100%;
    border-radius: var(--radius);
    transition: translate var(--duration-settle) var(--ease-settle);
  }
  .covers-grid .name {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  /* A mark at the end of the name's line, so a game with settings of its own is no taller than the rest. */
  .covers-grid .overrides {
    position: absolute;
    inset-block-end: 0;
    inset-inline-end: calc(-1 * var(--space-2));
    justify-content: center;
    width: var(--control-height);
  }
  .covers-grid .overrides .word {
    position: absolute;
    clip-path: inset(50%);
  }
  .covers-grid .card:has(.overrides) .title {
    padding-inline-end: var(--space-6);
    min-height: var(--control-height);
  }
  /* A drawn cover's name stands above the button in its corner, never under it. */
  .covers-grid .card:has(.fab:not(.reveal)) .art :global(.blank:not(.editorial) .name) {
    inset-block-end: calc(var(--control-height) + var(--space-3));
  }
  @media (max-width: 860px), (any-pointer: coarse) {
    .covers-grid .card:has(.fab) .art :global(.blank:not(.editorial) .name) {
      inset-block-end: calc(var(--control-height) + var(--space-3));
    }
  }
  /* The buttons sit in the cover's corner and rise with it. */
  .covers-grid .actions {
    position: absolute;
    inset: 0 0 auto;
    z-index: var(--z-base);
    display: grid;
    place-items: end;
    aspect-ratio: 2 / 3;
    margin: 0;
    padding: var(--space-2);
    pointer-events: none;
    transition: translate var(--duration-settle) var(--ease-settle);
  }
  .covers-grid .actions:empty {
    display: none;
  }
  @media (prefers-reduced-motion: no-preference) {
    .covers-grid .card:is(:hover, :focus-within) :is(.art, .actions) {
      translate: 0 -3px;
    }
  }
  .covers-grid .pick {
    position: relative;
    padding-inline-end: 0;
  }
  .covers-grid .picked .art {
    box-shadow: var(--ring-selected);
  }
  .covers-grid .tick {
    position: absolute;
    top: var(--space-3);
    inset-inline-end: var(--space-3);
    z-index: var(--z-raised);
  }
  @container (max-width: 520px) {
    .grid.covers-grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: var(--space-5) var(--space-3);
    }
  }
  .fab {
    display: grid;
    place-items: center;
    width: var(--control-height);
    height: var(--control-height);
    padding: 0;
    border: 1px solid transparent;
    border-radius: 50%;
    background: none;
    color: var(--ink-2);
    pointer-events: auto;
    cursor: pointer;
    transition: opacity var(--duration-fast), background-color var(--duration-fast),
      color var(--duration-fast), scale var(--duration-settle) var(--ease-spring);
  }
  .fab:hover:not(:disabled) {
    background: var(--control);
    color: var(--ink);
  }
  .covers-grid .fab {
    background: var(--media-scrim);
    color: var(--media-ink);
  }
  .covers-grid .fab:hover:not(:disabled) {
    background: var(--media-panel-raised);
  }
  /* Solid play and stop shapes read better than outlines at this size. */
  .launch :global(path),
  .stop :global(path) {
    fill: currentColor;
  }
  .grid .fab.launch:hover:not(:disabled),
  .grid .fab.launch:focus-visible {
    background: var(--accent);
    color: var(--accent-ink);
  }
  .fab:disabled {
    cursor: not-allowed;
  }
  .fab.launch:disabled:not(.busy) :global(svg) { opacity: 0.5; }
  /* With a mouse, Launch shows when the card is pointed at or focused; on touch it
     always shows. Hidden, it takes no taps; a touch laptop (any coarse pointer)
     keeps it visible. */
  @media (hover: hover) and (pointer: fine) and (not (any-pointer: coarse)) {
    .reveal {
      opacity: 0;
      pointer-events: none;
    }
    .card:hover .reveal,
    .card:focus-within .reveal,
    .reveal.busy {
      opacity: 1;
      pointer-events: auto;
    }
    .card:hover .reveal:disabled:not(.busy) {
      opacity: 0.7;
    }
  }
  @media (max-width: 860px) {
    .reveal { opacity: 1; pointer-events: auto; }
  }
  .spinner {
    width: 16px;
    height: 16px;
    border: 2px solid currentColor;
    border-right-color: transparent;
    border-radius: var(--radius-pill);
    animation: spin var(--spin-duration) linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .spinner {
      animation: none;
      border-right-color: currentColor;
      opacity: 0.6;
    }
  }
</style>
