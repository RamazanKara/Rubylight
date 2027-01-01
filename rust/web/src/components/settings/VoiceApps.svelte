<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import Button from '../Button.svelte';

  let { id, items, label, onchange, describedby }: {
    id: string;
    items: string[];
    label: string;
    onchange: (value: string[]) => void;
    describedby?: string;
  } = $props();

  let playing = $state<string[]>([]);
  let busy = $state(false);
  let failed = $state(false);
  // A saved choice stays removable when the program is no longer playing.
  const choices = $derived([...new Set([...playing, ...items])]);
  async function refresh() {
    busy = true;
    failed = false;
    try {
      playing = (await api.config.audioApps()).apps;
    } catch {
      playing = [];
      failed = true;
    } finally {
      busy = false;
    }
  }
  onMount(() => { void refresh(); });
</script>

<div class="setting-rows" {id} role="group" aria-label={label} aria-describedby={describedby}>
  {#each choices as app (app)}
    <label>
      <input
        type="checkbox"
        checked={items.includes(app)}
        onchange={(event) => onchange(event.currentTarget.checked ? [...items, app] : items.filter(item => item !== app))}
      />
      {app.split('|', 1)[0]}
    </label>
  {/each}
  <div class="refresh">
    <span role="status">
      {#if failed}Could not list apps playing sound.{:else if !busy && !playing.length}No apps are playing sound.{/if}
    </span>
    <Button {busy} onclick={refresh}>Refresh</Button>
  </div>
</div>

<style>
  label, .refresh { display: flex; align-items: center; gap: var(--space-2); min-height: 44px; }
  label { cursor: pointer; overflow-wrap: anywhere; }
  input { width: 18px; height: 18px; flex-shrink: 0; accent-color: var(--accent); }
  .refresh { color: var(--muted); justify-content: space-between; flex-wrap: wrap; }
</style>
