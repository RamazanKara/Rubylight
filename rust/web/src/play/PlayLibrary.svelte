<script lang="ts">
  // The games as covers a couch can read. The title over them is the one the focus is on. Buttons
  // stay in the order of `apps`, so arrows, a remote and a pad all follow the same grid. A library
  // that does not fit the screen gets a search field.
  import Cover from '../components/library/Cover.svelte';
  import Icon from '../components/Icon.svelte';
  import type { AppEntry } from '../lib/webrtc/client';
  import { matching, SEARCH_FROM } from './play-library';

  let {
    apps,
    covers,
    loading,
    locked = '',
    onstart,
    oncovers,
  }: {
    apps: readonly AppEntry[];
    /** Covers loaded so far, by app id, as `data:` URLs. */
    covers: Readonly<Record<string, string>>;
    loading: boolean;
    /** Why this device may start no game; empty when it may. */
    locked?: string;
    oncovers: (tiles: AppEntry[]) => void;
    onstart: (app: AppEntry, gesture?: boolean) => void;
  } = $props();

  /** The tile with the focus or under the pointer; the first game until one has it. */
  let focusedId = $state('');
  let query = $state('');
  const searchable = $derived(apps.length >= SEARCH_FROM);
  const shown = $derived(searchable ? matching(apps, query) : apps);
  const focused = $derived(shown.find((app) => app.id === focusedId) ?? shown[0]);

  // One observer for the grid. A search or a scroll withdraws requests for tiles no longer near it.
  let grid: HTMLUListElement;
  let nearby = $state.raw<AppEntry[]>([]);
  $effect(() => {
    const tiles = shown;
    if (typeof IntersectionObserver === 'undefined') {
      nearby = tiles.slice(0, 24);
      return;
    }
    const visible = new Set<Element>();
    let active = true;
    const observer = new IntersectionObserver(entries => {
      if (!active) return;
      for (const entry of entries) {
        if (entry.isIntersecting) visible.add(entry.target);
        else visible.delete(entry.target);
      }
      nearby = [...visible].map(node => tiles[Number(node.getAttribute('data-index'))]!);
    }, { rootMargin: '600px 0px' });
    for (const tile of grid.children) observer.observe(tile);
    return () => {
      active = false;
      observer.disconnect();
      nearby = [];
    };
  });
  $effect(() => oncovers(focused ? [focused, ...nearby] : nearby));

  function keydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || event.isComposing || !query) return;
    event.preventDefault();
    event.stopPropagation();
    query = '';
  }
</script>

<section class="library" aria-label="Games">
  <header class="now">
    {#if loading}
      <p class="state" role="status">Loading games…</p>
    {:else if !focused && apps.length}
      <h1>No match</h1>
      <p class="state" role="status">No game on this PC has “{query.trim()}” in its name.</p>
    {:else if !focused}
      <h1>No games yet</h1>
      <p class="state">Add them in the Rubylight console on your PC.</p>
    {:else}
      {#if locked}
        <p class="locked" role="status">{locked}</p>
      {:else}
        <p class="state" class:running={focused.running}>
          {#if focused.running}<span class="dot" aria-hidden="true"></span>Running on the PC{:else}Ready to play{/if}
        </p>
      {/if}
      <h1>{focused.title}</h1>
    {/if}
  </header>
  {#if searchable}
    <div class="search">
      <Icon name="search" />
      <input type="search" data-nav aria-label="Search games" placeholder="Search games" autocomplete="off" spellcheck="false" bind:value={query} onkeydown={keydown} />
    </div>
  {/if}
  <ul class="grid" bind:this={grid}>
    {#each shown as app, index (app.id)}
      <li data-index={index}>
        <button
          class="tile"
          data-nav
          aria-disabled={locked ? 'true' : undefined}
          aria-label={app.running ? `${app.title}, running` : app.title}
          onclick={(event) => !locked && onstart(app, event.isTrusted)}
          onfocus={() => (focusedId = app.id)}
          onpointerenter={() => (focusedId = app.id)}
        >
          <span class="art"><Cover name={app.title} src={covers[app.id] ?? ''} /></span>
          <span class="title" aria-hidden="true">{app.title}</span>
          {#if app.running}<span class="state running" aria-hidden="true"><span class="dot"></span>Running</span>{/if}
        </button>
      </li>
    {/each}
  </ul>
</section>

<style>
  .library {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 1.4em;
    min-width: 0;
  }
  .now {
    display: grid;
    align-content: end;
    gap: 0.2em;
    min-height: 4em;
  }
  .search {
    position: relative;
    max-width: 24em;
    color: var(--media-idle);
  }
  .search > :global(svg) {
    position: absolute;
    inset-inline-start: 0.8em;
    top: 50%;
    transform: translateY(-50%);
    pointer-events: none;
  }
  .search input {
    box-sizing: border-box;
    width: 100%;
    min-height: max(44px, 2.4em);
    margin: 0;
    padding: 0.3em 0.9em;
    padding-inline-start: 2.6em;
    border: 0;
    border-radius: var(--radius);
    background: var(--media-control);
    color: var(--media-ink);
    font: inherit;
    /* iOS zooms the page into a field smaller than 16 px. */
    font-size: max(16px, 0.85em);
  }
  .search input::placeholder {
    opacity: 1;
    color: var(--media-idle);
  }
  .search input:focus {
    outline: 3px solid var(--media-focus);
    outline-offset: 3px;
  }
  h1 {
    margin: 0;
    overflow: hidden;
    padding-block-end: 0.06em;
    font-size: 2.8em;
    letter-spacing: var(--tracking-display);
    line-height: var(--leading-tight);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .state {
    display: flex;
    align-items: center;
    gap: 0.5em;
    margin: 0;
    color: var(--media-idle);
    font-size: 0.8em;
    font-weight: var(--weight-semibold);
  }
  .locked {
    max-width: 40em;
    margin: 0;
    color: var(--media-ink-2);
    font-size: 0.85em;
    line-height: var(--leading-snug);
  }
  .tile[aria-disabled='true'] {
    cursor: default;
  }
  .running {
    color: var(--media-ok);
  }
  .dot {
    flex: none;
    width: 0.55em;
    height: 0.55em;
    border-radius: 50%;
    background: var(--media-ok);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 8.2em), 1fr));
    gap: 1.4em 1.1em;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .tile {
    display: grid;
    align-content: start;
    gap: 0.55em;
    width: 100%;
    height: 100%;
    padding: 0;
    border: 0;
    background: none;
    color: var(--media-ink-2);
    font: inherit;
    text-align: start;
    cursor: pointer;
  }
  .art {
    display: block;
    border-radius: var(--radius);
    transition: transform var(--duration-fast) var(--ease-standard);
  }
  .title {
    display: -webkit-box;
    overflow: hidden;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    font-size: 0.85em;
    font-weight: var(--weight-semibold);
    line-height: var(--leading-snug);
    overflow-wrap: anywhere;
  }
  .tile .state {
    margin-top: -0.35em;
    font-size: 0.7em;
  }
  .tile:hover,
  .tile:focus {
    color: var(--media-ink);
  }
  .tile:focus {
    outline: none;
  }
  .tile:focus .art {
    outline: 4px solid var(--media-focus);
    outline-offset: 4px;
  }
  @media (prefers-reduced-motion: no-preference) {
    .tile:focus .art {
      transform: scale(1.03);
    }
  }
  @media (max-width: 600px) {
    h1 {
      font-size: 1.7em;
    }
    .grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: 1.3em 0.8em;
    }
  }
</style>
