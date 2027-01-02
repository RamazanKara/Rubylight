<script lang="ts">
  import FailureText from './components/FailureText.svelte';
  import { onMount, tick, untrack, type Component } from 'svelte';
  import Icon from './components/Icon.svelte';
  import Button from './components/Button.svelte';
  import AuthLayout from './components/AuthLayout.svelte';
  import BrandMark from './components/BrandMark.svelte';
  import CopyButton from './components/CopyButton.svelte';
  import ConfirmHost from './components/ConfirmHost.svelte';
  import Toaster from './components/Toaster.svelte';
  import AssistantBanner from './components/AssistantBanner.svelte';
  import PairingBanner from './components/PairingBanner.svelte';
  import GuestJoinBanner from './components/GuestJoinBanner.svelte';
  import QuickSwitcher from './components/QuickSwitcher.svelte';
  import RestartDelay from './components/maintenance/RestartDelay.svelte';
  import LiveBadge from './components/shell/LiveBadge.svelte';
  import ThemeSwitch from './components/shell/ThemeSwitch.svelte';
  import { api, setSignedOutHandler } from './lib/api';
  import { returnFocus } from './lib/design/focus';
  import { failed } from './lib/feedback.svelte';
  import { poll } from './lib/format';
  import { savesData, whenIdle } from './lib/idle';
  import { advanced, isCurrent, primary, type NavItem } from './lib/navigation';
  import { link, match, mayLeave, route } from './lib/router.svelte';
  import { checkSession, heartbeat, session, signedOut } from './lib/session.svelte';
  import { liveBadge } from './lib/shell';
  import { applyTheme, storedTheme, type Theme } from './lib/theme';
  // Pages load as their own chunks, so the shell (and the first paint of Home) does not carry
  // every page's code: the page an address needs at once, the others while the browser is idle.
  // The loaders below key by page name; `pageName` picks the key for the current address.
  type PageModule = { default: Component<any> };
  const loaders: Record<string, () => Promise<PageModule>> = {
    Overview: () => import('./pages/Overview.svelte'),
    Library: () => import('./pages/Library.svelte'),
    LibraryImport: () => import('./pages/LibraryImport.svelte'),
    Stream: () => import('./pages/Stream.svelte'),
    Devices: () => import('./pages/Devices.svelte'),
    Workstations: () => import('./pages/Workstations.svelte'),
    Settings: () => import('./pages/Settings.svelte'),
    Logs: () => import('./pages/Logs.svelte'),
    Sessions: () => import('./pages/Sessions.svelte'),
    Clips: () => import('./pages/Clips.svelte'),
    Help: () => import('./pages/Help.svelte'),
    Troubleshoot: () => import('./pages/Troubleshoot.svelte'),
    Tokens: () => import('./pages/Tokens.svelte'),
    Webhooks: () => import('./pages/Webhooks.svelte'),
    Login: () => import('./pages/Login.svelte'),
    Setup: () => import('./pages/Setup.svelte'),
    NotFound: () => import('./pages/NotFound.svelte'),
  };
  /** Loaded ahead of a visit, the likeliest first. The account forms come before sign-in, so never here. */
  const AHEAD = ['Library', 'Settings', 'Devices', 'Overview', 'Help', 'Workstations', 'Sessions', 'Logs',
    'Clips', 'Troubleshoot', 'LibraryImport', 'Stream', 'Tokens', 'Webhooks'];

  // The sidebar: the everyday pages, Help last; everything else in Advanced, folded (lib/navigation.ts).
  let theme = $state<Theme>(storedTheme());
  let menuOpen = $state(false);
  /** The PC's menu at the foot of the rail: address, theme, version, sign out. */
  let pcOpen = $state(false);
  let signingOut = $state(false);
  let menuButton = $state<HTMLButtonElement>();
  let rail = $state<HTMLElement>();
  let pcButton = $state<HTMLButtonElement>();
  let pcMenu = $state<HTMLElement>();
  let content = $state<HTMLElement>();
  let lastPath = route.path + route.search;
  /** The quick switcher (Ctrl+K or ⌘K). */
  let switcherOpen = $state(false);
  let restartLate = $state(false);
  let switcherOver = $state.raw<DOMRect>();
  /** Bumped to draw the page again after the switcher synced the games the Games page lists. */
  let pageKey = $state(0);
  const mac = typeof navigator !== 'undefined' && /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent);
  /** A phone or a narrow window: a top bar with Search, a tab bar at the bottom, and the rail as a sheet above it. */
  const narrow = typeof matchMedia === 'function' ? matchMedia('(max-width: 860px)') : null;
  let compact = $state(narrow?.matches ?? false);
  const badge = $derived(liveBadge(session.live));

  const current = (item: NavItem) => isCurrent(item, route.path);
  const inAdvanced = $derived(advanced.some(current));
  /** The phone's tab bar: the pages people come back to. Everything else is in the menu beside them. */
  const tabs = primary.filter((item) => ['/', '/library', '/devices', '/settings'].includes(item.path));
  const inMenu = $derived(!tabs.some(current));
  let advancedOpen = $state(false);

  const pageName = $derived.by(() => {
    if (session.state === 'checking' || session.state === 'unavailable') return null;
    if (session.state === 'needs-setup' || route.path === '/setup') return 'Setup';
    if (session.state === 'signed-out' || route.path === '/login') return 'Login';
    if (route.path === '/') return 'Overview';
    if (route.path === '/library/import') return 'LibraryImport';
    if (match('/library') || match('/library/:uuid')) return 'Library';
    if (route.path === '/stream') return 'Stream';
    if (route.path === '/devices') return 'Devices';
    if (route.path === '/workstations') return 'Workstations';
    if (route.path === '/settings' || match('/settings/:section')) return 'Settings';
    if (route.path === '/logs') return 'Logs';
    if (route.path === '/help') return 'Help';
    if (route.path === '/troubleshoot') return 'Troubleshoot';
    if (route.path === '/sessions') return 'Sessions';
    if (route.path === '/clips') return 'Clips';
    if (route.path === '/tokens') return 'Tokens';
    if (route.path === '/webhooks') return 'Webhooks';
    return 'NotFound';
  });
  // The keyboard shortcut still opens the switcher while a page has its own search.
  const pageSearch = $derived(route.path === '/library' || pageName === 'LibraryImport' ||
    pageName === 'Settings' || pageName === 'Sessions' || pageName === 'Logs');
  /**
   * The pages loaded so far, by name. A page is only ever looked up under its own name, so switching
   * between the console and an account form can never mount the previous page there, whose first requests
   * could outlive sign-out; and one that was loaded before is drawn in the same frame as its link.
   */
  let pages = $state.raw<Record<string, Component<any>>>({});
  const activePage = $derived((pageName && pages[pageName]) || null);
  /** Why a page's chunk could not load (a host self-update can 404 the hashed chunk this shell references). */
  let loadFailure = $state.raw<{ page: string; text: string } | null>(null);

  async function loadPage(name: string) {
    const load = loaders[name];
    if (!load || pages[name]) return;
    const module = await load();
    // Loaded ahead and visited at the same time: the first to arrive is enough.
    if (pages[name]) return;
    pages = { ...pages, [name]: module.default };
  }
  $effect(() => {
    const name = pageName;
    loadFailure = null;
    if (!name) return;
    let stale = false;
    untrack(() => loadPage(name)).catch((error: unknown) => {
      if (!stale) loadFailure = { page: name, text: error instanceof Error ? error.message : String(error) };
    });
    return () => {
      stale = true;
    };
  });
  // Once a page is up, the others follow unless data is to be saved, and every move starts the wait anew.
  $effect(() => {
    if (session.state !== 'signed-in' || session.reconnecting || !activePage || savesData()) return;
    return whenIdle(AHEAD.map((name) => () => loadPage(name)));
  });
  const bare = $derived(route.path === '/login' || route.path === '/setup' || session.state !== 'signed-in');

  function setTheme(next: Theme) {
    theme = next;
    applyTheme(theme);
  }
  async function signOut() {
    if (signingOut) return;
    signingOut = true;
    try {
      if (!(await mayLeave('/login'))) return;
      await api.auth.logout();
      signedOut();
    } catch (error) {
      failed('Signing out failed', error);
    } finally {
      signingOut = false;
    }
  }

  function closeMenu(event: KeyboardEvent) {
    if (event.key !== 'Escape' || event.defaultPrevented || document.querySelector('dialog[open]')) return;
    if (pcOpen) {
      pcOpen = false;
      pcButton?.focus();
    } else if (menuOpen) {
      menuOpen = false;
      menuButton?.focus();
    }
  }

  // The sheet opens over the page and comes before the tab bar in the document, so the
  // keyboard moves into it: the next Tab reaches its first link.
  function toggleMenu() {
    menuOpen = !menuOpen;
    if (menuOpen) void tick().then(() => rail?.focus({ preventScroll: true }));
  }

  // The router does nothing for the exact current address. That link must
  // still leave the compact menu and return the user to the page.
  function returnToPage(event: MouseEvent) {
    if (!menuOpen || event.button || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
    if ((event.currentTarget as HTMLAnchorElement).href !== location.href) return;
    menuOpen = false;
    void tick().then(() => content?.focus({ preventScroll: true }));
  }

  // Keep the page in view when the user tabs or clicks out of the phone's
  // navigation. A confirmation may still need to return focus to Sign out.
  function outsideMenu(event: Event) {
    const target = event.target;
    if (!(target instanceof Element) || target.closest('dialog') || document.querySelector('dialog[open]')) return;
    if (pcOpen && !pcMenu?.contains(target)) pcOpen = false;
    // The Menu button closes the sheet itself.
    if (menuOpen && !rail?.contains(target) && !menuButton?.contains(target)) menuOpen = false;
  }

  /** Ctrl+K, or ⌘K on a Mac, opens the quick switcher anywhere in the console and closes it again. */
  function shortcut(event: KeyboardEvent) {
    if (event.defaultPrevented || event.altKey || event.shiftKey || !(event.ctrlKey || event.metaKey)) return;
    if (event.code !== 'KeyK' && event.key.toLowerCase() !== 'k') return;
    // A confirmation keeps the keyboard until it is answered.
    if (!switcherOpen && document.querySelector('dialog[open]')) return;
    event.preventDefault();
    if (!switcherOpen) menuOpen = pcOpen = false;
    switcherOver = undefined;
    switcherOpen = !switcherOpen;
  }

  function openSwitcher(event: MouseEvent & { currentTarget: HTMLElement }) {
    menuOpen = pcOpen = false;
    // Touched, the field opens in the button's place: an iPhone that streams this PC opens its keyboard
    // only for a field under the finger (Rubylight#338).
    const touched = event instanceof PointerEvent && event.pointerType === 'touch';
    switcherOver = touched ? event.currentTarget.getBoundingClientRect() : undefined;
    switcherOpen = true;
  }

  onMount(() => {
    applyTheme(theme);
    setSignedOutHandler(signedOut);
    void checkSession();
    return poll(heartbeat, 3000);
  });
  onMount(() => {
    const resized = () => {
      compact = narrow?.matches ?? false;
      menuOpen = pcOpen = false;
    };
    narrow?.addEventListener('change', resized);
    return () => narrow?.removeEventListener('change', resized);
  });
  $effect(() => {
    const path = route.path + route.search;
    if (path === lastPath) return;
    lastPath = path;
    menuOpen = pcOpen = false;
    // Navigation must not leave keyboard focus on a now-hidden mobile link. A control
    // inside the page that is still there (a settings category) keeps it, though.
    void tick().then(() => {
      const active = document.activeElement;
      if (active && active !== content && content?.contains(active)) return;
      content?.focus({ preventScroll: true });
    });
  });
  // Initial auth mounts the target page after the browser's first-load hash lookup ran;
  // scroll to #hash once the signed-in page is in the DOM.
  $effect(() => {
    if (session.state !== 'signed-in' || bare || !activePage) return;
    void route.path;
    const raw = typeof location === 'undefined' ? '' : location.hash.slice(1);
    if (!raw) return;
    void tick().then(() => {
      let id = raw;
      try {
        id = decodeURIComponent(raw);
      } catch {
        // Keep the raw fragment when percent-decoding fails.
      }
      document.getElementById(id)?.scrollIntoView();
    });
  });
</script>

<svelte:window
  onfocusin={outsideMenu}
  onpointerdown={outsideMenu}
  onkeydown={(event) => {
    closeMenu(event);
    if (!bare && session.state === 'signed-in' && !session.reconnecting) shortcut(event);
  }}
/>

{#snippet page()}
  {#if activePage}
    {@const Page = activePage}
    <Page />
  {:else if loadFailure && loadFailure.page === pageName}
    <div class="load-failure">
      <div class="notice danger" role="alert"><FailureText title="This page could not be loaded." detail={loadFailure.text} /></div>
      <Button variant="primary" onclick={() => location.reload()}>Reload</Button>
    </div>
  {:else}
    <p class="loading-page" role="status">Loading page…</p>
  {/if}
{/snippet}

{#snippet cannotConnect()}
  <AuthLayout>
    <header>
      <h1>Cannot connect to Rubylight</h1>
    </header>
    <div class="notice danger" role="alert">
      <FailureText title="This page will keep trying to reach the PC." detail={session.unanswered ? undefined : session.error} />
    </div>
    <Button variant="primary" onclick={() => void checkSession()}>Retry now</Button>
  </AuthLayout>
{/snippet}

{#snippet search()}
  <button
    type="button"
    class="find"
    aria-label="Search"
    aria-haspopup="dialog"
    aria-keyshortcuts="Control+K Meta+K"
    title="Search ({mac ? '⌘K' : 'Ctrl+K'})"
    onclick={openSwitcher}
  >
    <Icon name="search" size={compact ? 22 : 18} />
    <span class="find-label">Search</span>
    <kbd aria-hidden="true">{mac ? '⌘K' : 'Ctrl K'}</kbd>
  </button>
{/snippet}

{#snippet brand()}
  <a class="brand" href="/" use:link onclick={returnToPage}>
    <BrandMark size={26} />
    <span>Rubylight</span>
  </a>
{/snippet}

{#snippet pcActions()}
  {#if session.metadata}
    <div class="address">
      <span class="num" title={session.metadata.pc_address}>{session.metadata.pc_address}</span>
      <CopyButton value={session.metadata.pc_address} label="Copy address" what="the address" />
    </div>
  {/if}
  <ThemeSwitch {theme} onchange={setTheme} />
  <button class="foot-button" disabled={signingOut} aria-busy={signingOut} onclick={signOut}>
    <Icon name="signout" size={compact ? 20 : 18} />
    {signingOut ? 'Signing out…' : 'Sign out'}
  </button>
  {#if session.metadata}<p class="version">Version <span class="num">{session.metadata.version}</span></p>{/if}
{/snippet}

{#if session.state === 'checking'}
  <div class="loading" aria-busy="true"><p role="status">Loading Rubylight…</p></div>
{:else if session.state === 'unavailable'}
  {@render cannotConnect()}
{:else if bare}
  {@render page()}
{:else}
  <!-- The host stopped answering: the notice covers the page, which keeps its unsaved edits until the host is back. -->
  {#if session.reconnecting}<div class="reconnecting">{@render cannotConnect()}</div>{/if}
  <div class="shell" class:compact inert={session.reconnecting} aria-hidden={session.reconnecting || undefined}>
    <a class="skip-link" href="#main-content" onclick={(event) => { event.preventDefault(); content?.focus(); }}>Skip to content</a>
    {#if compact}
      <header class="topbar">
        {@render brand()}
        {#if !pageSearch}{@render search()}{/if}
      </header>
    {/if}
    <!-- The rail. On a phone it is the sheet the tab bar's Menu opens, and takes focus as it does. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <aside class:open={menuOpen} tabindex={compact ? -1 : undefined} bind:this={rail}>
      <div class="side">
        {#if !compact}
          <div class="brand-row">{@render brand()}</div>
          {#if !pageSearch}{@render search()}{/if}
        {/if}
        <nav id="main-navigation" aria-label="Main">
          {#snippet links(items: NavItem[])}
            {#each items as item (item.path)}
              <a href={item.path} use:link onclick={returnToPage} aria-current={current(item) ? 'page' : undefined}>
                <Icon name={item.icon} size={20} />
                {item.label}
              </a>
            {/each}
          {/snippet}
          <div class="nav-group">{@render links(primary)}</div>
          <details class="nav-group advanced" open={advancedOpen || inAdvanced} ontoggle={(event) => (advancedOpen = event.currentTarget.open)}>
            <summary><Icon name="chevron" size={16} />Advanced</summary>
            <div class="nav-group">{@render links(advanced)}</div>
          </details>
        </nav>
        <div class="foot">
          {#if badge && !compact && route.path !== '/'}<LiveBadge {badge} />{/if}
          {#if compact}
            <div class="pc-sheet">
              {#if session.metadata}<p class="pc-name"><Icon name="monitor" size={20} />{session.metadata.host_name}</p>{/if}
              {@render pcActions()}
            </div>
          {:else}
            <div class="pc" bind:this={pcMenu}>
              <button class="pc-button" aria-expanded={pcOpen} aria-controls={pcOpen ? 'pc-menu' : undefined}
                bind:this={pcButton} onclick={() => (pcOpen = !pcOpen)}>
                <Icon name="monitor" size={20} />
                <span class="pc-text">
                  <span class="pc-name">{session.metadata?.host_name ?? 'This PC'}</span>
                  {#if session.metadata}<span class="pc-address num">{session.metadata.pc_address}</span>{/if}
                </span>
                <span class="visually-hidden">Theme and sign out</span>
                <Icon name="menu" size={16} />
              </button>
              <!-- Opens upwards, but follows its button, so Tab walks into it. -->
              {#if pcOpen}<div class="pc-menu" id="pc-menu">{@render pcActions()}</div>{/if}
            </div>
          {/if}
        </div>
      </div>
    </aside>
    <div class="stage" class:settings={route.path === '/settings' || route.path.startsWith('/settings/')}>
      <main id="main-content" tabindex="-1" bind:this={content}>
        {#if restartLate}
          <div use:returnFocus={() => content}>
            <RestartDelay onready={() => (restartLate = false)} ondismiss={() => (restartLate = false)} />
          </div>
        {/if}
        {#if session.pending.length && route.path !== '/devices' && route.path !== '/'}
          <PairingBanner requests={session.pending} />
        {/if}
        {#if (session.assistantWaiting || session.assistantAccess) && route.path !== '/settings/assistant'}
          <AssistantBanner waiting={session.assistantWaiting} />
        {/if}
        {#if session.guestStatus?.waiting.length && route.path !== '/'}
          <GuestJoinBanner status={session.guestStatus} />
        {/if}
        {#key pageKey}{@render page()}{/key}
      </main>
    </div>
    {#if compact}
      {#if menuOpen}<div class="sheet-scrim" aria-hidden="true"></div>{/if}
      <nav class="dock" aria-label="Tabs">
        {#each tabs as item (item.path)}
          <a href={item.path} use:link onclick={returnToPage} aria-current={!menuOpen && current(item) ? 'page' : undefined}>
            <span class="tab-icon">
              <Icon name={item.icon} size={22} />
              {#if item.path === '/' && badge?.streaming}<LiveBadge {badge} dot />{/if}
            </span>
            {item.label}
          </a>
        {/each}
        <button bind:this={menuButton} class="menu" class:here={menuOpen || inMenu} aria-controls="main-navigation" aria-expanded={menuOpen} onclick={toggleMenu}>
          <span class="tab-icon"><Icon name={menuOpen ? 'x' : 'menu'} size={22} /></span>
          Menu
        </button>
      </nav>
    {/if}
  </div>
  <QuickSwitcher bind:open={switcherOpen} {theme} ontheme={setTheme} over={switcherOver} bind:restartLate onlibrarychanged={() => route.path === '/library' && pageKey++} />
{/if}

<ConfirmHost />
<Toaster />

<style>
  :global(body:has([data-screen-control]))::after {
    content: "";
    position: fixed;
    inset: 0;
    z-index: var(--z-overlay);
    pointer-events: none;
    border: 2px solid var(--ok);
  }

  .skip-link {
    position: fixed;
    z-index: var(--z-skip);
    inset-block-start: var(--space-2);
    inset-inline-start: var(--space-2);
    padding: calc(var(--space-3) - 2px) var(--space-4);
    background: var(--panel-raised);
    border: 2px solid var(--focus);
    border-radius: var(--radius);
    transform: translateY(-150%);
  }
  .skip-link:focus {
    transform: translateY(0);
  }
  main:focus,
  aside:focus {
    outline: none;
  }
  .loading {
    min-height: 100vh;
    display: grid;
    place-items: center;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .loading-page {
    padding: var(--space-6) 0;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .load-failure {
    display: grid;
    gap: var(--space-3);
    justify-items: start;
    padding: var(--space-6) 0;
  }
  .reconnecting {
    position: fixed;
    inset: 0;
    z-index: var(--z-overlay);
    overflow-y: auto;
    background: var(--bg);
  }
  .shell {
    display: grid;
    grid-template-columns: var(--nav-width) minmax(0, 1fr);
    min-height: 100vh;
    min-height: 100dvh;
  }
  /* The rail runs the full page height; its content stays in view. Only the links scroll on a
     short window: the brand, Search and the PC at the foot stay reachable. */
  aside {
    background: var(--bg);
  }
  .side {
    position: sticky;
    top: 0;
    height: 100vh;
    height: 100dvh;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-4) var(--space-3) var(--space-3) var(--space-4);
  }
  .brand-row {
    display: flex;
    align-items: center;
    padding-inline: var(--space-3) 0;
    min-height: var(--space-7);
  }
  /* A page with a search of its own takes this one away, but not the links' place under it. In a
     short window that room goes first, before a link has to scroll. */
  .brand-row:not(:has(+ :global(.find))) {
    flex: 0 1000 calc(var(--space-7) + var(--space-3) + var(--control-height));
    align-items: start;
    padding-block-start: 2px;
  }
  .brand {
    display: inline-flex;
    align-items: center;
    gap: var(--space-3);
    min-height: var(--control-height);
    border-radius: var(--radius);
    font-family: var(--font-display);
    font-weight: var(--weight-bold);
    /* A larger text scale should still fit the name beside the fixed ruby. */
    font-size: min(var(--text-lg), var(--nav-width) / 8);
    line-height: var(--leading-tight);
    text-decoration: none;
    letter-spacing: var(--tracking-display);
  }
  /* Search looks like the field it opens. */
  .find {
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-width: 0;
    padding-inline: var(--space-3) var(--space-2);
    border: 0;
    border-radius: var(--radius);
    background: var(--sunken);
    color: var(--muted);
    text-align: start;
    cursor: pointer;
    transition:
      background var(--duration-fast),
      color var(--duration-fast);
  }
  .find:hover {
    background: var(--control);
    color: var(--ink);
  }
  .find-label {
    flex: 1 1 auto;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .find kbd {
    flex: none;
    padding: 1px var(--space-2);
    border-radius: var(--radius-xs);
    background: var(--control);
    color: var(--ink-2);
    font-family: var(--font);
    font-size: var(--text-xs);
    line-height: var(--leading);
  }
  aside nav {
    display: flex;
    flex: 1 1 auto;
    min-height: 0;
    flex-direction: column;
    gap: var(--space-3);
    margin-inline: calc(var(--space-1) * -1);
    padding: var(--space-1);
    overflow-y: auto;
    overscroll-behavior: contain;
    scrollbar-width: none;
  }
  .nav-group {
    display: grid;
    gap: 2px;
  }
  .advanced summary {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: 0 var(--space-3) 0 calc(var(--space-3) + 2px);
    border-radius: var(--radius);
    color: var(--muted);
    font-weight: var(--weight-medium);
    transition:
      background var(--duration-fast),
      color var(--duration-fast);
  }
  .advanced summary:hover {
    background: var(--sunken);
    color: var(--ink);
  }
  .advanced summary :global(svg) {
    margin-inline-end: 2px;
    transition: transform var(--duration-fast) var(--ease-standard);
  }
  .advanced[open] summary :global(svg) {
    transform: rotate(90deg);
  }
  .advanced .nav-group {
    padding-top: 2px;
  }
  aside nav a {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: 0 var(--space-3);
    min-height: var(--control-height);
    border-radius: var(--radius);
    color: var(--ink-2);
    text-decoration: none;
    font-weight: var(--weight-medium);
    transition:
      background var(--duration-fast),
      color var(--duration-fast),
      translate var(--duration-fast) var(--ease-standard);
  }
  aside nav a :global(svg) {
    flex: none;
    color: var(--muted);
    transition: color var(--duration-fast);
  }
  aside nav a:hover {
    background: var(--sunken);
    color: var(--ink);
  }
  aside nav a:hover :global(svg) {
    color: var(--ink-2);
  }
  /* The page shown: a filled row. Ruby stays for what is live and for the page's own action. */
  aside nav a[aria-current='page'] {
    background: var(--control);
    color: var(--ink);
    font-weight: var(--weight-semibold);
  }
  aside nav a[aria-current='page'] :global(svg) {
    color: var(--ink);
  }
  .foot {
    flex: none;
    display: grid;
    gap: var(--space-2);
  }
  /* This PC: its name and address at the foot of the rail, and its menu above the button. */
  .pc {
    position: relative;
  }
  .pc-button {
    /* Above its menu's shadow. */
    position: relative;
    z-index: calc(var(--z-raised) + 1);
    display: flex;
    align-items: center;
    gap: var(--space-3);
    width: 100%;
    padding: var(--space-2) var(--space-3);
    border: 0;
    border-radius: var(--radius);
    background: none;
    text-align: start;
    cursor: pointer;
    transition: background var(--duration-fast);
  }
  .pc-button:hover,
  .pc-button[aria-expanded='true'] {
    background: var(--sunken);
  }
  .pc-button :global(svg) {
    flex: none;
    color: var(--muted);
  }
  .pc-text {
    flex: 1;
    display: grid;
    min-width: 0;
    line-height: var(--leading-snug);
  }
  .pc-text > .pc-name {
    overflow-wrap: anywhere;
    white-space: normal;
  }
  .pc-text > .pc-address {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .pc-name {
    font-weight: var(--weight-semibold);
  }
  .pc-address,
  .version {
    color: var(--muted);
    font-size: var(--text-xs);
  }
  .pc-menu {
    position: absolute;
    z-index: var(--z-raised);
    inset-inline: 0;
    inset-block-end: calc(100% + var(--space-2));
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3);
    border-radius: var(--radius-lg);
    background: var(--panel-raised);
    box-shadow: var(--edge), var(--shadow-pop);
    animation: console-enter var(--duration-fast) var(--ease-enter);
  }
  /* One address, never broken across lines; the tooltip has it in full. */
  .address {
    display: flex;
    align-items: center;
    justify-content: space-between;
    min-width: 0;
    padding-inline-start: var(--space-2);
    font-weight: var(--weight-medium);
  }
  .address .num {
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .foot-button {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    border: 0;
    border-radius: var(--radius);
    background: none;
    padding: 0 var(--space-2);
    font-weight: var(--weight-medium);
    color: var(--ink-2);
    cursor: pointer;
    transition:
      background var(--duration-fast),
      color var(--duration-fast);
  }
  .foot-button:hover:not(:disabled) {
    background: var(--sunken);
    color: var(--ink);
  }
  .foot-button:disabled {
    cursor: default;
    color: var(--muted);
  }
  .version {
    padding: 0 var(--space-2) var(--space-1);
  }
  /* One page column with the same edges on every page, so nothing jumps between them. */
  .stage {
    min-width: 0;
    padding-inline: clamp(var(--space-5), 4vw, var(--space-7) + var(--space-2));
  }
  .settings { container: settings-page / inline-size; }
  main {
    width: min(100%, var(--page-width));
    min-width: 0;
    margin-inline: auto;
    padding-block: var(--space-6) var(--space-8);
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-content: start;
    gap: var(--space-5);
    isolation: isolate;
  }
  /* A game's cover morphs into its page and back (lib/router.svelte.ts starts it; never under
     reduced motion): the rail switches at once and stays on top, and the window behind it fades.
     Every other page change is only the fade in console.css. Only elements no taller than the window carry a name: Firefox
     snapshots a taller one (the page, the full-height rail) as a cut-off slice that shrinks
     and then jumps back to full size. */
  aside {
    isolation: isolate;
    z-index: var(--z-sticky);
  }
  .side {
    view-transition-name: shell;
  }
  .topbar {
    view-transition-name: topbar;
  }
  .dock {
    view-transition-name: dock;
  }
  :global(::view-transition-old(shell)),
  :global(::view-transition-old(topbar)),
  :global(::view-transition-old(dock)) {
    display: none;
  }
  :global(::view-transition-new(shell)),
  :global(::view-transition-new(topbar)),
  :global(::view-transition-new(dock)),
  :global(::view-transition-group(root)) {
    animation: none;
  }
  :global(::view-transition-group(shell)),
  :global(::view-transition-group(topbar)),
  :global(::view-transition-group(dock)) {
    z-index: var(--z-base);
  }
  :global(::view-transition-old(root)) {
    animation: var(--duration-fast) var(--ease-exit) both rubylight-page-out;
    mix-blend-mode: normal;
  }
  :global(::view-transition-new(root)) {
    animation: var(--duration-fast) var(--ease-enter) both rubylight-page-in;
    mix-blend-mode: normal;
  }
  :global(::view-transition-group(game-cover)) {
    animation-duration: var(--duration-settle);
    animation-timing-function: var(--ease-settle);
  }
  @keyframes -global-rubylight-page-out {
    to {
      opacity: 0;
    }
  }
  @keyframes -global-rubylight-page-in {
    from {
      opacity: 0;
    }
  }

  /* A phone or a narrow window: brand and Search on top, the pages people return to in a tab
     bar at the thumb, and the rest of the rail in a sheet above it. */
  /* On the root, because toasts stand outside the shell. What the keyboard reaches must not stop under the bars. */
  :global(:root:has(.dock)) {
    --dock-space: calc(var(--dock-height) + env(safe-area-inset-bottom, 0px));
    scroll-padding-block: var(--bar-height) var(--dock-space);
  }
  .compact {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto 1fr;
  }
  .topbar {
    position: sticky;
    top: 0;
    z-index: var(--z-sticky);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    min-height: var(--bar-height);
    padding-inline: var(--space-4) var(--space-2);
    background: var(--bg);
  }
  .topbar .find {
    justify-content: center;
    min-width: var(--control-height);
    padding: 0;
    background: none;
    color: var(--ink-2);
  }
  .topbar .find-label,
  .topbar .find kbd {
    display: none;
  }
  .compact .stage {
    padding: 0 var(--space-4) var(--dock-space);
  }
  .compact main {
    padding-block: var(--space-2) var(--space-6);
    gap: var(--space-5);
  }
  .compact aside {
    display: none;
  }
  .compact aside.open {
    display: block;
    position: fixed;
    inset: auto 0 var(--dock-space);
    z-index: var(--z-dock);
    max-height: calc(100vh - var(--dock-space) - var(--space-5));
    max-height: calc(100dvh - var(--dock-space) - var(--space-5));
    overflow-y: auto;
    overscroll-behavior: contain;
    border-radius: var(--radius-xl) var(--radius-xl) 0 0;
    background: var(--panel-raised);
    box-shadow: var(--shadow-pop);
    animation: console-enter var(--duration-base) var(--ease-enter);
  }
  .compact .side {
    view-transition-name: none;
    position: static;
    height: auto;
    padding: var(--space-3) var(--space-4) var(--space-4);
    gap: var(--space-4);
  }
  .compact aside nav {
    flex: none;
    overflow: visible;
  }
  .compact .foot {
    padding-top: var(--space-4);
    border-top: 1px solid var(--line);
  }
  .pc-sheet {
    display: grid;
    gap: var(--space-2);
  }
  .pc-sheet .pc-name {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding-inline: var(--space-3);
  }
  /* The sheet has one column of icons and one of words, the links' own. */
  .pc-sheet .address,
  .pc-sheet .version {
    padding-inline-start: calc(var(--space-3) + 20px + var(--space-3));
  }
  .pc-sheet .foot-button {
    padding-inline: var(--space-3);
  }
  .sheet-scrim {
    position: fixed;
    inset: 0;
    z-index: calc(var(--z-dock) - 1);
    background: var(--scrim);
    animation: console-fade var(--duration-base) var(--ease-enter);
  }
  .dock {
    position: fixed;
    inset: auto 0 0;
    z-index: var(--z-dock);
    display: grid;
    /* As wide as its name, with the rest shared out, so the long names of other languages keep apart. */
    grid-template-columns: repeat(5, auto);
    padding: 0 var(--space-2) env(safe-area-inset-bottom, 0px);
    background: var(--panel-raised);
    box-shadow: var(--rule-above);
  }
  .dock > :is(a, button) {
    display: grid;
    align-content: center;
    justify-items: center;
    gap: 2px;
    height: var(--dock-height);
    min-width: 0;
    padding: 0;
    border: 0;
    border-radius: var(--radius);
    background: none;
    color: var(--muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    line-height: var(--leading-snug);
    text-decoration: none;
    white-space: nowrap;
    cursor: pointer;
  }
  .dock > :is(a, button):focus-visible {
    outline-offset: -3px;
  }
  .dock > a[aria-current='page'],
  .dock > .here {
    color: var(--ink);
    font-weight: var(--weight-semibold);
  }
  .tab-icon {
    position: relative;
    display: grid;
    place-items: center;
    width: var(--space-7);
    height: 28px;
    border-radius: var(--radius-pill);
    transition: background var(--duration-fast);
  }
  .dock > a[aria-current='page'] .tab-icon,
  .dock > .here .tab-icon {
    background: var(--control-hover);
  }
  .tab-icon :global(.live-dot) {
    position: absolute;
    top: 3px;
    inset-inline-end: 9px;
    margin: 0;
  }
  /* A phone on its side has no height to spare: the tab bar loses its words' line. */
  @media (max-height: 480px) {
    .compact {
      --dock-height: 48px;
      --bar-height: 48px;
    }
    .dock > :is(a, button) {
      grid-auto-flow: column;
      gap: var(--space-2);
    }
    .tab-icon {
      width: 36px;
    }
  }
</style>
