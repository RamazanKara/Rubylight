<script lang="ts">
  // A modal dialog on the native <dialog>: the browser traps focus, Escape
  // closes it and focus returns to the control that opened it.
  import type { Snippet } from 'svelte';
  import { leave } from '../lib/design/reveal';

  let {
    open = $bindable(false),
    title,
    description,
    size = 'md',
    dismissible = true,
    over,
    instant = false,
    onclose,
    children,
    actions,
  }: {
    open?: boolean;
    title: string;
    description?: string;
    size?: 'sm' | 'md' | 'lg';
    /** Escape and a click on the backdrop close it. Off while something is saving. */
    dismissible?: boolean;
    /** Lies over this control instead of in the middle, its first field exactly in the control's place. */
    over?: DOMRect;
    /** Gone in the same frame it closes: for what somebody may lose the right to see. */
    instant?: boolean;
    onclose?: () => void;
    children?: Snippet;
    /** Buttons at the bottom, primary last. */
    actions?: Snippet;
  } = $props();

  const id = $props.id();
  let element = $state<HTMLDialogElement>();

  $effect(() => {
    if (!element) return;
    if (open && !element.open) element.showModal();
    if (!open && element.open) element.close();
  });

  function dismiss() {
    if (!open) return;
    open = false;
    element?.close();
    onclose?.();
  }
  function cancel(event: Event) {
    // Keep the bound state in step with Escape even if a keyboard shortcut
    // reopens the dialog before the browser delivers its queued close event.
    event.preventDefault();
    if (dismissible) dismiss();
  }
  function backdrop(event: MouseEvent) {
    if (dismissible && event.target === element) dismiss();
  }
</script>

<dialog
  bind:this={element}
  class={size}
  class:over
  class:instant
  inert={!open}
  style:--over-left={over && `${over.left}px`}
  style:--over-middle={over && `${over.top + over.height / 2}px`}
  aria-labelledby="{id}-title"
  aria-describedby={description ? `${id}-description` : undefined}
  oncancel={cancel}
  onclose={(event) => {
    if (!event.currentTarget.open) dismiss();
  }}
  onclick={backdrop}
>
  {#if open}
    <!-- Svelte holds the content as it was while it leaves, so whoever opened the dialog can clear its data at once. -->
    <div class="content" out:leave={{ instant }}>
      <header class:visually-hidden={over}>
        <h2 id="{id}-title">{title}</h2>
        {#if description}<p id="{id}-description">{description}</p>{/if}
      </header>
      {#if children}<div class="body">{@render children()}</div>{/if}
      {#if actions}<div class="actions">{@render actions()}</div>{/if}
    </div>
  {/if}
</dialog>

<style>
  dialog {
    width: min(var(--dialog-width), calc(100vw - var(--space-6)));
    max-height: calc(100dvh - var(--space-7));
    padding: 0;
    border: 1px solid transparent;
    border-radius: var(--radius-xl);
    background: var(--panel-raised);
    color: var(--ink);
    box-shadow: var(--edge), var(--shadow-pop);
    /* It closes at once for the keyboard and the pointer; what is seen of it fades. */
    opacity: 0;
    pointer-events: none;
    transition:
      opacity var(--duration-fast) var(--ease-standard),
      overlay var(--duration-fast) allow-discrete,
      display var(--duration-fast) allow-discrete;
  }
  .sm {
    --dialog-width: 400px;
  }
  .md {
    --dialog-width: 520px;
  }
  .lg {
    --dialog-width: 760px;
  }
  dialog[open] {
    opacity: 1;
    pointer-events: auto;
    transition: none;
    animation:
      appear var(--duration-fast) var(--ease-enter),
      enter var(--duration-settle) var(--ease-settle);
  }
  .instant,
  .instant::backdrop {
    transition: none;
  }
  dialog::backdrop {
    background: var(--scrim);
    opacity: 0;
    transition:
      opacity var(--duration-fast) var(--ease-standard),
      overlay var(--duration-fast) allow-discrete,
      display var(--duration-fast) allow-discrete;
  }
  dialog[open]::backdrop {
    opacity: 1;
  }
  .content {
    display: grid;
    gap: var(--space-4);
    padding: var(--space-5);
  }
  h2 {
    font-size: var(--text-lg);
    letter-spacing: var(--tracking-tight);
    text-wrap: balance;
  }
  header p {
    margin-top: var(--space-2);
    color: var(--ink-2);
    white-space: pre-line;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    flex-wrap: wrap;
    gap: var(--space-2);
    padding-top: var(--space-1);
  }
  /* No title in view and no movement: the field stands where the control was from the first frame. */
  .over {
    --rim: calc(var(--space-2) + 1px);
    --over-width: min(var(--dialog-width), 100%);
    --over-top: max(0px, var(--over-middle) - var(--control-height) / 2 - var(--rim));
    width: var(--over-width);
    /* The browser's own limit leaves a strip free at the right, where a phone's Search button is. */
    max-width: none;
    max-height: calc(100% - var(--over-top));
    margin: 0;
    left: clamp(0px, var(--over-left) - var(--rim), 100% - var(--over-width));
    top: var(--over-top);
  }
  .over[open] {
    animation-name: appear;
  }
  .over .content {
    padding: var(--space-2);
  }
  @keyframes appear {
    from {
      opacity: 0;
    }
  }
  @keyframes enter {
    from {
      transform: translateY(8px) scale(0.96);
    }
  }
</style>
