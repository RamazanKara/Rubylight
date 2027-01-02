<script lang="ts">
  import FailureText from '../components/FailureText.svelte';
  import { macHost } from '../lib/platform';
  import { onMount, tick } from 'svelte';
  import Icon from '../components/Icon.svelte';
  import { refreshMetadata, session } from '../lib/session.svelte';
  import Badge from '../components/Badge.svelte';
  import StatusPill from '../components/StatusPill.svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Panel from '../components/Panel.svelte';
  import ClientAgent from '../components/devices/ClientAgent.svelte';
  import DeviceEditor from '../components/devices/DeviceEditor.svelte';
  import PairPanel from '../components/devices/PairPanel.svelte';
  import { hasPairingAddress } from '../components/devices/pairLink';
  import DeviceRow from '../components/devices/DeviceRow.svelte';
  import RowMenu from '../components/devices/RowMenu.svelte';
  import UsbDevices from '../components/devices/UsbDevices.svelte';
  import { grantedLabels } from '../components/devices/device';
  import { accessLabel, accessSummary } from '../components/devices/access';
  import { api, type Client, type UsbAttachment, type UsbHostState } from '../lib/api';
  import { confirm, failed } from '../lib/feedback.svelte';
  import { poll, when } from '../lib/format';
  import { guardNavigation, link, navigate, query } from '../lib/router.svelte';

  // The list comes first, and no QR code is made until someone wants to pair: by the
  // button, by a link, by a device that asks, or because nothing is paired yet. The
  // panel then stays through the handshake, until it is closed.
  let clients = $state<Client[] | null>(null);
  let heading = $state<HTMLElement>();
  let pairing = $state(false);
  const wanted = $derived(
    Boolean(query('pair')) || session.pending.length > 0 || (query('view') !== 'paired' && clients?.length === 0),
  );
  const pairingOpen = $derived(pairing || wanted);
  $effect(() => {
    if (wanted) pairing = true;
  });

  function closePairing() {
    pairing = false;
    // Still the same page, so nothing unsaved is lost and Back does not open it again.
    if (query('pair')) navigate('/devices', { replace: true, force: true });
    void tick().then(() => heading?.querySelector('button')?.focus());
  }

  /** Pairing is off on this PC: the button turns it on and goes straight to the code. */
  const pairingOff = $derived(session.metadata?.enable_pairing === false);
  let allowing = $state(false);
  async function allowPairing() {
    allowing = true;
    try {
      const restoreQr = hasPairingAddress(session.metadata) && session.metadata?.qr_pairing === false;
      await api.config.patch(restoreQr ? { enable_pairing: true, qr_pairing: true } : { enable_pairing: true });
      await refreshMetadata();
      await showPairing();
    } catch (error) {
      failed('Turning on pairing failed', error, 'danger');
    } finally {
      allowing = false;
    }
  }

  async function showPairing() {
    pairing = true;
    await tick();
    const pin = !pairingOff && (!hasPairingAddress(session.metadata) || session.metadata?.qr_pairing === false);
    document.getElementById(pin ? 'pair-pin' : 'pair-qr')?.focus();
  }

  let loadError = $state('');
  /** Why this PC offers no Sleep PC; null when it does. */
  let sleepUnavailable = $state<string | null>(null);
  /** Why this PC offers no Hibernate PC; null when it does. */
  let hibernateUnavailable = $state<string | null>(null);
  let editing = $state<string | null>(null);
  let editorDirty = $state(false);
  let editorSaving = $state(false);
  /** `action:uuid` of the request in flight. */
  let busy = $state('');
  const acting = $derived(busy !== '' || editorSaving);
  const editedRemoved = $derived(!!editing && !!clients && !clients.some((client) => client.uuid === editing));
  let latestLoad = 0;
  let knownDevices: Set<string> | null = null;
  let usbDevices = $state<UsbAttachment[]>([]);
  let usbError = $state('');
  /** The USB attachment being detached. */
  let usbBusy = $state<number | null>(null);
  let latestUsbLoad = 0;
  /** Where this PC stands with USB devices, and why its last set up failed. */
  let usbHost = $state<UsbHostState | null>(null);
  let usbHostError = $state<string | null>(null);
  let usbRestartMayHelp = $state(false);

  // Its own request and error, so a host without USB forwarding still lists its devices.
  async function loadUsb() {
    if (macHost) return;
    const id = ++latestUsbLoad;
    try {
      const result = await api.usb.list();
      if (id !== latestUsbLoad) return;
      usbDevices = result.devices;
      usbHost = result.state ?? null;
      usbHostError = result.error ?? null;
      usbRestartMayHelp = result.restart_may_help ?? false;
      usbError = '';
    } catch (error) {
      if (id === latestUsbLoad) usbError = error instanceof Error ? error.message : String(error);
    }
  }

  /** Set up and the switch: turning USB on again is the same press, without an installation. */
  async function switchUsb(on: boolean) {
    await run('usb', () => (on ? api.usb.setUp() : api.config.patch({ usb_forwarding: false })),
      on ? 'USB devices could not be set up' : 'USB devices could not be turned off');
    await loadUsb();
  }

  async function detachUsb(device: UsbAttachment) {
    if (usbBusy !== null) return;
    usbBusy = device.id;
    try {
      await api.usb.detach(device.id);
    } catch (error) {
      failed(`Detaching ${device.name} failed`, error);
    } finally {
      try {
        await loadUsb();
      } finally {
        usbBusy = null;
      }
    }
  }

  async function load() {
    // A poll that started before a save must not put the old values back.
    const id = ++latestLoad;
    try {
      const result = await api.clients.list();
      const list = result.clients;
      if (id !== latestLoad) return;
      const known = knownDevices;
      if (known && (known.size !== list.length || list.some(client => !known.has(client.uuid)))) {
        void refreshMetadata().catch(() => {});
      }
      knownDevices = new Set(list.map(client => client.uuid));
      clients = list;
      sleepUnavailable = result.sleep_unavailable ?? null;
      hibernateUnavailable = result.hibernate_unavailable ?? null;
      loadError = '';
      // A device removed elsewhere closes its editor, unless it holds unsaved changes.
      if (editing && !editorDirty && !list.some((client) => client.uuid === editing)) closeEditor();
    } catch (error) {
      if (id === latestLoad) loadError = error instanceof Error ? error.message : String(error);
    }
  }

  onMount(() => poll(() => Promise.all([load(), loadUsb()]), 5000));

  $effect(() => {
    if (!editorDirty) return;
    const warn = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener('beforeunload', warn);
    const unguard = guardNavigation(() => confirm({
      title: 'Discard changes?',
      message: 'The changes you made to this device are not saved.',
      confirm: 'Discard',
    }));
    return () => {
      window.removeEventListener('beforeunload', warn);
      unguard();
    };
  });

  function closeEditor() {
    editing = null;
    editorDirty = false;
  }

  async function toggleEditor(uuid: string) {
    if (acting) return;
    if (
      editorDirty &&
      !(await confirm({
        title: 'Discard changes?',
        message: 'The changes you made to this device are not saved.',
        confirm: 'Discard',
      }))
    )
      return;
    const open = editing !== uuid;
    closeEditor();
    if (open) editing = uuid;
  }

  /** A confirmed menu action closes its menu; focus goes to the menu's summary. The
   *  confirm dialog may still be handing focus back to the now hidden item, so wait. */
  function closeMenus() {
    for (const node of document.querySelectorAll<HTMLDetailsElement>('details.more[open]')) {
      node.open = false;
      setTimeout(() => {
        const active = document.activeElement;
        if (!active || active === document.body || node.contains(active)) node.querySelector('summary')?.focus();
      });
    }
  }

  async function run(key: string, action: () => Promise<unknown>, failure: string) {
    if (acting) return;
    const at = clients?.findIndex((client) => key.endsWith(`:${client.uuid}`)) ?? -1;
    closeMenus();
    busy = key;
    try {
      await action();
    } catch (error) {
      failed(failure, error);
    } finally {
      // The list catches up before the actions unlock; the request timeout
      // bounds that wait, so a host that stops answering cannot keep them locked.
      try {
        await load();
      } finally {
        busy = '';
        void focusRow(at);
      }
    }
  }
  /** The button pressed is gone with its menu or its device: the keyboard goes on at the row in its place. */
  async function focusRow(at: number) {
    await tick();
    if (document.activeElement !== document.body) return;
    const rows = document.querySelectorAll<HTMLElement>('#paired-devices .device');
    const row = at < 0 ? undefined : rows[Math.min(at, rows.length - 1)];
    const target = row?.querySelector<HTMLElement>('.actions button') ?? heading?.querySelector('button') ?? document.querySelector('main');
    target?.focus({ preventScroll: true });
  }

  async function disconnect(client: Client) {
    if (acting) return;
    const ok = await confirm({
      title: `Leave on ${client.name}?`,
      message: 'Its stream ends now. The device stays paired and can connect again.',
      confirm: 'Leave',
    });
    if (ok) {
      await run(`disconnect:${client.uuid}`, () => api.clients.disconnect(client.uuid), 'Could not leave the stream.');
    }
  }

  async function unpair(client: Client) {
    if (acting) return;
    const ok = await confirm({
      title: `Unpair ${client.name}?`,
      message: 'It is disconnected and removed. The device must pair again before it can stream.',
      confirm: 'Unpair',
      danger: true,
    });
    if (ok) {
      if (editing === client.uuid) closeEditor();
      await run(`unpair:${client.uuid}`, () => api.clients.unpair(client.uuid), 'Unpairing failed');
    }
  }

  async function unpairAll() {
    if (acting) return;
    const count = clients?.length ?? 0;
    const ok = await confirm({
      title: 'Unpair all devices?',
      message: `${count === 1 ? 'The paired device is' : `All ${count} paired devices are`} disconnected and removed. Each must pair again before it can stream.`,
      confirm: 'Unpair all',
      danger: true,
    });
    if (ok) {
      closeEditor();
      await run('unpair-all', () => api.clients.unpairAll(), 'Unpairing failed');
    }
  }

  /** The device's initial: its name says more than a guessed device kind. */
  const initial = (name: string) => [...name.trim()][0]?.toLocaleUpperCase() ?? '?';

  async function resetNetworkHistory(client: Client) {
    await run(
      `network-reset:${client.uuid}`,
      () => api.clients.resetNetworkHistory(client.uuid),
      'Resetting network history failed',
    );
  }
