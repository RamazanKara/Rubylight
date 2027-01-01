<script lang="ts">
  /**
   * Named display layouts above the interactive display map (choice B):
   * choose a preview or name to load the arrangement into the draft, or press
   * its pencil button to rename or delete without touching the displays.
   */
  import { tick } from 'svelte';
  import Button from '../Button.svelte';
  import Icon from '../Icon.svelte';
  import type { DisplayDevice } from '../../lib/api';
  import type { LayoutBox } from './display-topology';
  import {
    buildSavedLayout,
    deleteSavedLayout,
    layoutNameError,
    MAX_SAVED_DISPLAY_LAYOUTS,
    MAX_SAVED_LAYOUT_NAME_CHARS,
    miniPreview,
    renameSavedLayout,
    resolveSavedLayout,
    snapshotFromDisplays,
    type SavedDisplayLayout,
  } from './saved-layouts';

  let {
    layouts = [],
    displays,
    activeBoxes = null,
    loadError = '',
    loadedId = '',
    disabled = false,
    onload,
    onsave,
  }: {
    layouts?: readonly SavedDisplayLayout[];
    displays: readonly DisplayDevice[] | null;
    activeBoxes?: readonly LayoutBox[] | null;
    loadError?: string;
    loadedId?: string;
    disabled?: boolean;
    onload: (layout: SavedDisplayLayout, boxes: LayoutBox[]) => void;
    onsave: (next: SavedDisplayLayout[]) => Promise<void>;
  } = $props();

  type PanelMode = 'idle' | 'save' | 'rename' | 'delete';
  let mode = $state<PanelMode>('idle');
  let editingId = $state('');
  let nameInput = $state('');
  let saving = $state(false);
  let refusedMessage = $state('');
  let panelError = $state('');
  let nameField = $state<HTMLInputElement>();

  const editingLayout = $derived(layouts.find((layout) => layout.id === editingId) ?? null);
  const canSavePresent = $derived(
    layouts.length < MAX_SAVED_DISPLAY_LAYOUTS && snapshotFromDisplays(displays, activeBoxes) !== null,
  );
  const saveNameProblem = $derived(
    mode === 'save' ? layoutNameError(nameInput, layouts) : '',
  );
  const renameNameProblem = $derived(
    mode === 'rename' && editingLayout ? layoutNameError(nameInput, layouts, editingLayout.id) : '',
  );

  // Drop stale load-refusal notices once the connected display set changes.
  const displaySignature = $derived(
    (displays ?? []).map((d) => `${d.device_id}:${d.width}x${d.height}`).join('|'),
  );
  let lastDisplaySignature = '';
  $effect(() => {
    if (displaySignature !== lastDisplaySignature) {
      lastDisplaySignature = displaySignature;
      refusedMessage = '';
    }
  });

  // Close the edit panel if the layout being edited disappeared after a refresh.
  $effect(() => {
    if ((mode === 'rename' || mode === 'delete') && !editingLayout) {
      mode = 'idle';
      editingId = '';
      panelError = '';
    }
  });

  async function focusNameField() {
    await tick();
    nameField?.focus();
    nameField?.select();
  }

  function closePanel() {
    mode = 'idle';
    editingId = '';
    panelError = '';
  }

  function openSave() {
    refusedMessage = '';
    panelError = '';
    editingId = '';
    nameInput = '';
    mode = 'save';
    void focusNameField();
  }

  function toggleEdit(layout: SavedDisplayLayout) {
    refusedMessage = '';
    panelError = '';
    if ((mode === 'rename' || mode === 'delete') && editingId === layout.id) {
      closePanel();
      return;
    }
    editingId = layout.id;
    nameInput = layout.name;
    mode = 'rename';
    void focusNameField();
  }

  function openDeleteConfirm() {
    if (!editingLayout) return;
    panelError = '';
    mode = 'delete';
  }

  function loadLayout(layout: SavedDisplayLayout) {
    if (saving || disabled) return;
    closePanel();
    const resolved = resolveSavedLayout(layout, displays);
    if (!resolved.ok) {
      refusedMessage = resolved.error;
      return;
    }
    refusedMessage = '';
    onload(layout, resolved.boxes);
  }

  async function submitSave() {
    if (saving || disabled) return;
    const built = buildSavedLayout(nameInput, displays, activeBoxes, layouts);
    if (!built.ok) {
      panelError = built.error;
      return;
    }
    saving = true;
    panelError = '';
    try {
      await onsave([...layouts, built.layout]);
      closePanel();
    } catch {
      // Parent reports the host refusal; keep the panel open so the typed name is not lost.
    } finally {
      saving = false;
    }
  }

  async function submitRename() {
    if (saving || disabled || !editingLayout) return;
    const renamed = renameSavedLayout(layouts, editingLayout.id, nameInput);
    if (!renamed.ok) {
      panelError = renamed.error;
      return;
    }
    if (nameInput.trim() === editingLayout.name) {
      closePanel();
      return;
    }
    saving = true;
    panelError = '';
    try {
      await onsave(renamed.layouts);
      closePanel();
    } catch {
      // Parent reports the failure; keep the panel open.
    } finally {
      saving = false;
    }
  }

  async function submitDelete() {
    if (saving || disabled || !editingLayout) return;
    saving = true;
    panelError = '';
    try {
      await onsave(deleteSavedLayout(layouts, editingLayout.id));
      closePanel();
    } catch {
      // Parent reports the failure.
    } finally {
      saving = false;
    }
  }

  function handleInputKeydown(event: KeyboardEvent, submit: () => void) {
    if (event.key === 'Enter') {
      event.preventDefault();
      submit();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      closePanel();
    }
  }

  function handleWindowKeydown(event: KeyboardEvent) {
    if (mode !== 'idle' && event.key === 'Escape') {
      event.preventDefault();
      closePanel();
    }
  }
