<script lang="ts">
  import { linuxHost } from '../../lib/platform';
  import Button from '../Button.svelte';
  import Dialog from '../Dialog.svelte';
  import WorkSection from './WorkSection.svelte';
  import {
    PERIPHERAL_CLASS_LABELS,
    type WorkstationDisplay,
    type WorkstationPeripheral,
  } from '../../lib/workstations';

  let {
    displays = [],
    peripherals = [],
    generation = null,
    disabled = false,
    busyKey = '',
    ondetach,
    onrevoke,
  }: {
    displays?: WorkstationDisplay[];
    peripherals?: WorkstationPeripheral[];
    generation?: number | null;
    disabled?: boolean;
    busyKey?: string;
    ondetach: (item: WorkstationPeripheral) => Promise<void> | void;
    onrevoke: (item: WorkstationPeripheral) => Promise<void> | void;
  } = $props();

  let pendingRevoke = $state<WorkstationPeripheral | null>(null);
  const canAct = $derived(generation !== null && !disabled && busyKey === '');

  const summaryMeta = $derived.by(() => {
    const parts: string[] = [];
    parts.push(`${displays.length} ${displays.length === 1 ? 'display' : 'displays'}`);
    parts.push(`${peripherals.length} ${peripherals.length === 1 ? 'peripheral' : 'peripherals'}`);
    return parts.join(' · ');
  });

  function orientationLabel(orientation?: WorkstationDisplay['orientation']): string {
    switch (orientation) {
      case 'portrait':
        return 'Portrait';
      case 'landscape_flipped':
        return 'Landscape (flipped)';
      case 'portrait_flipped':
        return 'Portrait (flipped)';
      case 'landscape':
        return 'Landscape';
      default:
        return '';
    }
  }

  async function confirmRevoke() {
    const target = pendingRevoke;
    if (!target) return;
    pendingRevoke = null;
    await onrevoke(target);
  }
</script>

<WorkSection title="Displays and peripherals" meta={summaryMeta}>
  <div class="sections">
    <div class="block">
      <h3>Second desktop display layout</h3>
      {#if displays.length === 0}
        <p class="empty">No second desktop displays are currently active.</p>
      {:else}
        <ul class="items">
          {#each displays as display (display.id)}
            <li class="display-item">
              <strong class="name">{display.label}</strong>
              <p class="meta num">
                {display.width} × {display.height}
                {#if display.refresh_hz} · {Math.round(display.refresh_hz)} Hz{/if}
                {#if display.scale_percent} · {Math.round(display.scale_percent)}% scale{/if}
                {#if display.orientation} · {orientationLabel(display.orientation)}{/if}
                {#if display.primary} · Primary{/if}
                {#if display.virtual} · Virtual{/if}
              </p>
            </li>
          {/each}
        </ul>
      {/if}
    </div>

    <div class="block">
      <h3>Attached second desktop peripherals</h3>
      <p class="intro">
        Peripherals are scoped strictly to the second desktop session. Detach ends the live attachment; Revoke also removes the device’s saved permission for that class.
      </p>
      {#if peripherals.length === 0}
        <p class="empty">{linuxHost ? 'No peripherals attached.' : 'No audio, camera, printer, USB, drawing tablet or security key peripherals are currently attached.'}</p>
      {:else}
        <ul class="items">
          {#each peripherals as item (item.id)}
            <li class="peripheral-item">
              <div class="peripheral-info">
                <strong class="name">{item.label}</strong>
                <p class="meta">
                  {#if item.device_name}
                    From <bdi>{item.device_name}</bdi>
                  {:else}
                    Attached to the device in control
                  {/if}
                  · {PERIPHERAL_CLASS_LABELS[item.kind]}
                  {#if item.direction} · {item.direction}{/if}
                  {#if item.active}
                    <span class="live">·&nbsp;{item.kind === 'microphone' || item.kind === 'webcam' ? 'Recording / live' : 'Active'}</span>
                  {/if}
                </p>
              </div>
              <div class="peripheral-actions">
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={!canAct}
                  busy={busyKey === `detach:${item.id}`}
                  onclick={() => void ondetach(item)}
                >
                  Detach
                </Button>
                <Button
                  size="sm"
                  variant="danger"
                  disabled={!canAct}
                  busy={busyKey === `revoke:${item.id}`}
                  onclick={() => (pendingRevoke = item)}
                >
                  Revoke access
                </Button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  </div>
</WorkSection>

<Dialog
  open={pendingRevoke !== null}
  title={pendingRevoke ? `Revoke ${PERIPHERAL_CLASS_LABELS[pendingRevoke.kind]} access?` : ''}
  description="Immediately detaches this peripheral class from the private desktop and removes the saved permission so it cannot reattach without re-granting."
  dismissible={busyKey === ''}
  onclose={() => { if (busyKey === '') pendingRevoke = null; }}
>
  {#if pendingRevoke}
    <p class="dialog-note">
      Target: <strong>{pendingRevoke.label}</strong>
      {#if pendingRevoke.device_name} ({pendingRevoke.device_name}){/if}
    </p>
  {/if}
  {#snippet actions()}
    <Button variant="secondary" disabled={busyKey !== ''} onclick={() => (pendingRevoke = null)}>Cancel</Button>
    <Button variant="danger" busy={pendingRevoke !== null && busyKey === `revoke:${pendingRevoke.id}`} onclick={() => void confirmRevoke()}>
      Detach and revoke
    </Button>
  {/snippet}
</Dialog>

<style>
  .sections {
    display: grid;
    gap: var(--space-5);
  }
  .block {
    display: grid;
    gap: var(--space-1);
    min-width: 0;
  }
  h3 {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--ink);
  }
  .intro,
  .empty {
    font-size: var(--text-sm);
    color: var(--muted);
    max-width: 70ch;
  }
  .items {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .display-item,
  .peripheral-item {
    padding-block: var(--space-3);
    min-width: 0;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  .display-item {
    display: grid;
    gap: 2px;
  }
  .name {
    font-size: var(--text-sm);
  }
  .live {
    color: var(--warn);
  }
  .meta {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .peripheral-item {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
  }
  .peripheral-info {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .peripheral-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .dialog-note {
    font-size: var(--text-sm);
    color: var(--ink-2);
  }
</style>
