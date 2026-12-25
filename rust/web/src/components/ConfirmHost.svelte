<script lang="ts">
  import { dialog } from '../lib/feedback.svelte';
  import { leave } from '../lib/design/reveal';
  import Button from './Button.svelte';

  let element = $state<HTMLDialogElement>();

  $effect(() => {
    if (dialog.current && element && !element.open) element.showModal();
    if (!dialog.current && element?.open) element.close();
  });
</script>

<dialog
  bind:this={element}
  inert={!dialog.current}
  oncancel={(event) => {
    event.preventDefault();
    dialog.current?.resolve(false);
  }}
  onclose={(event) => {
    // close() queues its event. A second Back can reopen this dialog first.
    if (!event.currentTarget.open) dialog.current?.resolve(false);
  }}
  aria-labelledby="confirm-title"
>
  {#if dialog.current}
    <!-- Svelte holds the question as it was while it leaves. -->
    <div out:leave>
      <h2 id="confirm-title">{dialog.current.title}</h2>
      <p>{dialog.current.message}</p>
      <div class="buttons">
        <Button onclick={() => dialog.current?.resolve(false)}>Cancel</Button>
        <Button variant={dialog.current.danger ? 'danger' : 'primary'} onclick={() => dialog.current?.resolve(true)}>
          {dialog.current.confirm}
        </Button>
      </div>
    </div>
  {/if}
</dialog>

<style>
  dialog {
    /* The same sheet as Dialog. Transparent, not absent: forced colours draw it. */
    border: 1px solid transparent;
    border-radius: var(--radius-xl);
    background: var(--panel-raised);
    color: var(--ink);
    padding: var(--space-5);
    width: min(440px, calc(100vw - 32px));
    box-shadow: var(--edge), var(--shadow-pop);
    /* It opens and closes as Dialog does. */
    opacity: 0;
    pointer-events: none;
    transition:
      opacity var(--duration-fast) var(--ease-standard),
      overlay var(--duration-fast) allow-discrete,
      display var(--duration-fast) allow-discrete;
  }
  dialog[open] {
    opacity: 1;
    pointer-events: auto;
    transition: none;
    animation:
      appear var(--duration-fast) var(--ease-enter),
      enter var(--duration-settle) var(--ease-settle);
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
  p {
    margin: var(--space-3) 0 var(--space-5);
    color: var(--ink-2);
    white-space: pre-line;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
</style>
