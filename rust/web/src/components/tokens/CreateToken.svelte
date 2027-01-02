<script lang="ts">
  import { macHost } from '../../lib/platform';
  import { onMount, tick } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import Button from '../Button.svelte';
  import EmptyState from '../EmptyState.svelte';
  import Icon from '../Icon.svelte';
  import LoadState from '../LoadState.svelte';
  import Panel from '../Panel.svelte';
  import SearchField from '../SearchField.svelte';
  import { api, type TokenScope } from '../../lib/api';
  import { confirm, failed, notify } from '../../lib/feedback.svelte';
  import { displayPath, methodWord, scopeGroup, scopeLabel, scopeRisk, SESSION_ONLY_SCOPES } from './scopes';
  import { copyText } from '../../lib/clipboard';

  /** Routes with nothing behind them on a Mac. */
  const NOT_ON_MAC = /^\/api\/(playnite|playcaddy|rtss|lossless_scaling|radeon|usb|updates)\b/;

  let { oncreated }: { oncreated: () => Promise<void> } = $props();

  let routes = $state<TokenScope[] | null>(null);
  /** Paths a token may never use; the host reports them, so an older host falls back to the known three. */
  let sessionOnly = $state<readonly string[]>([]);
  let loadError = $state('');
  let query = $state('');
  let busy = $state(false);
  let secret = $state<string | null>(null);
  /** The issued-token box, focused and scrolled to as soon as the token exists. */
  let secretBox = $state<HTMLElement>();
  let searchBox = $state<HTMLElement>();
  const chosen = new SvelteSet<string>();

  const key = (method: string, path: string) => `${method} ${path}`;

  const shown = $derived.by(() => {
    const needle = query.trim().toLowerCase();
    if (!routes || !needle) return routes ?? [];
    return routes.filter((route) =>
      `${route.methods.join(' ')} ${route.path} ${displayPath(route.path)} ${scopeLabel(route.path)} ${scopeGroup(route.path)}`.toLowerCase().includes(needle),
    );
  });
  /** The shown paths under plain-language group headings, in host order. */
  const grouped = $derived.by(() => {
    const groups: { name: string; routes: TokenScope[] }[] = [];
    for (const route of shown) {
      const name = scopeGroup(route.path);
      const group = groups.find((item) => item.name === name);
      if (group) group.routes.push(route);
      else groups.push({ name, routes: [route] });
    }
    return groups;
  });
  const sessionOnlyPath = (path: string) => sessionOnly.includes(path);

  const scopes = $derived(
    (routes ?? [])
      .filter((route) => !sessionOnlyPath(route.path))
      .map((route) => ({ path: route.path, methods: route.methods.filter((method) => chosen.has(key(method, route.path))) }))
      .filter((scope) => scope.methods.length > 0),
  );
  /** Shown permissions and how many of them are already chosen, for "Select all shown"; session-only ones are not selectable. */
  const shownKeys = $derived(
    shown.filter((route) => !sessionOnlyPath(route.path)).flatMap((route) => route.methods.map((method) => key(method, route.path))),
  );
  const shownChosen = $derived(shownKeys.filter((name) => chosen.has(name)).length);
  const dangerCount = $derived(
    scopes.reduce(
      (count, scope) => count + scope.methods.filter((method) => scopeRisk(scope.path, method) === 'danger').length,
      0,
    ),
  );

  /** View and Change say themselves what they allow; only what can break something carries a word. */
  const fullControl = (route: TokenScope) => route.methods.some((method) => scopeRisk(route.path, method) === 'danger');
  const chosenIn = (group: { routes: TokenScope[] }) =>
    group.routes.reduce((sum, route) => sum + route.methods.filter((method) => chosen.has(key(method, route.path))).length, 0);
  /** A handful of paths lie open; a long list opens a group at a time, or all of them for a search. */
  const FEW = 24;
  const allOpen = $derived((routes?.length ?? 0) <= FEW || query.trim() !== '');
  let groupList = $state<HTMLElement>();
  // A group closed by hand must not hide what the next search finds in it.
  $effect(() => {
    if (query.trim()) groupList?.querySelectorAll('details').forEach((group) => (group.open = true));
  });

  async function loadRoutes() {
    try {
      const reply = await api.tokens.routes();
      routes = macHost ? reply.routes.filter((route) => !NOT_ON_MAC.test(route.path)) : reply.routes;
      sessionOnly = reply.session_only ?? SESSION_ONLY_SCOPES;
      loadError = '';
    } catch (error) {
      loadError = error instanceof Error ? error.message : String(error);
    }
  }

  onMount(loadRoutes);

  function toggle(method: string, path: string, on: boolean) {
    if (on && sessionOnlyPath(path)) return;
    if (on) chosen.add(key(method, path));
    else chosen.delete(key(method, path));
  }

  /** Select all permissions of the paths the search currently shows — never ones hidden by it. */
  function selectShown() {
    for (const route of shown) {
      if (sessionOnlyPath(route.path)) continue;
      for (const method of route.methods) chosen.add(key(method, route.path));
    }
  }

  /** The button goes with the last permission; the focus moves to the search instead of nowhere. */
  function clearSelection() {
    chosen.clear();
    searchBox?.querySelector('input')?.focus();
  }

  async function create() {
    if (!scopes.length || busy) return;
    if (dangerCount > 0) {
      const ok = await confirm({
        title: 'Create a full-control token?',
        message: `This token includes ${dangerCount} ${dangerCount === 1 ? 'permission' : 'permissions'} that can quit or restart Rubylight, change settings, or remove devices and games. Anyone holding the token can do those things without your password. Create it anyway?`,
        confirm: 'Create token anyway',
        danger: true,
      });
      if (!ok) return;
    }
    busy = true;
    try {
      secret = (await api.tokens.create(scopes)).token;
      chosen.clear();
      query = '';
      await oncreated();
      await tick();
      secretBox?.scrollIntoView({ block: 'center' });
      secretBox?.focus({ preventScroll: true });
    } catch (error) {
      failed('Creating the token failed', error, 'danger');
    } finally {
      busy = false;
    }
  }

  async function copy() {
    if (!secret) return;
    try {
      await copyText(secret);
      notify('Token copied.', 'ok');
    } catch (error) {
      failed('Copying failed; select the token and copy it by hand', error);
    }
  }
