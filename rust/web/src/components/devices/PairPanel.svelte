<script lang="ts">
  import FailureText from '../FailureText.svelte';
  // Nightjar can scan this PC's code or show a PIN, as Moonlight does.
  // Submitting a PIN does not confirm pairing. Only the paired list does.
  import { onMount, tick, untrack, type Snippet } from 'svelte';
  import Button from '../Button.svelte';
  import HostAddress from '../HostAddress.svelte';
  import CopyButton from '../CopyButton.svelte';
  import Icon from '../Icon.svelte';
  import Panel from '../Panel.svelte';
  import AccessEnds from './AccessEnds.svelte';
  import AccessChoice from './AccessChoice.svelte';
  import AppCode from './AppCode.svelte';
  import OtpPairing from './OtpPairing.svelte';
  import type { Decision } from './PairingActions.svelte';
  import PairingCinema from './PairingCinema.svelte';
  import PendingRequest from './PendingRequest.svelte';
  import QrPairing from './QrPairing.svelte';
  import { ACCESS_CHOICES, accessLabel, type Access } from './access';
  import { APP_PAGE } from './app-qr';
  import { knownDevices, newlyPaired } from './paired';
  import { hasPairingAddress, pairLinkTarget, type PairTarget } from './pairLink';
  import { api, PERM, type AccessDuration, type Client, type PendingPairing } from '../../lib/api';
  import { failed, notify } from '../../lib/feedback.svelte';
  import { poll } from '../../lib/format';
  import { query, route } from '../../lib/router.svelte';
  import { pendingKey, refreshMetadata, refreshPending, session } from '../../lib/session.svelte';

  let {
    title = 'Pair a device',
    bare = false,
    intro,
    clients,
    onrefresh,
    onpaired,
  }: {
    title?: string;
    /** Without a panel and its title around it, for a page that draws its own. */
    bare?: boolean;
    /** The page's own words, at the top of the column beside the code. */
    intro?: Snippet;
    /** The paired devices when the page polls them already; without them the panel polls the list itself, as often as Devices does. */
    clients?: Client[] | null;
    onrefresh?: () => Promise<void>;
    /** A device paired here, or the user returned to the code for another device. */
    onpaired?: (client: Client | null) => void;
  } = $props();

  const others = $derived((session.metadata?.pc_addresses ?? []).filter(address => address !== session.metadata?.pc_address));
  const hasAddress = $derived(hasPairingAddress(session.metadata));
  // Only older hosts allow QR pairing to be turned off separately.
  const qrOff = $derived(hasAddress && session.metadata?.qr_pairing === false);
  const qr = $derived(hasAddress && !qrOff);
  const pairingOff = $derived(session.metadata?.enable_pairing === false);
  // The first device always gets Everything, so the choice waits for the second.
  const choosing = $derived((session.metadata?.paired_devices ?? 0) > 0 && !pairingOff);
  const firstDevice = $derived(session.metadata?.paired_devices === 0);
  // Pairing is approved here, by showing a code or typing a PIN, so the device may play.
  let access = $state<Access>('play');
  let period = $state<AccessDuration>('never');
  // A choice that isn't offered isn't sent: the first device gets Everything, whatever was chosen.
  const granted = $derived<Access>(choosing ? access : 'play');
  let allowing = $state(false);

  // The pairing moment: a device that wasn't in the list the panel saw before.
  let own = $state<Client[] | null>(null);
  /** Why the panel's own device-list poll failed, shown instead of silently going stale. */
  let clientsError = $state('');
  const list = $derived(clients === undefined ? own : clients);
  let known: Set<string> | null = null;
  let welcome = $state<Client | null>(null);
  const asking = $derived(!pairingOff && session.pending.length > 0);
  const preset = $derived(ACCESS_CHOICES.find((choice) => choice.id === access));
  type Method = 'pin' | 'qr' | 'app';
  let method = $state<Method | null>(null);
  const selected = $derived<Method>(!hasAddress || asking ? 'pin' : method ?? (qrOff ? 'pin' : 'qr'));
  /** The two steps: get the app, then pair. A device that asks or has paired has the app. */
  const guided = $derived(!welcome && !asking && !pairingOff);
  let receipt = $state<{ device: string; outcome: Decision | 'ended' } | null>(null);
  const result = $derived(!asking && !pairingOff && !welcome ? receipt : null);
  const sent = $derived(result?.outcome === 'sent');
  const pinTitle = $derived(!result ? 'Enter a PIN' : sent ? 'PIN sent'
    : result.outcome === 'declined' ? 'Request declined' : 'Request ended');
  let checking = $state(false);
  let pendingError = $state(false);
  let checked = $state(false);
  let latestList = 0;
  let previousRequest: PendingPairing | undefined;
  let pinHeading = $state<HTMLHeadingElement>();
  let qrHeading = $state<HTMLHeadingElement>();
  let appHeading = $state<HTMLHeadingElement>();
  let welcomeHeading = $state<HTMLHeadingElement>();

  // A new request brings the PIN method forward on any screen. Keep ordinary
  // polling from ever taking focus or clearing a PIN the user is still typing.
  $effect(() => {
    const first = session.pending[0];
    if (first && (!previousRequest || pendingKey(first) !== pendingKey(previousRequest))) {
      method = 'pin';
      receipt = null;
      checked = false;
      pendingError = false;
      untrack(() => {
        if (welcome) {
          welcome = null;
          onpaired?.(null);
        }
      });
    } else if (previousRequest && !first && !untrack(() => receipt)) {
      receipt = { device: previousRequest.name, outcome: 'ended' };
    }
    previousRequest = first;
  });

  $effect(() => {
    const current = list;
    if (!current) return;
    const added = newlyPaired(known, current);
    const gone = [...(known ?? [])].some((uuid) => !current.some((client) => client.uuid === uuid));
    known = knownDevices(current);
    // The next device may be the first again: the choice goes and the code changes with it.
    if (gone) refreshMetadata().catch(() => {});
    if (!added) {
      // The success card must not outlive a removed device or keep an access
      // level that someone has changed in the list below.
      const last = untrack(() => welcome);
      if (last) {
        const updated = current.find((client) => client.uuid === last.uuid);
        if (!updated || updated.enabled !== last.enabled || updated.name !== last.name || updated.perm !== last.perm) {
          welcome = updated ?? null;
          onpaired?.(welcome);
          if (!updated) checked = false;
        }
      }
      return;
    }
    // Keep every remaining PIN field mounted and focused while another device pairs.
    if (untrack(() => asking)) {
      notify(`${added.name} is paired.`, 'ok');
      refreshMetadata().catch(() => {});
      return;
    }
    welcome = added;
    period = 'never';
    receipt = null;
    const wasPairing = document.activeElement?.closest('.ways');
    if (wasPairing) void tick().then(() => welcomeHeading?.focus({ preventScroll: true }));
    untrack(() => {
      refreshMetadata().catch(() => {});
      onpaired?.(added);
    });
  });

  async function loadClients() {
    const id = ++latestList;
    try {
      const current = (await api.clients.list()).clients;
      if (id !== latestList) return;
      own = current;
      clientsError = '';
    } catch (error) {
      if (id === latestList) clientsError = error instanceof Error ? error.message : String(error);
    }
  }

  async function checkRequests(event: MouseEvent) {
    if (checking) return;
    const button = event.currentTarget as HTMLButtonElement;
    const focused = document.activeElement === button;
    if (focused) pinHeading?.focus({ preventScroll: true });
    checking = true;
    try {
      await Promise.all([refreshPending(), sent ? (onrefresh ?? loadClients)() : undefined]);
      if (!sent) receipt = null;
      checked = true;
      pendingError = false;
    } catch {
      pendingError = true;
    } finally {
      checking = false;
    }
    await tick();
    if (focused && document.activeElement === pinHeading) {
      (pinHeading?.parentElement?.querySelector<HTMLInputElement>('.requests input') ?? button).focus();
    }
  }

  onMount(() => {
    refreshMetadata().catch(() => {});
    refreshPending().catch(() => { pendingError = true; });
    if (clients !== undefined) return;
    return poll(loadClients, 5000);
  });

  function pinResult(target: PendingPairing, outcome: Decision) {
    if (session.pending.length) return;
    receipt = { device: target.name, outcome };
    checked = false;
  }

  function pairAnother() {
    welcome = null;
    method = null;
    receipt = null;
    checked = false;
    onpaired?.(null);
    void tick().then(() => (selected === 'qr' ? qrHeading : pinHeading)?.focus());
  }

  /** Brings another way forward, and the keyboard to its heading. */
  function show(next: Method) {
    method = next;
    void tick().then(() => ({ pin: pinHeading, qr: qrHeading, app: appHeading })[next]?.focus());
  }

  // The toast can open before the request arrives. Hand focus from the
  // waiting heading to that first PIN only if the user hasn't moved away.
  let followed: { search: string; target: PairTarget } | null = null;
  $effect(() => {
    const search = route.search;
    const want = query('pair');
    const target = pairLinkTarget(want === 'qr' && (!hasAddress || asking) ? 'pin' : want, session.pending.length, qr, pairingOff);
    if (!target || !session.metadata) {
      followed = null;
      return;
    }
    const previous = followed?.search === search ? followed.target : null;
    if (previous === target || previous === 'pin' || previous === 'qr') return;
    followed = { search, target };
    method = target === 'pin' || target === 'waiting' ? 'pin' : 'qr';
    void tick().then(() => {
      if (followed?.search !== search || followed.target !== target) return;
      if (previous === 'waiting' && document.activeElement !== pinHeading) return;
      const element = target === 'pin' ? pinHeading?.parentElement?.querySelector<HTMLInputElement>('.requests input')
        : target === 'waiting' ? pinHeading
        : target === 'allow' ? qrHeading?.parentElement?.querySelector('button') : qrHeading;
      element?.focus({ preventScroll: true });
      element?.scrollIntoView({ block: 'nearest' });
    });
  });

  // The same keys and call as Allow pairing in Settings. Allowing pairing from the code's
  // place also brings the code back when the settings file turned it off.
  async function allow(values: { enable_pairing?: boolean; qr_pairing?: boolean }) {
    allowing = true;
    try {
      await api.config.patch(values);
      await refreshMetadata();
    } catch (error) {
      failed(values.enable_pairing ? 'Turning on pairing failed' : 'Turning on pairing with a QR code failed', error, 'danger');
    } finally {
      allowing = false;
    }
  }