</script>

{#snippet unpairAllAction()}
<RowMenu>{#snippet label()}Manage{/snippet}<Button variant="danger" size="sm" disabled={acting} busy={busy === 'unpair-all'} onclick={unpairAll}>Unpair all</Button></RowMenu>
{/snippet}

<header class="page-header devices-heading" bind:this={heading}>
  <h1>Devices</h1>
  {#if !pairingOpen && (pairingOff || allowing)}
    <Button variant="primary" icon="plus" busy={allowing} onclick={allowPairing}>Allow pairing</Button>
  {:else if !pairingOpen}
    <Button variant="primary" icon="plus" onclick={showPairing}>Pair a device</Button>
  {:else if clients?.length && !session.pending.length}
    <Button icon="x" onclick={closePairing}>Close pairing</Button>
  {/if}
</header>

<!-- The list polled below tells the pairing panel when a device pairs. -->
{#if pairingOpen}
  <PairPanel {clients} onrefresh={load} />
{/if}

<Panel
  id="paired-devices"
  title="Paired devices"
  actions={clients?.length ? unpairAllAction : undefined}
  flush
>

  {#if loadError}
    <div class="load-error notice danger" role="alert">
      <FailureText title={clients ? 'Could not refresh the list.' : 'Could not load devices.'} detail={loadError} />
      <Button size="sm" onclick={load}>Retry</Button>
    </div>
  {/if}

  {#if editedRemoved}
    <div class="notice warn load-error" role="alert">
      <span>This device is no longer paired, so your unsaved edits cannot be saved.</span>
      <Button size="sm" onclick={closeEditor}>Discard changes</Button>
    </div>
  {/if}
  {#if clients === null}
    {#if !loadError}<p class="placeholder muted">Loading devices…</p>{/if}
  {:else if clients.length === 0}
    <EmptyState icon="devices" title="No paired devices">
      <p>A device shows up here once it pairs.</p>
    </EmptyState>
  {:else}
    <ul class="devices">
      {#each clients as client (client.uuid)}
        {@const open = editing === client.uuid}
        <li class:open>
          <DeviceRow on={client.enabled && client.connected}>
              {#snippet mark()}{initial(client.name)}{/snippet}
              <div class="title">
                <span class="name">{client.name}</span>
                {#if !client.enabled}<StatusPill status="idle" label="Disabled" />
                {:else if client.connected}<StatusPill status="ready" label="Connected" />
                {:else}<StatusPill status="offline" />{/if}
                {#if client.webrtc}<Badge>WebRTC</Badge>{/if}
              </div>
              {#if client.access_ended}
                <p class="permission">Access ended</p>
              {:else if client.enabled}
                {#if client.access_end}<p class="permission">Access ends {when(client.access_end)}</p>{/if}
                <p class="permission">{accessSummary(client.perm)}</p>
              {/if}
              <div class="meta muted">
                <span>Game access · {accessLabel(client.perm)}</span>
                {#if grantedLabels(client.perm)}
                  <details class="access-details"><summary>View permissions<span class="visually-hidden">{` ${client.name}`}</span></summary><span>{grantedLabels(client.perm)}</span></details>
                {/if}
              </div>
              {#if client.network_loss_routes?.length}
                <p class="network-memory muted">
                  This device recently lost video at {[...new Set(client.network_loss_routes.map((route) => route.address))].join(', ')}, so streams there start more gently.
                  This ends within 24 hours. After changing the network, use Reset network history under More.
                </p>
              {/if}
              <ClientAgent {client} />
            {#snippet action()}
              {#if client.access_ended && client.enabled && client.access_duration && client.access_duration !== 'never'}
                <Button size="sm" disabled={acting || editorDirty}
                  busy={busy === `renew:${client.uuid}`}
                  onclick={() => run(`renew:${client.uuid}`, () => api.clients.update({ uuid: client.uuid, access_duration: client.access_duration }), 'Saving the device failed')}>
                  {#if client.access_duration === '1d'}Allow for 1 day{:else if client.access_duration === '7d'}Allow for 7 days{:else}Allow for 4 hours{/if}
                  <span class="visually-hidden"> {client.name}</span>
                </Button>
              {/if}
              <Button size="sm" disabled={acting} icon={open ? 'x' : 'settings'} onclick={() => toggleEditor(client.uuid)}>
                {open ? 'Close' : 'Settings'}<span class="visually-hidden"> {client.name}</span>
              </Button>
            {/snippet}
            {#snippet menu()}
              <RowMenu>
              {#snippet label()}More<span class="visually-hidden"> for {client.name}</span>{/snippet}
              {#if client.network_loss_routes?.length || client.network_pace_links?.length}
                <Button size="sm" disabled={acting} busy={busy === `network-reset:${client.uuid}`} onclick={() => resetNetworkHistory(client)}>
                  Reset network history<span class="visually-hidden"> for {client.name}</span>
                </Button>
              {/if}
              {#if client.connected}
                <Button size="sm" disabled={acting} busy={busy === `disconnect:${client.uuid}`} onclick={() => disconnect(client)}>
                  Leave<span class="visually-hidden"> on {client.name}</span>
                </Button>
              {/if}

              <Button
                size="sm"
                variant="danger"
                disabled={acting}
                busy={busy === `unpair:${client.uuid}`}
                onclick={() => unpair(client)}
              >
                Unpair<span class="visually-hidden"> {client.name}</span>
              </Button>

              </RowMenu>
            {/snippet}
          </DeviceRow>
          {#if open}
            <DeviceEditor {client} {sleepUnavailable} {hibernateUnavailable} bind:dirty={editorDirty} bind:saving={editorSaving} disabled={busy !== ''} onsaved={load} />
          {/if}
        </li>
      {/each}
    </ul>
    <p class="work-link">
      <Icon name="lock" size={16} />
      <span>Second desktop access is separate. <a href="/workstations#device-access" use:link>Review device access in Second desktop</a></span>
    </p>
  {/if}
</Panel>

{#if usbError || usbHost !== null}
  <UsbDevices devices={usbDevices} host={usbHost} hostError={usbHostError} restartMayHelp={usbRestartMayHelp} error={usbError} busy={usbBusy} {acting}
    ondetach={detachUsb} onretry={loadUsb} onswitch={switchUsb} />
{/if}

<style>
  .devices-heading {
    /* As tall with its button as without, so the title keeps its place. */
    min-height: var(--control-height);
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  :global(#paired-devices) { --sticky-offset: calc(var(--bar-height) + var(--space-3)); }
  .permission { color: var(--ink-2); font-size: var(--text-sm); }
  /* A menu reaches past the list's rounded clip while it is open. */
  .devices:has(:global(.more[open])) { overflow: visible; }
  .network-memory {
    margin: var(--space-1) 0 0;
    font-size: var(--text-sm);
    max-width: 65ch;
  }
  .placeholder {
    padding: var(--space-5);
    font-size: var(--text-sm);
  }
  .load-error {
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    margin: var(--space-3) var(--space-5);
  }
  .work-link {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    color: var(--ink-2);
    padding: var(--space-4) var(--inset);
    border-top: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .work-link :global(svg) { align-self: flex-start; margin-block-start: 2px; color: var(--muted); }
  .work-link a { color: var(--ink); font-weight: var(--weight-medium); }
  .devices {
    margin: 0;
    padding: 0;
    list-style: none;
    /* clip, not hidden, so the editor's sticky footer still sticks. */
    overflow: clip;
  }
  .devices > li + li {
    border-top: 1px solid var(--line);
  }
  .title {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .name {
    font-size: var(--text);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }
  /* The preset, and the exact list beside it. A phone gives the list a line of its own. */
  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--space-1) var(--space-4);
    font-size: var(--text-sm);
  }
  .access-details { flex: 1 1 10rem; min-width: 0; }
  .access-details summary {
    display: inline-flex;
    align-items: center;
    min-height: var(--control-height);
    /* A full target that takes no more room than its line. */
    margin-block: calc((20px - var(--control-height)) / 2);
    padding-block: 0;
    cursor: pointer;
    color: var(--muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .access-details summary:hover { color: var(--ink); }
  .access-details span {
    display: block;
    margin-block-start: var(--space-2);
    color: var(--ink-2);
    font-size: var(--text-xs);
    line-height: var(--leading-snug);
    padding-bottom: var(--space-1);
  }
  @media (max-width: 600px) {
    .load-error {
      margin: var(--space-3) var(--space-4);
    }
  }
</style>
