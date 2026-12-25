<script lang="ts">
  import { flip } from 'svelte/animate';
  import { lasting, leave } from '../lib/design/reveal';
  import { dismiss, overflow, pauseToast, resumeToast, toasts } from '../lib/feedback.svelte';
  import Icon from './Icon.svelte';

  let stack: HTMLElement;
</script>

<div class="toasts" bind:this={stack}>
  {#each toasts as toast (toast.id)}
    <!-- Danger is assertive and never times out; the rest announce politely and pause while read. -->
    <div
      class="toast {toast.tone}"
      out:leave
      animate:flip={{ duration: () => lasting(stack, '--duration-base') }}
      role={toast.tone === 'danger' ? 'alert' : 'status'}
      aria-live={toast.tone === 'danger' ? undefined : 'polite'}
      onpointerenter={() => pauseToast(toast.id)}
      onpointerleave={() => resumeToast(toast.id)}
      onfocusin={() => pauseToast(toast.id)}
      onfocusout={() => resumeToast(toast.id)}
    >
      <span>{toast.message}</span>
      {#if toast.count > 1}<span class="count" aria-label={`Repeated ${toast.count} times`}>×{toast.count}</span>{/if}
      <button aria-label="Dismiss" onclick={() => dismiss(toast.id)}><Icon name="x" size={14} /></button>
    </div>
  {/each}
  {#if overflow.count > 0}
    <div class="toast more" role="status"><span>+{overflow.count} more</span></div>
  {/if}
</div>

<style>
  .toasts {
    position: fixed;
    inset-inline-end: var(--space-4);
    inset-block-end: calc(var(--space-4) + var(--dock-space, 0px));
    display: grid;
    gap: var(--space-2);
    z-index: var(--z-toast);
    width: min(380px, calc(100vw - 32px));
  }
  .toast {
    display: flex;
    gap: var(--space-3);
    align-items: flex-start;
    justify-content: space-between;
    padding: var(--space-3) var(--space-3) var(--space-3) var(--space-4);
    border: 1px solid transparent;
    border-radius: var(--radius);
    background: var(--panel-raised);
    box-shadow: var(--edge), var(--shadow-pop);
    font-size: var(--text-sm);
  }
  /* The tone is a dot before the words, on the first line. */
  .toast::before {
    content: '';
    flex: none;
    width: 8px;
    height: 8px;
    margin-top: calc((var(--text-sm) * 1.5 - 8px) / 2);
    border-radius: 50%;
    background: var(--ink-2);
  }
  .ok::before {
    background: var(--ok);
  }
  .warn::before {
    background: var(--warn);
  }
  .danger::before {
    background: var(--danger);
  }
  .more::before {
    display: none;
  }
  .toast > span:first-child {
    flex: 1;
    min-width: 0;
  }
  .count {
    flex: none;
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--muted);
  }
  .more {
    color: var(--muted);
  }
  button {
    flex: none;
    border: 0;
    background: none;
    color: var(--muted);
    cursor: pointer;
    padding: 0;
    /* A full target centred on the first line, without making a short toast tall. */
    margin-block: calc((var(--text-sm) * 1.5 - var(--control-height)) / 2);
    margin-inline-end: calc(-1 * var(--space-3));
    transition: color var(--duration-fast) var(--ease-standard);
  }
  button:hover {
    color: var(--ink);
  }
</style>
