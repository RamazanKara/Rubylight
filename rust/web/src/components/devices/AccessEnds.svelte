<script lang="ts">
  import type { AccessDuration } from '../../lib/api';
  import { when } from '../../lib/format';

  const uid = $props.id();
  let { value = $bindable('never'), end, ended }: {
    value?: AccessDuration | 'current';
    end?: number;
    ended?: boolean;
  } = $props();
</script>

<div>
  <label for={uid}>Access ends</label>
  <select id={uid} class="select" bind:value>
    {#if ended}<option value="current">Access ended</option>
    {:else if end}<option value="current">{when(end)}</option>{/if}
    <option value="never">Never</option>
    <option value="4h">In 4 hours</option>
    <option value="1d">In 1 day</option>
    <option value="7d">In 7 days</option>
  </select>
</div>

<style>
  div {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-width: 0;
    padding-inline-start: var(--space-4);
    border-radius: var(--radius);
    background: var(--sunken);
    color: var(--ink-2);
  }
  div:hover { background: var(--control); }
  label { flex: 0 1 7em; min-width: 0; overflow-wrap: anywhere; }
  select.select {
    flex: 1 1 6em;
    min-width: 0;
    max-width: none;
    padding-inline-start: 0;
    color: var(--ink);
    font-weight: var(--weight-semibold);
  }
  select.select, select.select:hover:not(:disabled) { background-color: transparent; }
  option { color: var(--ink); background: var(--field); }
</style>