</script>

<Panel title="Create a token" description="Pick only what the script needs. It can do nothing else." flush>
  {#if secret}
    <div class="issued" bind:this={secretBox} tabindex="-1" role="group" aria-label="New token">
      <p class="notice warn" role="status">
        <Icon name="alert" />
        <span>Copy this token now. It is not shown again. If you lose it, revoke it and create another.</span>
      </p>
      <div class="secret">
        <code class="mono" aria-label="New token">{secret}</code>
        <Button variant="primary" icon="copy" onclick={copy}>Copy</Button>
        <Button onclick={() => (secret = null)}>Done</Button>
      </div>
      <p class="muted">The script sends it with each request: <code>Authorization: Bearer &lt;token&gt;</code></p>
    </div>
  {:else if routes && routes.length === 0}
    <EmptyState icon="key" title="No API paths to grant">
      <p>This host offers no API paths for tokens. Update Rubylight, then come back to create one.</p>
    </EmptyState>
  {:else if routes}
    <div class="toolbar">
      <div class="search" bind:this={searchBox}><SearchField label="Search what a token can do" placeholder="Search permissions" bind:value={query} /></div>
      <Button size="sm" disabled={busy || shownKeys.length === 0 || shownChosen === shownKeys.length} onclick={selectShown}>
        {query.trim() ? 'Select all shown' : 'Select all'}
      </Button>
    </div>
    <div bind:this={groupList}>
    {#each grouped as group (group.name)}
      {@const picked = chosenIn(group)}
      <details class="group" open={allOpen}>
        <summary>
          <h3>{group.name}</h3>
          <span class="muted">{picked ? `${picked} chosen` : group.routes.length}</span>
        </summary>
        <ul class="routes" aria-label={group.name}>
          {#each group.routes as route (route.path)}
            {@const sessionOnlyRow = sessionOnlyPath(route.path)}
            <li>
              <span class="path">
                <span class="path-label">{scopeLabel(route.path)}{#if !sessionOnlyRow && fullControl(route)}{' '}<span class="risk">Full control</span>{/if}</span>
                <span class="mono path-raw">{displayPath(route.path)}</span>
              </span>
              {#if sessionOnlyRow}
                <span class="muted">Console sign-in only</span>
              {:else}
                <span class="methods">
                  {#each route.methods as method (method)}
                    <label class="method">
                      <input
                        type="checkbox"
                        aria-label="{method} {displayPath(route.path)}"
                        checked={chosen.has(key(method, route.path))}
                        disabled={busy}
                        onchange={(event) => toggle(method, route.path, event.currentTarget.checked)}
                      />
                      <span title={method}>{methodWord(method)}{#if route.methods.some((other) => other !== method && methodWord(other) === methodWord(method))}{' '}<span class="mono muted">{method}</span>{/if}</span>
                    </label>
                  {/each}
                </span>
              {/if}
            </li>
          {/each}
        </ul>
      </details>
    {:else}
      <p class="none muted">No API paths match “{query.trim()}”. Search looks at names, groups, paths and methods.</p>
    {/each}
    </div>
    <div class="bar">
      <span class="count" class:muted={!chosen.size}>
        {#if chosen.size}
          {chosen.size} {chosen.size === 1 ? 'permission' : 'permissions'} on {scopes.length}
          {scopes.length === 1 ? 'path' : 'paths'}{#if dangerCount}<span class="risk">, {dangerCount} full-control</span>{/if}
        {:else}
          No permissions selected
        {/if}
      </span>
      <div class="row">
        {#if chosen.size}<Button variant="ghost" disabled={busy} onclick={clearSelection}>Clear selection</Button>{/if}
        <!-- The ruby fill arrives with the first permission: a faded one reads as broken. -->
        <Button variant={scopes.length ? 'primary' : 'secondary'} icon="key" {busy} disabled={!scopes.length} onclick={create}>Create token</Button>
      </div>
    </div>
  {:else}
    <div class="loading"><LoadState error={loadError} what="the API paths" onretry={loadRoutes} /></div>
  {/if}
</Panel>

<style>
  .issued,
  .loading {
    display: grid;
    gap: var(--space-4);
    padding: var(--inset);
    font-size: var(--text-sm);
  }
  .issued {
    border-radius: var(--radius-lg);
  }
  .issued:focus-visible {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: 2px;
  }
  .secret {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  .secret code {
    flex: 1 1 260px;
    min-width: 0;
    padding: var(--space-3) var(--space-4);
    border-radius: var(--radius);
    background: var(--sunken);
    overflow-wrap: anywhere;
    user-select: all;
  }
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
    padding: var(--space-4) var(--inset);
  }
  .search {
    flex: 1 1 240px;
    min-width: 0;
  }
  .group {
    border-top: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  summary {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding-inline: var(--inset);
    min-height: 52px;
  }
  summary:hover {
    background: var(--sunken);
  }
  summary:focus-visible {
    outline-offset: -3px;
  }
  h3 {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    letter-spacing: normal;
  }
  .routes {
    margin: 0;
    padding: 0 var(--inset) var(--space-3);
    list-style: none;
  }
  .routes li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0 var(--space-4);
    min-height: 52px;
    padding-block: var(--space-1);
  }
  .path {
    display: grid;
    flex: 1 1 240px;
    gap: 1px;
    min-width: 0;
    line-height: var(--leading-snug);
  }
  .path-label {
    font-weight: var(--weight-medium);
    overflow-wrap: anywhere;
  }
  .path-raw {
    color: var(--muted);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .risk {
    color: var(--danger);
    font-weight: var(--weight-medium);
  }
  .path-label .risk {
    margin-inline-start: var(--space-1);
    font-size: var(--text-xs);
  }
  .methods {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--space-5);
  }
  .method {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--control-height);
    cursor: pointer;
  }
  .none {
    padding: var(--space-3) var(--inset);
    font-size: var(--text-sm);
  }
  /* The count and the button stay in reach while a long list scrolls. */
  .bar {
    position: sticky;
    bottom: var(--dock-space, 0px);
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2) var(--space-4);
    padding: var(--space-3) var(--inset);
    border-top: 1px solid var(--line);
    border-radius: 0 0 var(--radius-lg) var(--radius-lg);
    background: var(--panel);
  }
  .count {
    font-size: var(--text-sm);
  }
  /* The bar covers the lower edge of its surface, so it draws that edge itself. */
  @media (forced-colors: active) {
    .bar {
      border: 1px solid CanvasText;
    }
  }
</style>
