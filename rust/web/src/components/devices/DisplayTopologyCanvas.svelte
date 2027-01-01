<script lang="ts">
  import FailureText from '../FailureText.svelte';
  /**
   * The display map: each display the host lists, drawn where it sits on the Windows desktop,
   * with its mode, scale, HDR and role in the list beside it.
   *
   * When `editable` is true and Windows reports spatial coordinates for multiple displays,
   * tiles can be dragged with a pointer or nudged with arrow keys, with snapping, overlap
   * prevention, Apply, and Reset.
   */
  import { linuxHost } from '../../lib/platform';
  import { tick } from 'svelte';
  import Button from '../Button.svelte';
  import EmptyState from '../EmptyState.svelte';
  import LoadState from '../LoadState.svelte';
  import Skeleton from '../Skeleton.svelte';
  import { confirm } from '../../lib/feedback.svelte';
  import type { ArrangeDisplayItem, DisplayDevice } from '../../lib/api';
  import {
    applyBoxesToDisplays,
    arrangementChanged,
    boxesFromDisplays,
    describe,
    hdrText,
    normalizeOrigin,
    NUDGE_COARSE_PX,
    NUDGE_STEP_PX,
    nudgeBox,
    setPrimaryBox,
    snapBox,
    toArrangePayload,
    topology,
    validateBoxes,
    type LayoutBox,
    type Tile,
  } from './display-topology';

  let {
    displays,
    error = '',
    onretry,
    target,
    targetLabel = 'Streams here',
    editable = false,
    onapply,
    draftBoxes = $bindable<LayoutBox[] | null>(null),
    announcement = $bindable(''),
  }: {
    /** `null` while the list loads. */
    displays: readonly DisplayDevice[] | null;
    error?: string;
    onretry?: () => Promise<void>;
    /** The display a stream is set to use: its id or its Windows name. */
    target?: string;
    targetLabel?: string;
    /** Enable interactive drag-and-drop and keyboard arrangement. */
    editable?: boolean;
    /** Persist the arranged display coordinates via the host API. */
    onapply?: (displays: ArrangeDisplayItem[]) => Promise<void>;
    /** Optional bound draft boxes, e.g. loaded from a saved display layout. */
    draftBoxes?: LayoutBox[] | null;
    /** Status announcement shown beside the arrangement controls. */
    announcement?: string;
  } = $props();

  const initialBoxes = $derived(displays ? boxesFromDisplays(displays) : null);
  let selected = $state('');
  let lit = $state('');
  let applying = $state(false);
  let undoBoxes = $state<LayoutBox[] | null>(null);
  let keepUndoOnce = false;
  let mapEl = $state<HTMLDivElement>();

  interface DragSession {
    id: string;
    pointerId: number;
    startClientX: number;
    startClientY: number;
    startBoxX: number;
    startBoxY: number;
    pxPerCssX: number;
    pxPerCssY: number;
    baseBoxes: LayoutBox[];
  }
  let drag = $state<DragSession | null>(null);

  // Drop stale local draft when the host display list changes (connect/disconnect/refresh).
  const initialSignature = $derived(
    initialBoxes ? initialBoxes.map((b) => `${b.id}:${b.x},${b.y},${b.width}x${b.height},${b.primary ? 1 : 0}`).join('|') : '',
  );
  let lastSignature = '';
  $effect(() => {
    if (initialSignature !== lastSignature) {
      lastSignature = initialSignature;
      draftBoxes = null;
      drag = null;
      if (keepUndoOnce) {
        keepUndoOnce = false;
      } else {
        undoBoxes = null;
        announcement = '';
      }
    }
  });

  const activeBoxes = $derived(draftBoxes ?? initialBoxes);
  const canArrange = $derived(Boolean(editable && onapply && initialBoxes && initialBoxes.length > 1));
  const canUndo = $derived(
    Boolean(
      canArrange &&
        undoBoxes &&
        initialBoxes &&
        undoBoxes.length === initialBoxes.length &&
        undoBoxes.every((u) => initialBoxes.some((b) => b.id === u.id)) &&
        arrangementChanged(initialBoxes, undoBoxes),
    ),
  );
  const previewDisplays = $derived(
    displays && draftBoxes ? applyBoxesToDisplays(displays, draftBoxes) : displays,
  );
  const map = $derived(previewDisplays ? topology(previewDisplays, target) : null);
  const dirty = $derived(Boolean(initialBoxes && draftBoxes && arrangementChanged(initialBoxes, draftBoxes)));
  const validationError = $derived(activeBoxes && dirty ? validateBoxes(normalizeOrigin(activeBoxes)) : null);
  const selectedTile = $derived(map?.tiles.find((t) => t.id === selected) ?? null);
  const compactMode = (tile: Tile) => (tile.pxWidth > 0 && tile.pxHeight > 0 ? `${tile.pxWidth} × ${tile.pxHeight}` : '');
  /** "3840 × 2160 · 144 Hz · 150% · HDR on · Left of Studio Display"; what Windows did not report is left out. */
  const facts = (tile: Tile) =>
    [tile.mode, tile.scale, hdrText(tile), tile.primary ? '' : tile.place].filter(Boolean).join(' · ');

  function ensureDraft(): LayoutBox[] | null {
    if (!activeBoxes) return null;
    return activeBoxes.map((b) => ({ ...b }));
  }

  function startDrag(event: PointerEvent, tile: Tile) {
    if (!canArrange || applying || event.button !== 0 || !mapEl || !map) return;
    const boxes = ensureDraft();
    if (!boxes) return;
    const box = boxes.find((b) => b.id === tile.id);
    if (!box) return;
    const rect = mapEl.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;

    event.preventDefault();
    (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
    selected = tile.id;
    lit = tile.id;
    drag = {
      id: tile.id,
      pointerId: event.pointerId,
      startClientX: event.clientX,
      startClientY: event.clientY,
      startBoxX: box.x,
      startBoxY: box.y,
      pxPerCssX: map.bounds.spanX / rect.width,
      pxPerCssY: map.bounds.spanY / rect.height,
      baseBoxes: boxes,
    };
  }

  function moveDrag(event: PointerEvent) {
    if (!drag || event.pointerId !== drag.pointerId) return;
    const dx = (event.clientX - drag.startClientX) * drag.pxPerCssX;
    const dy = (event.clientY - drag.startClientY) * drag.pxPerCssY;
    const snapped = snapBox(drag.id, drag.startBoxX + dx, drag.startBoxY + dy, drag.baseBoxes);
    const current = (draftBoxes ?? drag.baseBoxes).find((b) => b.id === drag!.id);
    if (current && current.x === snapped.x && current.y === snapped.y) return;
    draftBoxes = drag.baseBoxes.map((b) => (b.id === drag!.id ? { ...b, x: snapped.x, y: snapped.y } : { ...b }));
  }

  function endDrag(event: PointerEvent) {
    if (!drag || event.pointerId !== drag.pointerId) return;
    const movedId = drag.id;
    drag = null;
    if (draftBoxes) {
      draftBoxes = normalizeOrigin(draftBoxes);
      const box = draftBoxes.find((b) => b.id === movedId);
      const tile = map?.tiles.find((t) => t.id === movedId);
      if (box && tile) {
        announcement = `${tile.name} moved to ${box.x}, ${box.y}.`;
      }
    }
  }

  function handleTileKeydown(event: KeyboardEvent, tile: Tile) {
    if (!canArrange || applying) return;
    const step = event.shiftKey ? NUDGE_COARSE_PX : NUDGE_STEP_PX;
    let dx = 0;
    let dy = 0;
    if (event.key === 'ArrowLeft') dx = -step;
    else if (event.key === 'ArrowRight') dx = step;
    else if (event.key === 'ArrowUp') dy = -step;
    else if (event.key === 'ArrowDown') dy = step;
    else if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      selected = tile.id;
      return;
    } else if (event.key === 'Escape') {
      if (dirty) void confirmReset();
      return;
    } else {
      return;
    }
    event.preventDefault();
    const boxes = ensureDraft();
    if (!boxes) return;
    selected = tile.id;
    lit = tile.id;
    const next = nudgeBox(tile.id, dx, dy, boxes);
    draftBoxes = next;
    const moved = next.find((b) => b.id === tile.id);
    if (moved) {
      announcement = `${tile.name} nudged to ${moved.x}, ${moved.y}.`;
    }
  }

  function makePrimary(id: string) {
    if (!canArrange || applying) return;
    const boxes = ensureDraft();
    if (!boxes) return;
    draftBoxes = setPrimaryBox(boxes, id);
    const tile = map?.tiles.find((t) => t.id === id);
    if (tile) announcement = `${tile.name} will be the primary display. Apply the arrangement to keep this change.`;
    void focusTile();
  }

  function reset() {
    draftBoxes = null;
    drag = null;
    announcement = 'Display arrangement reset.';
  }

  /** When an action removes its own button, return focus to the display. */
  async function focusTile() {
    await tick();
    if (document.activeElement && document.activeElement !== document.body) return;
    (mapEl?.querySelector<HTMLElement>('.tile.selected') ?? mapEl?.querySelector<HTMLElement>('.tile.interactive'))?.focus();
  }

  /** Reset asks first when the arrangement moved: Escape and the Reset button both land here. */
  async function confirmReset() {
    if (!dirty) return;
    const ok = await confirm({
      title: 'Reset the display arrangement?',
      message: 'Your unsaved moves and the primary-display choice are lost. Rubylight keeps the arrangement it has now.',
      confirm: 'Reset',
      danger: true,
    });
    if (ok) {
      reset();
      await focusTile();
    }
  }

  async function apply() {
    if (!canArrange || !onapply || !activeBoxes || !dirty || validationError || applying) return;
    const ok = await confirm({
      title: 'Apply display arrangement?',
      message: 'Moves your monitors to match the preview on this PC.',
      confirm: 'Apply arrangement',
    });
    if (!ok) return;
    const previous = initialBoxes ? normalizeOrigin(initialBoxes.map((b) => ({ ...b }))) : null;
    applying = true;
    keepUndoOnce = true;
    try {
      await onapply(toArrangePayload(activeBoxes));
      draftBoxes = null;
      undoBoxes = previous;
      announcement = 'Display arrangement applied.';
    } catch (error) {
      keepUndoOnce = false;
      throw error;
    } finally {
      applying = false;
    }
    await focusTile();
  }

  async function undo() {
    if (!canUndo || !onapply || !undoBoxes || applying) return;
    applying = true;
    const restore = undoBoxes;
    try {
      await onapply(toArrangePayload(restore));
      undoBoxes = null;
      draftBoxes = null;
      announcement = 'Previous display arrangement restored.';
    } finally {
      applying = false;
    }
    await focusTile();
  }