</script>

{#snippet unlock()}
  {#if pairingOff}
    <Button variant="primary" busy={allowing} onclick={() => allow(qrOff ? { enable_pairing: true, qr_pairing: true } : { enable_pairing: true })}>Allow pairing</Button>
  {:else}
    <Button variant="primary" busy={allowing} onclick={() => allow({ qr_pairing: true })}>Show a QR code</Button>
  {/if}
{/snippet}

{#snippet requests()}
  <ul class="requests" aria-label="Waiting for a PIN">
    {#each session.pending as request (pendingKey(request))}
      <PendingRequest {request} access={granted} onresult={pinResult} />
    {/each}
  </ul>
{/snippet}

{#snippet pinWay()}
  <section class="way pin" id="pin-method" aria-labelledby="pair-pin">
    <h3 id="pair-pin" bind:this={pinHeading} tabindex="-1">{pinTitle}</h3>
    {#if asking}
      {@render requests()}
    {:else}
      <div class="waiting" aria-live="polite">
        {#if pendingError}
          <strong>Couldn’t check for pairing requests.</strong>
        {:else if result?.outcome === 'declined'}
          <p>Only this request from <bdi>{result.device}</bdi> ended. Paired devices keep their access.</p>
        {:else if result?.outcome === 'ended'}
          <p>If you’re trying to connect <bdi>{result.device}</bdi>, start pairing again on that device to get a new PIN.</p>
        {:else if result}
          <strong>{checked ? 'Still waiting for confirmation' : 'Waiting for confirmation'}</strong>
          <p>If <bdi>{result.device}</bdi> rejected the PIN, start pairing on that device again and enter the new PIN here.</p>
        {:else}
          <strong>{checked ? 'No request yet' : 'Waiting for a request'}</strong>
          <p>Enter the four-digit PIN shown on your device when its request appears here.</p>
        {/if}
        <Button icon="refresh" size="sm" busy={checking} onclick={checkRequests}>Check again</Button>
      </div>
    {/if}
    {#if session.metadata}
      <div class="host-address">
        <span class="who"><bdi>{session.metadata.host_name}</bdi><span class="num">{session.metadata.pc_address}</span></span>
        <span class="copy"><CopyButton value={session.metadata.pc_address} label="Copy address" what="the address" /></span>
      </div>
      {#if others.length}
        <details class="addresses">
          <summary>Other addresses</summary>
          {#each others as address (address)}<div><HostAddress {address} /></div>{/each}
        </details>
      {/if}
    {:else}
      <p class="muted">Loading this PC's address…</p>
    {/if}
  </section>
{/snippet}

{#snippet welcomed(device: Client)}
  <section class="way welcome" aria-labelledby="pair-welcome">
    <div class="device">
      <span class="mark" aria-hidden="true"><Icon name="check" size={28} /></span>
      <div class="who-paired">
        <h3 id="pair-welcome" bind:this={welcomeHeading} tabindex="-1"><bdi>{device.name}</bdi></h3>
        <p class="muted">Paired just now · Access: {accessLabel(device.perm)}</p>
      </div>
    </div>
    {#if !bare}
      <p class="next">
        {#if !device.enabled}
          This device is switched off. Turn on Allow this device to connect in its settings below.
        {:else if device.perm & PERM.LAUNCH_APPS}
          Pick a game on the device to start playing.
        {:else}
          This device can’t start games. To let it, open its access below and choose Play games.
        {/if}
      </p>
    {/if}
    <div class="next-actions">
      {#if !bare}<Button href="/" icon="gamepad">Go to Home</Button>{/if}
      <Button onclick={pairAnother}>Pair another device</Button>
    </div>
  </section>
{/snippet}

{#snippet body()}
  <!-- Words at the start, the code in the place a cover has on the other stages. -->
  <div class="ways">
    <div class="words" class:guided>
      {@render intro?.()}
      {#if guided}
        <span class="number num" aria-hidden="true">1</span>
        <div class="get">
          <p>Get Nightjar on the device you want to play on: <a href="https://{APP_PAGE}" target="_blank" rel="noreferrer">{APP_PAGE}</a></p>
          {#if hasAddress && selected !== 'app'}<Button size="sm" onclick={() => show('app')}>Show its QR code</Button>{/if}
        </div>
        <span class="number num" aria-hidden="true">2</span>
      {/if}
      <PairingCinema
        showLead={!bare || !welcome}
        facts={{ welcome: welcome?.name, pending: session.pending.map((request) => request.name), sent, off: pairingOff, qr: qr && selected !== 'pin' }}
      >
        {#if clientsError}
          <div class="notice warn" role="status">
            <FailureText title="Couldn’t refresh the paired-device list." detail={clientsError} />
            <Button size="sm" onclick={loadClients}>Retry</Button>
          </div>
        {/if}
        {#if welcome}
          {@render welcomed(welcome)}
          {#if asking}{@render requests()}{/if}
        {:else if pairingOff}
          <div class="allow">
            <h3 class="visually-hidden" id="pair-qr" bind:this={qrHeading} tabindex="-1">Pairing is off</h3>
            {@render unlock()}
          </div>
        {:else}
          {#if choosing}
            <details class="access">
              <summary>Pairing access <strong>{preset?.label}</strong></summary>
              <AccessChoice legend="This device can" recommend value={access} onchange={(next) => { if (next !== 'custom') access = next; }} />
            </details>
          {/if}
          {#if selected === 'pin'}{@render pinWay()}{:else}
            {#if selected === 'qr'}<AccessEnds bind:value={period} />{/if}
            <p class="muted">TV, computer or Moonlight? Choose this PC there and type its PIN here.</p>
          {/if}
          {#if hasAddress && !asking}
            <div>
              <Button size="sm" onclick={() => show(selected === 'qr' ? 'pin' : 'qr')}>{selected === 'qr' ? 'Use PIN' : 'Scan QR code'}</Button>
            </div>
          {/if}
        {/if}
      </PairingCinema>
      {#if !pairingOff && (!welcome || asking) && (firstDevice || !asking)}
        <div class="more">
          {#if firstDevice}
            <p class="muted">The first device can play, share the clipboard, run PC commands and approve new devices. Change that any time in Devices.</p>
          {/if}
          {#if !welcome && !asking}
            <details class="alternatives">
              <summary>Other ways to pair</summary>
              <p>Want to enter a code on your device instead? Create a one-time PIN for Nightjar or Artemis.</p>
              <OtpPairing access={granted} first={firstDevice} />
            </details>
          {/if}
        </div>
      {/if}
    </div>
    {#if !welcome && !pairingOff && selected === 'qr'}
      <section class="way qr-way" id="qr-method" aria-labelledby="pair-qr">
        <h3 id="pair-qr" bind:this={qrHeading} tabindex="-1">Scan with Nightjar</h3>
        <QrPairing {period} access={granted} first={firstDevice} lock={qrOff ? unlock : undefined} lockNote="Pairing with a QR code is off." />
      </section>
    {/if}
    {#if !welcome && !pairingOff && selected === 'app'}
      <section class="way qr-way" aria-labelledby="pair-app">
        <h3 id="pair-app" bind:this={appHeading} tabindex="-1">Scan with the device’s camera</h3>
        <AppCode />
      </section>
    {/if}
  </div>

  {#if bare}<p class="visually-hidden" role="status">{welcome ? `${welcome.name} is paired.` : ''}</p>{/if}
{/snippet}

<div class="pairing" class:bare>
  {#if bare}
    {@render body()}
  {:else}
    <Panel {title}><div class="room">{@render body()}</div></Panel>
  {/if}
</div>

<style>
  .pairing { container-type: inline-size; min-width: 0; }
  .room { padding: var(--space-3); }
  .allow { display: flex; }
  .ways {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 280px;
    gap: var(--space-5) var(--space-7);
  }
  .ways:not(:has(> .qr-way)) { grid-template-columns: minmax(0, 1fr); }
  .words { display: grid; align-content: center; gap: var(--space-4); min-width: 0; }
  .words :global(.cinema) { gap: var(--space-5); }
  /* Two numbered steps: the numbers stand in a column of their own, the rest keeps the whole width. */
  .guided { grid-template-columns: auto minmax(0, 1fr); align-content: start; column-gap: var(--space-4); }
  .guided > :global(*) { grid-column: 1 / -1; }
  .guided > .number { grid-column: 1; }
  .guided > .number + :global(*) { grid-column: 2; gap: var(--space-3); }
  .number {
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border: 1px solid var(--line-strong);
    border-radius: 50%;
    color: var(--ink-2);
    font-size: var(--text-sm);
  }
  .get { display: grid; justify-items: start; }
  .get p { max-width: 60ch; color: var(--ink-2); font-size: var(--text-md); text-wrap: pretty; overflow-wrap: anywhere; }
  .way {
    animation: console-fade var(--duration-base) var(--ease-enter);
    display: grid;
    align-content: start;
    gap: var(--space-4);
    min-width: 0;
  }
  .way h3 {
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
    letter-spacing: var(--tracking-tight);
    overflow-wrap: anywhere;
    scroll-margin-top: var(--space-5);
    /* It takes the focus when its step comes: a ring around the words, not across the panel. */
    justify-self: start;
    border-radius: var(--radius-xs);
    outline-offset: var(--space-1);
  }
  .welcome {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: var(--space-4);
    animation: welcome var(--duration-slow) var(--ease-enter);
  }
  .device { display: flex; align-items: center; gap: var(--space-4); min-width: 0; }
  .who-paired { display: grid; gap: var(--space-1); min-width: 0; overflow-wrap: anywhere; }
  .next { color: var(--ink-2); font-size: var(--text-sm); }
  .next-actions { display: flex; align-items: center; gap: var(--space-2); flex-wrap: wrap; }
  .mark { display: grid; flex: none; place-items: center; width: 56px; height: 56px; border-radius: 50%; background: var(--ok-soft); color: var(--ok); animation: mark var(--duration-slow) var(--ease-spring) backwards; }
  @keyframes mark { from { transform: scale(0.6); opacity: 0; } }
  @keyframes welcome { from { opacity: 0; transform: scale(0.97); } }
  .host-address {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-width: 0;
  }
  .who { display: flex; flex-wrap: wrap; align-items: baseline; gap: 0 var(--space-3); min-width: 0; overflow-wrap: anywhere; }
  .host-address bdi { font-weight: var(--weight-semibold); }
  .host-address .num { color: var(--ink-2); }
  .copy { display: inline-flex; flex: none; align-items: center; }
  .requests { display: grid; gap: var(--space-3); list-style: none; padding: 0; margin: 0; }
  .waiting {
    display: grid;
    gap: var(--space-2);
    justify-items: start;
    overflow-wrap: anywhere;
  }
  .waiting strong { font-weight: var(--weight-semibold); }
  .waiting p { color: var(--ink-2); max-width: 46ch; }
  .waiting > :global(.button) { margin-top: var(--space-2); }
  .more { display: grid; margin-block: var(--space-5) calc(-1 * var(--space-2)); border-top: 1px solid var(--line); font-size: var(--text-sm); }
  .more > * + * { border-top: 1px solid var(--line); }
  .more > p { padding-block: var(--space-3); }
  /* What the next device may do holds for the code and the PIN alike, so it stands before both
     and looks like the menu it is. */
  .access summary {
    display: grid;
    grid-template-columns: minmax(0, 7em) minmax(0, 1fr) auto;
    overflow-wrap: anywhere;
    align-items: center;
    gap: 0 var(--space-3);
    padding: var(--space-2) var(--space-4);
    border-radius: var(--radius);
    background: var(--sunken);
    color: var(--ink-2);
  }
  .access summary:hover { background: var(--control); }
  .access summary::after { margin-inline-start: 0; }
  .access summary strong { color: var(--ink); font-weight: var(--weight-semibold); }
  .alternatives[open] { padding-block-end: var(--space-4); }
  .access[open] summary { margin-block-end: var(--space-4); }
  .alternatives > p { margin: var(--space-2) 0 var(--space-4); color: var(--ink-2); }
  .addresses { font-size: var(--text-sm); color: var(--ink-2); }
  @container (max-width: 760px) {
    .room { padding: 0; }
    .ways { grid-template-columns: minmax(0, 1fr); }
    .words :global(.cinema) { gap: var(--space-4); }
    .qr-way { justify-items: center; }
    .welcome { justify-content: flex-start; }
    .next-actions { width: 100%; }
  }
  @container (max-width: 420px) {
    .next-actions > :global(.button) { flex: 1 1 auto; }
  }
  @media (prefers-reduced-motion: reduce) {
    .mark, .welcome { animation: none; }
  }
</style>
