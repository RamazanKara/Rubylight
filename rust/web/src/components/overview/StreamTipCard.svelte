<script lang="ts">
  /**
   * Home's stream tip: one lower bitrate to try for a device that keeps losing pictures, or Undo
   * for the one that was set. Home mounts it only while nothing streams.
   */
  import { onMount } from 'svelte';
  import Button from '../Button.svelte';
  import { api, type StreamTipAnswer, type StreamTipState } from '../../lib/api';
  import { failed } from '../../lib/feedback.svelte';
  import { marked } from '../../lib/format';
  import { mbps, tipChoices, tipNumbers, tipText } from '../../lib/stream-tip';

  let { initial = null }: {
    /** The first state; without it the card asks the host. */
    initial?: StreamTipState | null;
  } = $props();

  let loaded = $state<StreamTipState | null>(null);
  const current = $derived(loaded ?? initial);
  const tip = $derived(current?.tip ?? null);
  const applied = $derived(current?.applied ?? null);
  let why = $state(false);
  let busy = $state<StreamTipAnswer | 'undo' | 'done' | null>(null);
  let heading = $state<HTMLElement>();
  let mounted = false;
  let latest = 0;

  /** The host counts a tip as shown, so it is asked only while someone can see it. */
  async function load() {
    if (busy || document.visibilityState !== 'visible') return;
    const id = ++latest;
    try {
      const next = await marked(() => api.streamTip.get());
      if (mounted && id === latest) loaded = next;
    } catch {
      // No tip is nothing to report: a host that cannot be reached is named above.
    }
  }

  async function act(what: StreamTipAnswer | 'undo' | 'done') {
    latest++;
    busy = what;
    try {
      if (what === 'undo' || what === 'done') loaded = await api.streamTip[what]();
      else if (tip) loaded = await api.streamTip.answer(tip.id, what);
      why = false;
      // The pressed button is gone: keep the keyboard's place on the card.
      heading?.focus();
      busy = null;
    } catch (failure) {
      failed(what === 'undo' ? 'The change could not be undone' : 'The answer could not be saved', failure);
      busy = null;
      // The host knows what still stands.
      void load();
    }
  }

  onMount(() => {
    mounted = true;
    if (!initial) void load();
    const visible = () => void load();
    document.addEventListener('visibilitychange', visible);
    return () => {
      mounted = false;
      document.removeEventListener('visibilitychange', visible);
    };
  });
</script>

{#if tip || applied}
  <section class="tip" aria-labelledby="stream-tip-title">
    <h2 id="stream-tip-title" tabindex="-1" bind:this={heading}>Stream tip</h2>
    <p role="status">
      {#if tip}{tipText(tip)}{:else if applied}{mbps(applied.kbps)} is set for {applied.device} from the next stream.{/if}
    </p>
    <div class="actions">
      {#if tip}
        {#each tipChoices(tip) as choice, index (choice.answer)}
          <Button variant={index ? 'secondary' : 'primary'} busy={busy === choice.answer} disabled={Boolean(busy)}
            onclick={() => act(choice.answer)}>{choice.label}</Button>
        {/each}
        <Button variant="ghost" expanded={why} controls={why ? 'stream-tip-why' : undefined} onclick={() => (why = !why)}>Why?</Button>
      {:else}
        <Button variant="primary" busy={busy === 'done'} disabled={Boolean(busy)} onclick={() => act('done')}>OK</Button>
        <Button busy={busy === 'undo'} disabled={Boolean(busy)} onclick={() => act('undo')}>Undo</Button>
      {/if}
    </div>
    {#if tip && why}
      <div id="stream-tip-why" class="why">
        <h3>Why this tip?</h3>
        <ul>{#each tipNumbers(tip) as line}<li>{line}</li>{/each}</ul>
        <p>Measured by this PC from what the device reported. Nothing was sent anywhere.</p>
        {#if !tip.missed}
          <p>The change sets a bitrate limit for {tip.device} from the next stream. After a few more evenings, Rubylight checks whether it helped.</p>
        {/if}
      </div>
    {/if}
  </section>
{/if}

<style>
  .tip {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    min-width: 0;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    overflow-wrap: anywhere;
  }
  h2 {
    font-size: var(--text);
    letter-spacing: var(--tracking-tight);
  }
  h3 {
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .why {
    display: grid;
    justify-items: start;
    gap: var(--space-2);
    padding-top: var(--space-3);
    border-top: 1px solid var(--line);
    color: var(--ink-2);
    font-size: var(--text-sm);
  }
  ul {
    margin: 0;
    padding-inline-start: var(--space-4);
  }
  @media (max-width: 520px) {
    /* Full-width buttons are easier to hit with a thumb. */
    .actions {
      display: grid;
    }
  }
</style>