</script>

{#snippet screen(tile: Tile)}
  <span class="screen">
    <span class="number">{tile.index}</span>
    <span class="screen-name">{tile.name}</span>
    {#if compactMode(tile)}<span class="screen-res num">{compactMode(tile)}</span>{/if}
  </span>
{/snippet}

<div class="topology">
  {#if !map}
    {#if error && onretry}
      <LoadState {error} what="the displays" {onretry} />
    {:else if error}
      <div class="note" role="status"><FailureText title="Could not list displays." detail={error} /></div>
    {:else}
      <div class="loading"><Skeleton shape="block" height="140px" label="Loading the displays" /></div>
    {/if}
  {:else if !map.tiles.length}
    <EmptyState icon="monitor" title="No display is connected">
      Rubylight creates a virtual display when a device starts a stream, if virtual displays are on.
    </EmptyState>
  {:else}
    {#if error}
      <div class="note" role="status"><FailureText title="Could not refresh the displays." detail={error} /></div>
    {/if}
    <div class="stage" class:editable={canArrange}>
      <div
        bind:this={mapEl}
        class="map"
        class:row={!map.spatial}
        style:--ratio={map.ratio}
        role={canArrange ? 'group' : undefined}
        aria-label={canArrange ? 'Interactive display arrangement' : undefined}
        aria-hidden={canArrange ? undefined : 'true'}
      >
        {#each map.tiles as tile (tile.id)}
          {#if canArrange}
            <div
              class="tile interactive"
              class:virtual={tile.virtual}
              class:target={tile.target}
              class:lit={lit === tile.id || selected === tile.id}
              class:selected={selected === tile.id}
              class:dragging={drag?.id === tile.id}
              role="button"
              tabindex="0"
              aria-roledescription="movable display"
              aria-pressed={selected === tile.id}
              aria-label={`${tile.name}, position ${tile.x}, ${tile.y}${tile.primary ? ', primary' : ''}. Drag or use arrow keys to move.`}
              style:left="{tile.left}%"
              style:top="{tile.top}%"
              style:width="{tile.width}%"
              style:height="{tile.height}%"
              onpointerdown={(event) => startDrag(event, tile)}
              onpointermove={moveDrag}
              onpointerup={endDrag}
              onpointercancel={endDrag}
              onpointerenter={() => (lit = tile.id)}
              onpointerleave={() => { if (!drag) lit = ''; }}
              onfocus={() => (lit = tile.id)}
              onclick={() => { if (!applying) selected = tile.id; }}
              onblur={() => { if (lit === tile.id && !drag) lit = ''; }}
              onkeydown={(event) => handleTileKeydown(event, tile)}
            >
              {@render screen(tile)}
            </div>
          {:else}
            <div
              class="tile"
              class:virtual={tile.virtual}
              class:target={tile.target}
              class:lit={lit === tile.id}
              style:left="{tile.left}%"
              style:top="{tile.top}%"
              style:width="{tile.width}%"
              style:height="{tile.height}%"
            >
              {@render screen(tile)}
            </div>
          {/if}
        {/each}
      </div>
    </div>
    {#if canArrange}
      <!-- Only what can be done now: arranging happens on the map itself. -->
      <div class="toolbar">
        {#if dirty}
          <Button size="sm" variant="primary" busy={applying} disabled={applying || Boolean(validationError)} onclick={apply}>
            Apply arrangement
          </Button>
          <Button size="sm" disabled={applying} onclick={confirmReset}>Reset</Button>
        {/if}
        {#if !dirty && canUndo}
          <Button size="sm" disabled={applying} onclick={undo}>Undo</Button>
        {/if}
        {#if selectedTile && !selectedTile.primary}
          <Button size="sm" disabled={applying} onclick={() => makePrimary(selectedTile.id)}>Make {selectedTile.name} primary</Button>
        {/if}
        <p class="note" class:error={validationError} role={validationError ? 'alert' : 'status'}>
          {#if validationError}
            {validationError}
          {:else if announcement}
            {announcement}
          {:else}
            Drag a display, or select one and press the arrow keys (Shift for larger steps).
          {/if}
        </p>
      </div>
    {/if}
    <ul class="list" aria-label="Displays">
      {#each map.tiles as tile (tile.id)}
        <!-- While arranging, the tile is the tab stop and the row only describes it. -->
        <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
        <li
          tabindex={canArrange ? -1 : undefined}
          class:selectable={canArrange}
          class:lit={lit === tile.id || selected === tile.id}
          class:selected={selected === tile.id}
          class:target={tile.target}
          onclick={() => { if (canArrange) selected = tile.id; }}
          onpointerenter={() => (lit = tile.id)}
          onpointerleave={() => (lit = '')}
          onfocus={() => { lit = tile.id; if (canArrange) selected = tile.id; }}
          onblur={() => { if (lit === tile.id) lit = ''; }}
        >
          <span class="number" aria-hidden="true">{tile.index}</span>
          <span class="who">
            <span class="name">{tile.name}</span>
            <span class="mode num" aria-hidden="true">{facts(tile)}</span>
            <span class="visually-hidden">{describe(tile)}</span>
          </span>
          <span class="roles" aria-hidden="true">
            {#if tile.target}<span class="here">{targetLabel}</span>{/if}
            {#if tile.primary}<span>Primary</span>{/if}
            {#if tile.virtual}<span>Virtual</span>{/if}
          </span>
        </li>
      {/each}
    </ul>
    {#if !canArrange}
      <p class="note">
        {#if linuxHost}
          Use your desktop’s display settings to arrange the monitors.
        {:else if map.spatial}
          Drawn as Windows arranges the displays. To move one, use Windows’ display settings.
        {:else}
          Windows did not report where these displays sit, so they are listed in order.
        {/if}
      </p>
    {/if}
  {/if}
</div>

<style>
  .topology {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-4);
    min-width: 0;
  }
  .stage {
    display: grid;
    place-items: center;
    min-width: 0;
    padding: var(--space-6) var(--space-4);
    border-radius: var(--radius);
    background: var(--sunken);
  }
  .stage.editable {
    touch-action: none;
    user-select: none;
  }
  /* As wide as the panel allows, never taller than 228 px: the ratio is the desktop's own. */
  .map {
    position: relative;
    width: min(100%, calc(228px * var(--ratio)));
    aspect-ratio: var(--ratio);
  }
  .map.row {
    width: min(100%, calc(108px * var(--ratio)));
  }
  .tile {
    position: absolute;
    display: grid;
    min-width: 0;
    padding: 3px;
    transition:
      left var(--duration-fast) var(--ease-standard),
      top var(--duration-fast) var(--ease-standard);
  }
  .tile.interactive {
    cursor: grab;
    touch-action: none;
  }
  .tile.dragging {
    z-index: var(--z-sticky);
    cursor: grabbing;
    transition: none;
  }
  /* A display is a plain slab with its number, as Windows draws it. */
  .screen {
    container-type: size;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    min-width: 0;
    padding: var(--space-1);
    overflow: hidden;
    border-radius: var(--radius-sm);
    border: 1px solid var(--line-strong);
    background: var(--panel-raised);
    color: var(--ink-2);
    line-height: var(--leading-snug);
    text-align: center;
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      box-shadow var(--duration-fast) var(--ease-standard);
  }
  .screen .number {
    color: var(--ink);
    font-size: var(--text-lg);
    font-weight: var(--weight-bold);
    line-height: var(--leading-tight);
  }
  .screen-name,
  .screen-res {
    display: none;
    max-width: 100%;
    overflow: hidden;
    font-size: var(--text-xs);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .screen-name {
    margin-top: var(--space-1);
    font-weight: var(--weight-medium);
  }
  .screen-res {
    color: var(--muted);
  }
  @container (min-width: 120px) and (min-height: 82px) {
    .screen-name {
      display: block;
    }
  }
  @container (min-width: 120px) and (min-height: 100px) {
    .screen-res {
      display: block;
    }
  }
  .tile.virtual .screen {
    border-style: dashed;
    background: none;
  }
  .tile.target .screen {
    border-color: var(--accent-line);
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  .tile.target .screen-res {
    color: inherit;
  }
  .tile.lit:not(.target) .screen {
    background: var(--control);
  }
  .tile.selected .screen {
    border-color: transparent;
    box-shadow: var(--ring-selected);
  }
  .tile.dragging .screen {
    box-shadow: var(--ring-selected), var(--shadow-raised);
  }
  .tile.interactive:focus-visible {
    outline: none;
  }
  .tile.interactive:focus-visible .screen {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: 2px;
  }
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
    min-height: var(--control-height);
  }
  .toolbar .note {
    flex: 1 1 260px;
  }
  .note {
    color: var(--muted);
    font-size: var(--text-sm);
    line-height: var(--leading-snug);
  }
  .note.error {
    color: var(--danger);
  }
  .list {
    display: grid;
    min-width: 0;
    margin: calc(-1 * var(--space-2)) 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: grid;
    grid-template-columns: 24px minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--space-1) var(--space-3);
    min-width: 0;
    margin-inline: calc(-1 * var(--space-3));
    padding: var(--space-3);
    border-radius: var(--radius);
    transition: background-color var(--duration-fast) var(--ease-standard);
  }
  li.selectable {
    cursor: pointer;
  }
  li.lit,
  li:focus-visible {
    background: var(--sunken);
  }
  li:focus-visible {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: calc(-1 * var(--focus-width));
  }
  li .number {
    color: var(--ink-2);
    font-size: var(--text-md);
    font-weight: var(--weight-bold);
    font-variant-numeric: tabular-nums;
    text-align: center;
  }
  .who {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .name {
    font-weight: var(--weight-semibold);
    line-height: var(--leading-snug);
    overflow-wrap: anywhere;
  }
  .mode {
    color: var(--muted);
    font-size: var(--text-sm);
    line-height: var(--leading-snug);
  }
  .roles {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 0 var(--space-3);
    color: var(--ink-2);
    font-size: var(--text-sm);
  }
  .here {
    color: var(--accent-text);
    font-weight: var(--weight-semibold);
  }
  @media (max-width: 560px) {
    li {
      grid-template-columns: 24px minmax(0, 1fr);
    }
    .roles {
      grid-column: 2;
      justify-content: flex-start;
    }
  }
</style>
