<script lang="ts">
  // What is in the way of Work on this PC, in the order to settle it. What only costs an extra
  // stands below it and never looks like a fault of Work itself.
  import { settingLink } from '../../lib/quick-switch';
  import { link } from '../../lib/router.svelte';
  import type { WorkstationObstacle, WorkstationRepairAction } from '../../lib/workstations';
  import Button from '../Button.svelte';
  import Icon from '../Icon.svelte';

  let {
    obstacles,
    disabled = false,
    repairing = false,
    onrepair,
    onsetup,
  }: {
    obstacles: WorkstationObstacle[];
    disabled?: boolean;
    repairing?: boolean;
    onrepair?: (action: WorkstationRepairAction) => void;
    /** Opens the setup on this page. */
    onsetup?: () => void;
  } = $props();

  const blocking = $derived(obstacles.filter((one) => one.blocks));
  const extras = $derived(obstacles.filter((one) => !one.blocks));
  // Only one button is the next thing to do.
  const next = $derived(blocking.find((one) => one.action.repair) ?? null);
</script>

{#snippet rows(list: WorkstationObstacle[])}
  <ul>
    {#each list as one (one.id)}
      {@const repair = one.action.repair}
      <li class:blocks={one.blocks}>
        <span class="mark" aria-hidden="true">
          {#if one.blocks}<Icon name="alert" size={18} />{:else}<span class="ring"></span>{/if}
        </span>
        <div class="words">
          <p class="what">{one.detail}</p>
          {#if !repair && !one.action.open}<p>{one.action.label}</p>{/if}
          {#if one.action.open === 'encoder'}<a href={settingLink('encoder')} use:link>{one.action.label}</a>{/if}
        </div>
        {#if repair && onrepair}
          <div class="act">
            <Button
              size="sm"
              variant={one === next ? 'primary' : 'secondary'}
              disabled={disabled || repairing}
              busy={repairing}
              onclick={() => onrepair(repair)}
            >{one.action.label}</Button>
          </div>
        {:else if one.action.open === 'setup' && onsetup}
          <div class="act">
            <Button size="sm" variant="secondary" {disabled} onclick={onsetup}>{one.action.label}</Button>
          </div>
        {/if}
      </li>
    {/each}
  </ul>
{/snippet}

{#if blocking.length}
  <div class="group">
    <h3>In the way on this PC</h3>
    {@render rows(blocking)}
  </div>
{/if}
{#if extras.length}
  <div class="group">
    <h3>Work opens without these</h3>
    {@render rows(extras)}
  </div>
{/if}

<style>
  .group { padding-block: var(--space-4) var(--space-2); border-top: 1px solid var(--line); }
  h3 { font-size: var(--text-sm); font-weight: var(--weight-semibold); letter-spacing: normal; line-height: var(--leading-snug); }
  ul { list-style: none; margin: 0; padding: 0; }
  li {
    display: grid;
    grid-template-columns: 18px minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--space-1) var(--space-3);
    padding-block: var(--space-3);
    font-size: var(--text-sm);
    line-height: var(--leading-snug);
  }
  li + li { border-top: 1px solid var(--line); }
  .mark { display: grid; place-items: center; height: 21px; color: var(--muted); }
  .blocks .mark { color: var(--danger); }
  .ring { width: 10px; height: 10px; border-radius: 50%; box-shadow: var(--ring-hollow); }
  .words { display: grid; justify-items: start; gap: 2px; min-width: 0; }
  p { max-width: 70ch; color: var(--ink-2); overflow-wrap: anywhere; }
  .what { color: var(--ink); }
  a { display: inline-flex; align-items: center; min-height: var(--control-height); font-weight: var(--weight-medium); }
  .act { min-width: 0; }
  @container (max-width: 560px) {
    li { grid-template-columns: 18px minmax(0, 1fr); align-items: start; }
    .act { grid-column: 2; padding-top: var(--space-1); }
  }
</style>
