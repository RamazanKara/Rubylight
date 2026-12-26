<script lang="ts">
  /**
   * Files between this device and the workstation: what the PC offers, the folders its owner shares,
   * where a file from here may go, and how each one is doing.
   */
  import Icon from '../components/Icon.svelte';
  import WorkButton from './WorkButton.svelte';
  import WorkPanel from './WorkPanel.svelte';
  import { percent } from '../lib/i18n';
  import {
    formatTransferBytes,
    resolveWorkUploadDestination,
    type EffectiveWorkCapabilities,
    type WorkFileOffer,
    type WorkFileTransferState,
    type WorkFolderEntry,
    type WorkFolderListing,
    type WorkSharedFolder,
  } from '../lib/webrtc/work';

  export interface WorkTransferRecord {
    transferId: string;
    direction: 'upload' | 'download';
    name: string;
    state: WorkFileTransferState;
    bytesTransferred: number;
    totalBytes: number;
    message?: string;
    downloadUrl?: string;
  }

  let {
    capabilities,
    sharedFolders = [],
    activeShareId = null,
    listing = null,
    loadingFolder = false,
    loadingMore = false,
    folderError = '',
    offers = [],
    transfers = [],
    onselectshare,
    onbrowse,
    onloadmore,
    onrefresh,
    ondownload,
    onacceptoffer,
    ondeclineoffer,
    onuploadfiles,
    oncanceltransfer,
    onclose,
  }: {
    capabilities: EffectiveWorkCapabilities;
    sharedFolders?: WorkSharedFolder[];
    activeShareId?: number | null;
    listing?: WorkFolderListing | null;
    loadingFolder?: boolean;
    loadingMore?: boolean;
    folderError?: string;
    offers?: WorkFileOffer[];
    transfers?: WorkTransferRecord[];
    onselectshare: (shareId: number) => void;
    onbrowse: (shareId: number, path: string) => void;
    onloadmore?: (shareId: number, path: string, cursor: string) => void;
    onrefresh: () => void;
    ondownload: (shareId: number, entry: WorkFolderEntry) => void;
    onacceptoffer: (offer: WorkFileOffer) => void;
    ondeclineoffer: (offer: WorkFileOffer) => void;
    onuploadfiles: (files: File[], shareId: number | null, path: string) => void;
    oncanceltransfer: (transferId: string) => void;
    onclose: () => void;
  } = $props();

  const uid = $props.id();
  let fileInput = $state<HTMLInputElement>();
  let dragActive = $state(false);
  let allTransfers = $state(false);
  /** Everything that moves and the latest that did, so the folder under them stays in reach. */
  const shownTransfers = $derived(allTransfers ? transfers : transfers.filter((item, i) => i < 3 || isActiveState(item.state)));

  const activeShare = $derived(
    sharedFolders.find((folder) => folder.id === activeShareId) ?? sharedFolders[0] ?? null,
  );
  const hasWritableShare = $derived(sharedFolders.some((folder) => !folder.readOnly));
  const currentPath = $derived(
    listing && activeShare && listing.shareId === activeShare.id ? listing.path : '',
  );
  const parentPath = $derived.by(() => {
    if (!currentPath) return null;
    const idx = currentPath.lastIndexOf('/');
    return idx < 0 ? '' : currentPath.slice(0, idx);
  });
  const uploadDestination = $derived(
    resolveWorkUploadDestination({
      filesWrite: capabilities.filesWrite,
      clipboardWrite: capabilities.clipboardWrite,
      activeShare,
      path: currentPath,
      hasWritableShare,
    }),
  );
  const canUploadHere = $derived(uploadDestination.allowed);

  function percentFor(record: WorkTransferRecord): number {
    if (record.state === 'completed') return 100;
    if (record.totalBytes <= 0) return 0;
    return Math.min(100, Math.round((record.bytesTransferred / record.totalBytes) * 100));
  }

  function isActiveState(state: WorkFileTransferState): boolean {
    return state === 'offered' || state === 'accepted' || state === 'in_progress' || state === 'verifying';
  }

  /** How a transfer is doing, on one line: what happens, how much of it, how far. */
  function progress(record: WorkTransferRecord): string {
    const up = record.direction === 'upload';
    const size = record.totalBytes > 0 ? formatTransferBytes(record.totalBytes) : '';
    switch (record.state) {
      case 'offered':
      case 'accepted':
        return ['Starting', size].filter(Boolean).join(' · ');
      case 'in_progress':
        return [
          up ? 'Uploading' : 'Downloading',
          size ? `${formatTransferBytes(record.bytesTransferred)} of ${size}` : formatTransferBytes(record.bytesTransferred),
          size && percent(percentFor(record)),
        ]
          .filter(Boolean)
          .join(' · ');
      case 'verifying':
        return ['Checking', size].filter(Boolean).join(' · ');
      case 'completed':
        return [up ? 'Saved on the workstation' : 'Downloaded', size].filter(Boolean).join(' · ');
      case 'cancelled':
        return 'Cancelled';
      case 'rejected':
        return 'The PC refused it';
      case 'failed':
        return 'Failed';
    }
  }

  const troubled = (state: WorkFileTransferState) => state === 'failed' || state === 'rejected';

  function handlePickedFiles(event: Event & { currentTarget: HTMLInputElement }) {
    const input = event.currentTarget;
    const files = input.files ? Array.from(input.files) : [];
    input.value = '';
    if (!files.length || !uploadDestination.allowed) return;
    onuploadfiles(files, uploadDestination.shareId, uploadDestination.path);
  }

  function handleDragOver(event: DragEvent) {
    if (!canUploadHere) return;
    event.preventDefault();
    dragActive = true;
  }

  function handleDragLeave() {
    dragActive = false;
  }

  function handleDrop(event: DragEvent) {
    event.preventDefault();
    dragActive = false;
    if (!uploadDestination.allowed) return;
    const files = event.dataTransfer?.files ? Array.from(event.dataTransfer.files) : [];
    if (files.length) {
      onuploadfiles(files, uploadDestination.shareId, uploadDestination.path);
    }
  }
