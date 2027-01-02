<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import Button from '../Button.svelte';
  import { includesBrowser, voiceChoices, type PlaybackApp } from './voice-apps';

  let { id, defaults, items, label, onchange, describedby }: {
    id: string;
    defaults: string[];
    items: string[];
    label: string;
    onchange: (value: string[]) => void;
    describedby?: string;
  } = $props();

  let playing = $state<PlaybackApp[]>([]);
  let busy = $state(false);
  let failed = $state(false);
  // A saved choice stays removable when the program is no longer playing.
  const choices = $derived(voiceChoices(defaults, items, playing));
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
  {#if includesBrowser(items)}
    <p class="hint" role="status">Choosing a browser includes every tab.</p>
  {/if}
  {#each choices as app (app.id)}
    <label>
      <input
        type="checkbox"
        checked={items.includes(app.id)}
        onchange={(event) => onchange(event.currentTarget.checked ? [...items, app.id] : items.filter(item => item !== app.id))}
      />
      <span>{app.name}{#if app.detail} <small>{app.detail}</small>{/if}</span>
      {#if !app.running && !busy && !failed}<small class="status">Not running</small>{/if}
    </label>
  {/each}
  <div class="refresh">
    <span role="status">
      {#if failed}Could not list apps playing sound.{/if}
    </span>
    <Button {busy} onclick={refresh}>Refresh</Button>
  </div>
</div>

<style>
  label, .refresh { display: flex; align-items: center; gap: var(--space-2); min-height: 44px; }
  .hint { margin: 0; color: var(--muted); }
  small { font-size: var(--text-sm); color: var(--muted); }
  .status { margin-inline-start: auto; text-align: end; }
  label { cursor: pointer; overflow-wrap: anywhere; }
  input { width: 18px; height: 18px; flex-shrink: 0; accent-color: var(--accent); }
  .refresh { color: var(--muted); justify-content: space-between; flex-wrap: wrap; }
</style>
