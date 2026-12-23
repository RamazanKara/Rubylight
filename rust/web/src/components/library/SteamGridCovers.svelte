<script lang="ts">
  /**
   * What SteamGridDB has for a name: the games it finds and one game's covers, more on request.
   * The PC asks with the saved key; without one a line says where to put it.
   */
  import { tick, untrack } from 'svelte';
  import Button from '../Button.svelte';
  import Field from '../Field.svelte';
  import CoverChoices from './CoverChoices.svelte';
  import { api, type CoverGame } from '../../lib/api';
  import { errorMessage as reason } from '../../lib/errors';
  import { settingLink } from '../../lib/quick-switch';
  import { link } from '../../lib/router.svelte';
  import { steamGridCovers, type CoverCandidate } from './covers';

  let {
    query,
    asked,
    steam,
    storing,
    onchoose,
  }: {
    /** The name to look for. */
    query: string;
    /** Changes when somebody asks again for the same name. */
    asked: number;
    /** The app's Steam game, while the name is still the app's own. */
    steam?: number;
    storing: string;
    onchoose: (cover: CoverCandidate) => void;
  } = $props();

  const uid = $props.id();
  /** Null until the first answer. */
  let key = $state<boolean | null>(null);
  let games = $state<CoverGame[]>([]);
  let game = $state<number | null>(null);
  let covers = $state<CoverCandidate[]>([]);
  let more = $state(false);
  let page = 0;
  let searchedFor = $state('');
  let busy = $state<'' | 'search' | 'more'>('');
  let error = $state('');
  let section = $state<HTMLElement>();
  /** Only the newest question's answer is shown. */
  let latest = 0;

  $effect(() => {
    void asked;
    // Renaming the app meanwhile takes its Steam number away and must not search again.
    void search(query, untrack(() => steam));
    return () => void latest++;
  });

  async function search(name: string, appid?: number) {
    if (!name) {
      latest++;
      [games, covers, game, more, busy, error] = [[], [], null, false, '', ''];
      return;
    }
    await ask('search', () => api.apps.steamGridCovers({ name, steam: appid }), (found) => {
      key = found.key;
      games = found.games;
      searchedFor = name;
    });
  }
  function choose(id: number) {
    game = id;
    return ask('search', () => api.apps.steamGridCovers({ game: id }));
  }
  async function showMore() {
    const before = covers.length;
    await ask('more', () => api.apps.steamGridCovers({ game: game ?? 0, page: page + 1 }));
    // The button was off while it loaded and lost the keyboard's place: go on at the first new cover.
    await tick();
    if (document.activeElement === document.body) section?.querySelectorAll('button')[before]?.focus();
  }

  async function ask(
    kind: 'search' | 'more',
    request: () => ReturnType<typeof api.apps.steamGridCovers>,
    first?: (found: Awaited<ReturnType<typeof api.apps.steamGridCovers>>) => void,
  ) {
    const ticket = ++latest;
    busy = kind;
    error = '';
    try {
      const found = await request();
      if (ticket !== latest) return;
      first?.(found);
      const next = steamGridCovers(found.covers);
      page = kind === 'more' ? page + 1 : 0;
      // The service may have moved a cover to the next page meanwhile.
      covers = kind === 'more' ? [...covers, ...next.filter((cover) => !covers.some((old) => old.key === cover.key))] : next;
      game = found.game;
      more = found.more;
    } catch (failure) {
      if (ticket !== latest) return;
      if (kind === 'search') [covers, more] = [[], false];
      // Another name's games have nothing to do with this one.
      if (first) [games, game] = [[], null];
      error = reason(failure);
    } finally {
      if (ticket === latest) busy = '';
    }
  }
</script>

{#if key === false}
  <p class="muted note">
    With your own SteamGridDB key you choose from many covers per game. <a href={settingLink('steamgriddb_api_key')} use:link>Add the key</a>
  </p>
{:else}
  <section class="service" aria-label="SteamGridDB" bind:this={section}>
    <p class="muted note">Covers from SteamGridDB, made by its community.</p>
    {#if games.length > 1}
      <Field label="Game" id="{uid}-game">
        <select
          id="{uid}-game"
          class="select"
          value={game}
          disabled={storing !== ''}
          onchange={(event) => void choose(Number(event.currentTarget.value))}
        >
          {#each games as found (found.id)}
            <option value={found.id}>{found.year ? `${found.name} (${found.year})` : found.name}</option>
          {/each}
        </select>
      </Field>
    {/if}
    <div aria-live="polite">
      {#if busy === 'search'}
        <p class="muted state">Searching…</p>
      {:else if error}
        <p class="notice danger">{error}</p>
      {:else if searchedFor && games.length === 0 && covers.length === 0}
        <p class="muted state">No game found for “{searchedFor}”.</p>
      {:else if searchedFor && covers.length === 0}
        <p class="muted state">No covers for this game.</p>
      {:else if covers.length > 0}
        <!-- Says to a screen reader that they are there. -->
        <p class="visually-hidden">Covers from SteamGridDB</p>
      {/if}
    </div>
    {#if covers.length > 0 && busy !== 'search'}
      <CoverChoices {covers} label="Covers from SteamGridDB" {storing} {onchoose} />
      {#if more}
        <Button size="sm" busy={busy === 'more'} disabled={storing !== ''} onclick={() => void showMore()}>Show more covers</Button>
      {/if}
    {/if}
  </section>
{/if}

<style>
  .service {
    display: grid;
    gap: var(--space-3);
    min-width: 0;
  }
  .service > :global(.button) {
    justify-self: start;
  }
  .note {
    font-size: var(--text-xs);
    line-height: 1.45;
  }
  .state {
    font-size: var(--text-sm);
  }
</style>