</script>

<WorkPanel title="Files" closeLabel="Close files" {onclose}>
  {#if capabilities.filesRead && offers.length > 0}
    <section aria-labelledby="{uid}-offers">
      <h3 id="{uid}-offers">Offered by the PC</h3>
      <ul class="rows">
        {#each offers as offer (offer.transferId)}
          <li>
            <div class="what">
              <span class="name">
                {offer.files.length === 1 && offer.files[0] ? offer.files[0].name : `${offer.files.length} files`}
              </span>
              <span class="fact num">{formatTransferBytes(offer.totalBytes)}</span>
            </div>
            <div class="buttons">
              <WorkButton
                icon="download"
                label={`Download ${offer.files.length === 1 && offer.files[0] ? offer.files[0].name : 'them'}`}
                onclick={() => onacceptoffer(offer)}
              />
              <WorkButton variant="ghost" icon="x" label="Dismiss" onclick={() => ondeclineoffer(offer)} />
            </div>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if transfers.length > 0}
    <section aria-labelledby="{uid}-transfers">
      <h3 id="{uid}-transfers">Transfers</h3>
      <ul class="rows">
        {#each shownTransfers as item (item.transferId)}
          <li>
            <div class="what">
              <span class="name">{item.name}</span>
              <span class="fact num" class:trouble={troubled(item.state)}>{progress(item)}</span>
              {#if item.message && !isActiveState(item.state) && item.state !== 'cancelled'}<span class="fact">{item.message}</span>{/if}
            </div>
            {#if isActiveState(item.state)}
              <WorkButton variant="ghost" onclick={() => oncanceltransfer(item.transferId)}>Cancel</WorkButton>
              <div
                class="track"
                role="progressbar"
                aria-label={item.name}
                aria-valuenow={percentFor(item)}
                aria-valuemin="0"
                aria-valuemax="100"
              >
                <div style:width={`${percentFor(item)}%`}></div>
              </div>
            {:else if item.state === 'completed' && item.downloadUrl}
              <WorkButton variant="ghost" href={item.downloadUrl} download={item.name}>Save again</WorkButton>
            {/if}
          </li>
        {/each}
      </ul>
      {#if transfers.length > shownTransfers.length}
        <div class="buttons"><WorkButton variant="ghost" onclick={() => (allTransfers = true)}>Show all {transfers.length}</WorkButton></div>
      {/if}
    </section>
  {/if}

  <section aria-label="Shared folders">
    {#if sharedFolders.length === 0}
      <p class="quiet">No folder is shared. On the PC, open Rubylight, go to Workstations and share one.</p>
      <div class="buttons"><WorkButton icon="refresh" onclick={onrefresh}>Look again</WorkButton></div>
    {:else}
      <div class="shares">
        <div class="folders" role="group" aria-label="Choose a folder">
          {#each sharedFolders as folder (folder.id)}
            <button type="button" class="share" aria-pressed={activeShare?.id === folder.id} onclick={() => onselectshare(folder.id)}>
              {folder.name}
              {#if folder.readOnly}<span class="fact">Read-only</span>{/if}
            </button>
          {/each}
        </div>
        <WorkButton variant="ghost" icon="refresh" label="Look again" onclick={onrefresh} />
      </div>

      {#if folderError}<p class="notice danger" role="alert">{folderError}</p>{/if}

      {#if activeShare && capabilities.filesRead}
        {#if parentPath !== null}
          <div class="path">
            <WorkButton
              variant="ghost"
              icon="up"
              label="Up one folder"
              disabled={loadingFolder}
              onclick={() => parentPath !== null && onbrowse(activeShare.id, parentPath)}
            />
            <span>{activeShare.name} / {currentPath.replaceAll('/', ' / ')}</span>
          </div>
        {/if}

        {#if loadingFolder}
          <p class="quiet" role="status">Loading…</p>
        {:else if !listing || listing.shareId !== activeShare.id || (listing.entries.length === 0 && !listing.nextCursor)}
          <p class="quiet">This folder is empty.</p>
        {:else}
          <!-- A page can be empty and not the last one: the PC leaves out what it may not share. -->
          {#if listing.entries.length > 0}
            <ul class="rows" aria-label="In this folder">
              {#each listing.entries as entry (entry.path)}
                <li>
                  {#if entry.kind === 'directory'}
                    <button type="button" class="folder" onclick={() => onbrowse(activeShare.id, entry.path)}>
                      <Icon name="folder" size={18} />
                      <span class="name">{entry.name}</span>
                      <Icon name="chevron" size={16} />
                    </button>
                  {:else}
                    <span class="mark"><Icon name="file" size={18} /></span>
                    <div class="what">
                      <span class="name">{entry.name}</span>
                      <span class="fact num">{formatTransferBytes(entry.size)}</span>
                    </div>
                    <WorkButton
                      variant="ghost"
                      icon="download"
                      label="Download {entry.name}"
                      onclick={() => ondownload(activeShare.id, entry)}
                    />
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}

          {#if listing.nextCursor && onloadmore}
            <div class="buttons">
              <WorkButton
                busy={loadingMore}
                disabled={loadingFolder}
                onclick={() => listing.nextCursor && onloadmore(activeShare.id, listing.path, listing.nextCursor)}
              >
                {loadingMore ? 'Loading…' : 'Load more'}
              </WorkButton>
            </div>
          {/if}
        {/if}
      {:else if activeShare}
        <p class="quiet">You may only upload here. What is in the folder stays hidden.</p>
      {/if}
    {/if}
  </section>

  {#if capabilities.filesWrite}
    <section aria-labelledby="{uid}-upload">
      <h3 id="{uid}-upload">Upload</h3>
      {#if !uploadDestination.allowed}
        <p class="quiet" role="status">
          {#if activeShare?.readOnly}
            <strong>{activeShare.name}</strong> is read-only.
            {hasWritableShare
              ? 'Choose another folder to upload to.'
              : capabilities.clipboardWrite
                ? 'The PC shares no folder you may write to.'
                : 'The PC shares no folder you may write to, and uploads to its clipboard need the Write clipboard permission.'}
          {:else}
            {uploadDestination.reason}
          {/if}
        </p>
      {:else}
        <div
          class="dropzone"
          class:drag-active={dragActive}
          role="region"
          aria-label="Drop files here to upload them"
          ondragover={handleDragOver}
          ondragleave={handleDragLeave}
          ondrop={handleDrop}
        >
          <p class="quiet">
            {uploadDestination.target === 'share'
              ? `Drop files here to put them in ${uploadDestination.shareName}.`
              : 'Drop files here to put them on the workstation’s clipboard.'}
          </p>
          <WorkButton icon="upload" onclick={() => fileInput?.click()}>Choose files…</WorkButton>
          <input
            bind:this={fileInput}
            class="visually-hidden"
            type="file"
            multiple
            tabindex="-1"
            aria-label="Files to upload"
            onchange={handlePickedFiles}
          />
        </div>
      {/if}
    </section>
  {/if}
</WorkPanel>

<style>
  .shares {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    margin-inline-end: calc(var(--space-3) * -1);
  }
  .folders {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
    min-width: 0;
    /* The words line up with the heading, not the chosen folder's fill. */
    margin-inline-start: calc(var(--space-3) * -1);
  }
  .share {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0 var(--space-2);
    max-width: 100%;
    padding: var(--space-2) var(--space-3);
    border: 1px solid transparent;
    border-radius: var(--radius);
    background: none;
    color: var(--ink-2);
    font-weight: var(--weight-semibold);
    line-height: var(--leading-snug);
    text-align: start;
    cursor: pointer;
  }
  .share:hover {
    background: var(--sunken);
    color: var(--ink);
  }
  .share[aria-pressed='true'] {
    background: var(--control);
    color: var(--ink);
  }
  .share .fact {
    font-weight: var(--weight-regular);
  }
  .path {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--muted);
    line-height: var(--leading-snug);
  }
  .path > span {
    flex: 1;
    min-width: 0;
  }
  .path > :global(.button:first-child) {
    margin-inline-start: calc(var(--space-3) * -1);
  }
  .buttons > :global(.button.bare:last-child),
  li > :global(.button.bare) {
    margin-inline-end: calc(var(--space-3) * -1);
  }
  .folder {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--space-3);
    width: 100%;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    text-align: start;
    cursor: pointer;
  }
  .folder :global(svg),
  .mark {
    color: var(--muted);
  }
  .folder:hover .name {
    text-decoration: underline;
    text-decoration-color: color-mix(in srgb, currentColor 40%, transparent);
    text-underline-offset: 3px;
  }
  /* The whole row takes a drop; only then does it show an edge. */
  .dropzone {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
    border-radius: var(--radius);
  }
  .dropzone p {
    flex: 1 1 11rem;
  }
  .drag-active {
    background: var(--sunken);
    box-shadow: var(--ring-selected);
  }
  .trouble {
    color: var(--danger);
  }
  .track {
    flex-basis: 100%;
    height: 4px;
    overflow: hidden;
    border-radius: var(--radius-pill);
    background: var(--control);
  }
  .track > div {
    height: 100%;
    border-radius: var(--radius-pill);
    background: var(--ink);
    transition: width var(--duration-fast) var(--ease-standard);
  }
  @media (forced-colors: active) {
    .share[aria-pressed='true'] {
      outline: 2px solid Highlight;
    }
    .track > div {
      background: Highlight;
    }
  }
</style>