</script>

<svelte:window onkeydown={handleWindowKeydown} />

<div class="saved-layouts">
  <div class="header">
    <h4 class="title">Saved layouts</h4>
    <Button
      size="sm"
      disabled={saving || disabled || !canSavePresent}
      expanded={mode === 'save'}
      onclick={openSave}
    >
      Save as…
    </Button>
  </div>

  {#if loadError}
    <p class="load-error" role="alert">{loadError}</p>
  {/if}

  {#if layouts.length > 0}
    <div class="grid" role="list" aria-label="Saved layouts">
      {#each layouts as layout (layout.id)}
        {@const preview = miniPreview(layout)}
        <div
          class="card"
          class:editing={editingId === layout.id && (mode === 'rename' || mode === 'delete')}
          class:loaded={loadedId === layout.id}
          role="listitem"
        >
          <button
            type="button"
            class="card-load"
            disabled={saving || disabled}
            aria-label={`Load ${layout.name}`}
            onclick={() => loadLayout(layout)}
          >
            <span class="preview" aria-hidden="true">
              <span
                class="mini-map"
                style:width="{preview.widthPct}%"
                style:height="{preview.heightPct}%"
              >
                {#each preview.tiles as tile (tile.index)}
                  <span
                    class="mini-tile"
                    style:left="{tile.left}%"
                    style:top="{tile.top}%"
                    style:width="{tile.width}%"
                    style:height="{tile.height}%"
                  >
                    <span class="mini-screen">{tile.index}</span>
                  </span>
                {/each}
              </span>
            </span>
            <span class="card-name">{layout.name}</span>
          </button>
          <button
            type="button"
            class="card-edit"
            disabled={saving || disabled}
            aria-label={`Edit ${layout.name}`}
            aria-expanded={editingId === layout.id && (mode === 'rename' || mode === 'delete')}
            onclick={() => toggleEdit(layout)}
          >
            <Icon name="edit" size={16} />
          </button>
        </div>
      {/each}
    </div>
  {/if}

  {#if mode === 'save'}
    <div class="inline-panel" role="group" aria-label="Save layout as">
      <label class="panel-title" for="saved-layout-new-name">Save layout as</label>
      <input
        id="saved-layout-new-name"
        bind:this={nameField}
        class="input"
        autocomplete="off"
        maxlength={MAX_SAVED_LAYOUT_NAME_CHARS}
        placeholder="Work"
        aria-invalid={Boolean(panelError || (nameInput.trim() && saveNameProblem))}
        bind:value={nameInput}
        oninput={() => (panelError = '')}
        onkeydown={(event) => handleInputKeydown(event, submitSave)}
      />
      {#if panelError || (nameInput.trim() && saveNameProblem)}
        <p class="panel-error" role="alert">{panelError || saveNameProblem}</p>
      {/if}
      <div class="panel-actions end">
        <Button size="sm" disabled={saving} onclick={closePanel}>Cancel</Button>
        <Button
          size="sm"
          variant="primary"
          busy={saving}
          disabled={saving || Boolean(saveNameProblem)}
          onclick={submitSave}
        >
          Save
        </Button>
      </div>
    </div>
  {:else if mode === 'rename' && editingLayout}
    <div
      class="inline-panel"
      role="group"
      aria-label={`Rename ${editingLayout.name}`}
    >
      <label class="panel-title" for="saved-layout-rename">Rename {editingLayout.name}</label>
      <input
        id="saved-layout-rename"
        bind:this={nameField}
        class="input"
        autocomplete="off"
        maxlength={MAX_SAVED_LAYOUT_NAME_CHARS}
        aria-invalid={Boolean(panelError || renameNameProblem)}
        bind:value={nameInput}
        oninput={() => (panelError = '')}
        onkeydown={(event) => handleInputKeydown(event, submitRename)}
      />
      {#if panelError || renameNameProblem}
        <p class="panel-error" role="alert">{panelError || renameNameProblem}</p>
      {/if}
      <div class="panel-actions split">
        <Button size="sm" variant="ghost" icon="trash" disabled={saving} onclick={openDeleteConfirm}>
          Delete
        </Button>
        <div class="action-group">
          <Button size="sm" disabled={saving} onclick={closePanel}>Cancel</Button>
          <Button
            size="sm"
            variant="primary"
            busy={saving}
            disabled={saving || Boolean(renameNameProblem)}
            onclick={submitRename}
          >
            Rename
          </Button>
        </div>
      </div>
    </div>
  {:else if mode === 'delete' && editingLayout}
    <div
      class="inline-panel"
      role="group"
      aria-label={`Delete ${editingLayout.name}?`}
    >
      <p class="panel-title">Delete {editingLayout.name}?</p>
      <p class="panel-note">Your displays will stay as they are.</p>
      <div class="panel-actions end">
        <Button size="sm" disabled={saving} onclick={closePanel}>Cancel</Button>
        <Button size="sm" variant="danger" busy={saving} disabled={saving} onclick={submitDelete}>
          Delete
        </Button>
      </div>
    </div>
  {:else if refusedMessage}
    <div class="refusal" role="alert">{refusedMessage}</div>
  {/if}
</div>

<style>
  .saved-layouts {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
    min-width: 0;
  }
  .header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .title {
    margin: 0;
    color: var(--ink);
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    line-height: var(--leading-snug);
  }
  .load-error {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-sm);
    line-height: var(--leading-snug);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-3);
    min-width: 0;
  }
  .card {
    display: flex;
    align-items: stretch;
    min-width: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--panel);
    transition:
      border-color var(--duration-fast) var(--ease-standard),
      background-color var(--duration-fast) var(--ease-standard);
  }
  .card:hover {
    border-color: var(--line-strong);
  }
  .card.editing {
    border-color: var(--line-strong);
    background: var(--sunken);
  }
  .card.loaded {
    border-color: var(--line-strong);
  }
  .card-load {
    flex: 1 1 auto;
    min-width: 0;
    min-height: var(--control-height);
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-3);
    border: 0;
    border-radius: var(--radius) 0 0 var(--radius);
    background: transparent;
    color: var(--ink);
    text-align: left;
    cursor: pointer;
    transition: background-color var(--duration-fast) var(--ease-standard);
  }
  .card-load:hover:not(:disabled) {
    background: var(--sunken);
  }
  .card-load:focus-visible {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: calc(-1 * var(--focus-width));
  }
  .card-load:disabled {
    cursor: default;
    opacity: 0.6;
  }
  .preview {
    flex: none;
    width: 64px;
    height: 38px;
    display: grid;
    place-items: center;
    padding: var(--space-1);
    border-radius: var(--radius-sm);
    background: var(--sunken);
  }
  .card.editing .preview,
  .card-load:hover:not(:disabled) .preview {
    background: var(--control);
  }
  .mini-map {
    position: relative;
  }
  .mini-tile {
    position: absolute;
    display: grid;
    padding: 1px;
  }
  .mini-screen {
    display: grid;
    place-items: center;
    min-width: 0;
    min-height: 0;
    border: 1px solid var(--line-strong);
    border-radius: calc(var(--radius-xs) - 3px);
    background: var(--panel-raised);
    color: var(--ink);
    font-size: clamp(9px, 0.68em, 11px);
    font-weight: var(--weight-semibold);
    font-variant-numeric: tabular-nums;
    line-height: 1;
    overflow: hidden;
  }
  .card-name {
    min-width: 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    line-height: var(--leading-snug);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .card-edit {
    flex: none;
    display: grid;
    place-items: center;
    min-width: var(--control-height);
    min-height: var(--control-height);
    padding: 0;
    border: 0;
    border-radius: 0 var(--radius) var(--radius) 0;
    background: transparent;
    color: var(--ink-2);
    cursor: pointer;
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      color var(--duration-fast) var(--ease-standard);
  }
  .card-edit:hover:not(:disabled) {
    background: var(--sunken);
    color: var(--ink);
  }
  .card-edit:focus-visible {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: calc(-1 * var(--focus-width));
  }
  .card-edit:disabled {
    cursor: default;
    opacity: 0.6;
  }
  .inline-panel {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
    padding: var(--space-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--panel);
  }
  .panel-title {
    margin: 0;
    color: var(--ink);
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    line-height: var(--leading-snug);
  }
  .panel-note {
    margin: 0;
    color: var(--ink-2);
    font-size: var(--text-sm);
    line-height: var(--leading-snug);
  }
  .panel-error {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-xs);
    line-height: var(--leading-snug);
  }
  .panel-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .panel-actions.end {
    justify-content: flex-end;
  }
  .panel-actions.split {
    justify-content: space-between;
  }
  .action-group {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    margin-inline-start: auto;
  }
  .refusal {
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--danger-line);
    border-radius: var(--radius);
    background: var(--danger-soft);
    color: var(--danger);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    line-height: var(--leading-snug);
  }
  @media (max-width: 560px) {
    .grid {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
