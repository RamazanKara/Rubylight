<script lang="ts">
  /**
   * The browser desktop's button. It draws like components/Button.svelte, which brings the
   * console's router and so has no place in this bundle (WorkBrowser.test.mjs keeps it out).
   */
  import type { Snippet } from 'svelte';
  import Icon, { type IconName } from '../components/Icon.svelte';

  let {
    variant = 'secondary',
    type = 'button',
    form,
    icon,
    label,
    href,
    download,
    disabled = false,
    busy = false,
    onclick,
    children,
  }: {
    variant?: 'primary' | 'secondary' | 'danger' | 'ghost';
    type?: 'button' | 'submit';
    /** The form a submit button outside it belongs to. */
    form?: string;
    icon?: IconName;
    /** The words of a button that shows only its icon. */
    label?: string;
    /** A file kept in this page (`blob:`), saved under `download`. */
    href?: string;
    download?: string;
    disabled?: boolean;
    busy?: boolean;
    onclick?: (event: MouseEvent) => void;
    children?: Snippet;
  } = $props();
</script>

{#if href}
  <a class="button {variant}" class:bare={!children} {href} {download} aria-label={label} title={label}>
    {#if icon}<Icon name={icon} size={17} />{/if}
    {@render children?.()}
  </a>
{:else}
  <button
    class="button {variant}"
    class:bare={!children}
    {type}
    {form}
    disabled={disabled || busy}
    aria-busy={busy || undefined}
    aria-label={label}
    title={label}
    {onclick}
  >
    {#if icon}<Icon name={icon} size={17} />{/if}
    {@render children?.()}
  </button>
{/if}

<style>
  .button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
    max-width: 100%;
    min-width: var(--control-height);
    min-height: var(--control-height);
    padding: var(--space-2) calc(var(--space-4) + 2px);
    /* Transparent, not absent: forced colours draw it. */
    border: 1px solid transparent;
    border-radius: var(--radius);
    background: var(--control);
    color: var(--ink);
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    line-height: 1.3;
    overflow-wrap: break-word;
    text-align: center;
    text-decoration: none;
    cursor: pointer;
    transition:
      background var(--duration-fast) var(--ease-standard),
      color var(--duration-fast) var(--ease-standard),
      opacity var(--duration-settle) var(--ease-standard);
  }
  .bare {
    flex: none;
    padding: 0;
  }
  .button:active:not(:disabled) {
    opacity: var(--press-opacity);
    transition-duration: 0s;
  }
  .button:hover:not(:disabled) {
    background: var(--control-hover);
  }
  .primary {
    background: var(--accent);
    color: var(--accent-ink);
  }
  .primary:hover:not(:disabled) {
    background: var(--accent-strong);
  }
  .danger {
    color: var(--danger);
  }
  .danger:hover:not(:disabled) {
    background: var(--danger-soft);
  }
  .ghost {
    background: transparent;
    color: var(--ink-2);
  }
  .ghost:hover:not(:disabled) {
    background: var(--sunken);
    color: var(--ink);
  }
  .button:disabled:not([aria-busy='true']) {
    background: var(--sunken);
    color: var(--muted);
    cursor: not-allowed;
  }
  .ghost:disabled:not([aria-busy='true']) {
    background: transparent;
  }
  .button[aria-busy='true'] {
    opacity: 0.85;
    cursor: progress;
  }
</style>
