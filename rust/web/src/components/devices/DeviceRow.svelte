<script lang="ts">
  import type { Snippet } from 'svelte';

  let { mark, on = false, short = false, children, action, menu }: {
    /** A letter or an icon in the tile. */
    mark: Snippet;
    /** The tile is lit: this device is in use. */
    on?: boolean;
    /** A name and one line: everything stands on one middle. */
    short?: boolean;
    children: Snippet;
    /** The row's one control: a button that fills its column, or a switch at the column's end. */
    action?: Snippet;
    menu: Snippet;
  } = $props();
</script>

<!-- A row of a list on Devices. Every list has the same columns: the tile, the words, one control of one
     width, and the menu. On a phone the control and the menu go under the words, in every row. -->
<div class="device" class:short>
  <span class="avatar" class:connected={on} aria-hidden="true">{@render mark()}</span>
  <div class="identity">{@render children()}</div>
  <div class="actions">
    <div class="act">{@render action?.()}</div>
    {@render menu()}
  </div>
</div>

<style>
  .avatar {
    flex: none;
    display: grid;
    place-items: center;
    width: var(--control-height);
    height: var(--control-height);
    border-radius: var(--radius);
    background: var(--control);
    color: var(--ink-2);
    font-family: var(--font-display);
    font-size: var(--text-md);
    font-weight: var(--weight-bold);
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      border-color var(--duration-fast) var(--ease-standard),
      color var(--duration-fast) var(--ease-standard);
  }
  .avatar.connected {
    background: var(--ok-soft);
    color: var(--ok);
  }
  .device {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: start;
    gap: var(--space-3) var(--space-4);
    padding: var(--space-4) var(--inset);
  }
  .short { align-items: center; }
  .identity {
    display: grid;
    gap: var(--space-1);
    min-width: 0;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .act {
    display: flex;
    justify-content: flex-end;
    /* The longest word of any row's button in any language, with its icon. */
    width: 9rem;
  }
  .act > :global(.button) { flex: 1; }
  .actions:has(.act > :global(.button + .button)) { align-items: flex-end; }
  .act:has(> :global(.button + .button)) {
    display: grid;
    gap: var(--space-2);
    grid-template-columns: minmax(0, 1fr);
  }
  .act:has(> :global(.button + .button)) > :global(.button:first-child) {
    padding-inline: var(--space-2);
  }
  @media (max-width: 600px) {
    .device { column-gap: var(--space-3); }
    /* Under the name, lined up with it rather than with the tile. */
    .actions { grid-column: 2; }
    .act { justify-content: flex-start; }
    .act:has(> :global(.button + .button)) {
      flex: 1;
      min-width: 0;
      max-width: calc(18rem + var(--space-2));
      grid-template-columns: repeat(auto-fit, minmax(min(9rem, 100%), 1fr));
    }
  }
</style>
