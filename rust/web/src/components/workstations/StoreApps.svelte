<script lang="ts">
  import FailureText from '../FailureText.svelte';
  import { api } from '../../lib/api';
  import { errorMessage } from '../../lib/errors';
  import Button from '../Button.svelte';
  import Icon from '../Icon.svelte';
  import { STORE_APP_REASONS, executableKey, type StoreAppReason, type WorkstationStoreApp } from '../../lib/workstations';

  let {
    id,
    approved,
    full,
    initial = null,
    onadd,
  }: {
    id: string;
    /** The approved programs, as `executableKey` names them. */
    approved: ReadonlySet<string>;
    /** No further application can be added now. */
    full: boolean;
    /** The list, where it is known already. */
    initial?: WorkstationStoreApp[] | null;
    onadd: (app: { name: string; path: string }) => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let apps = $state.raw(initial);
  let loading = $state(false);
  let error = $state('');
  let search = $state('');

  const wanted = $derived(search.trim().toLowerCase());
  const shown = $derived((apps ?? []).filter((app) => app.name.toLowerCase().includes(wanted)));
  const usable = $derived(shown.filter((app) => app.path));
  /** The others under their reason, which is said once for all of them. */
  const unusable = $derived(
    (Object.keys(STORE_APP_REASONS) as StoreAppReason[])
      .map((reason) => ({ reason, apps: shown.filter((app) => app.unsupported === reason) }))
      .filter((group) => group.apps.length > 0),
  );

  async function load() {
    loading = true;
    error = '';
    try {
      apps = await api.workstations.storeApps();
    } catch (cause) {
      error = errorMessage(cause);
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    if (initial === null) void load();
  });
</script>

{#snippet picture(app: WorkstationStoreApp)}
  <span class="picture" aria-hidden="true">
    {#if app.icon}<img src={app.icon} alt="" />{:else}<Icon name="library" size={16} />{/if}
  </span>
{/snippet}

<div {id} class="store">
  <div class="head">
    <strong>Apps from the Microsoft Store</strong>
    <Button size="sm" variant="ghost" icon="refresh" busy={loading} onclick={() => void load()}>Refresh list</Button>
  </div>
  {#if error}
    <div class="problem" role="alert"><FailureText title="Could not load the apps." detail={error} /></div>
  {:else if apps === null}
    <p class="note">Loading the apps on this PC…</p>
  {:else if apps.length === 0}
    <p class="note">Windows lists no apps from the Microsoft Store.</p>
  {:else}
    <input class="input" type="search" aria-label="Search the apps" placeholder="Search" bind:value={search} />
    <div class="list">
      {#if shown.length === 0}
        <p class="note">No app has this name.</p>
      {/if}
      {#if usable.length > 0}
        <ul>
          {#each usable as app (app.path)}
            {@const added = approved.has(executableKey(app.path ?? ''))}
            <li class="app">
              {@render picture(app)}
              <span class="name">{app.name}</span>
              <Button
                size="sm"
                icon={added ? 'check' : 'plus'}
                disabled={full || added}
                onclick={() => onadd({ name: app.name, path: app.path ?? '' })}
              >
                {added ? 'Added' : 'Add'}<span class="visually-hidden">&nbsp;{app.name}</span>
              </Button>
            </li>
          {/each}
        </ul>
      {/if}
      {#each unusable as group (group.reason)}
        <section class="group">
          <h4>Can’t open on the second desktop</h4>
          <p class="note">{STORE_APP_REASONS[group.reason]}</p>
          <ul class="names">
            {#each group.apps as app, index (index)}
              <li>{@render picture(app)}<span class="name">{app.name}</span></li>
            {/each}
          </ul>
        </section>
      {/each}
    </div>
  {/if}
</div>

<style>
  .store {
    display: grid;
    gap: var(--space-2);
    width: 100%;
    padding: var(--space-3) var(--space-4);
    border-radius: var(--radius);
    background: var(--sunken);
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    font-size: var(--text-sm);
  }
  .list {
    display: grid;
    gap: var(--space-4);
    max-height: 360px;
    overflow-y: auto;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .app {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding-block: var(--space-2);
  }
  .app + .app {
    border-top: 1px solid var(--line);
  }
  .app .name {
    flex: 1 1 auto;
    font-weight: var(--weight-medium);
  }
  .name {
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: var(--text-sm);
  }
  .picture {
    display: grid;
    flex: none;
    place-items: center;
    width: 32px;
    height: 32px;
    color: var(--muted);
  }
  .picture img {
    max-width: 100%;
    max-height: 100%;
  }
  .group {
    display: grid;
    gap: var(--space-1);
    padding-top: var(--space-3);
    border-top: 1px solid var(--line);
  }
  .group:first-child {
    padding-top: 0;
    border-top: 0;
  }
  h4 {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }
  .names {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-4);
    padding-top: var(--space-1);
  }
  .names li {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    color: var(--muted);
  }
  .note {
    max-width: 70ch;
    font-size: var(--text-sm);
    line-height: var(--leading-snug);
    color: var(--muted);
  }
  .problem {
    font-size: var(--text-sm);
    color: var(--danger);
  }
</style>
