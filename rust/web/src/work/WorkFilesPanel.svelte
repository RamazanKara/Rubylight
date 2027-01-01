<script lang="ts">
  /**
   * Files between this device and the workstation: what the PC offers, the folders its owner shares,
   * where a file from here may go, and how each one is doing.
   */
  import Icon from '../components/Icon.svelte';
  import FailureText from '../components/FailureText.svelte';
  import WorkButton from './WorkButton.svelte';
  import WorkPanel, { revealFailure } from './WorkPanel.svelte';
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
    reconnect = false,
    sharesReady = false,
    earlierFailures = 0,
    ondismissearlier,
    offers = [],
    transfers = [],
    transfersFull = false,
    onselectshare,
    onbrowse,
    onloadmore,
    onrefresh,
    ondownload,
    onacceptoffer,
    ondeclineoffer,
    onuploadfiles,
    oncanceltransfer,
    ondismissfailure,
    onclose,
  }: {
    capabilities: EffectiveWorkCapabilities;
    sharedFolders?: WorkSharedFolder[];
    activeShareId?: number | null;
    listing?: WorkFolderListing | null;
    loadingFolder?: boolean;
    loadingMore?: boolean;
    folderError?: string;
    reconnect?: boolean;
    sharesReady?: boolean;
    earlierFailures?: number;
    ondismissearlier: () => void;
    offers?: WorkFileOffer[];
    transfers?: WorkTransferRecord[];
    transfersFull?: boolean;
    onselectshare: (shareId: number) => void;
    onbrowse: (shareId: number, path: string) => void;
    onloadmore?: (shareId: number, path: string, cursor: string) => void;
    onrefresh: () => void;
    ondownload: (shareId: number, entry: WorkFolderEntry) => void;
    onacceptoffer: (offer: WorkFileOffer) => void;
    ondeclineoffer: (offer: WorkFileOffer) => void;
    onuploadfiles: (files: File[], shareId: number | null, path: string) => void;
    oncanceltransfer: (transferId: string) => void;
    ondismissfailure: (transferId: string) => void;
    onclose: () => void;
  } = $props();

  const uid = $props.id();
  let fileInput = $state<HTMLInputElement>();
  let foldersSection = $state<HTMLElement>();
  let dragActive = $state(false);
  let allTransfers = $state(false);
  /** Active transfers and undismissed failures stay in view when more files arrive. */
  const shownTransfers = $derived(allTransfers ? transfers :
    transfers.filter((item, i) => i < 3 || isActiveState(item.state) || troubled(item.state)));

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
  const canUploadHere = $derived(sharesReady && !reconnect && !transfersFull && uploadDestination.allowed);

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
    const label = `"${record.name}"`;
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
        return [up ? 'Saved on the private desktop' : 'Downloaded', size].filter(Boolean).join(' · ');
      case 'cancelled':
        return 'Cancelled';
      case 'rejected':
        return `The PC refused ${label}.`;
      case 'failed':
        return `${label} could not be moved.`;
    }
  }

  function troubled(state: WorkFileTransferState) {
    return state === 'failed' || state === 'rejected';
  }

  function refresh() {
    // The focused button goes away while the list loads. Keep Escape in this panel.
    foldersSection?.focus({ preventScroll: true });
    onrefresh();
  }

  function handlePickedFiles(event: Event & { currentTarget: HTMLInputElement }) {
    const input = event.currentTarget;
    const files = input.files ? Array.from(input.files) : [];
    input.value = '';
    if (input !== fileInput || !files.length || !canUploadHere || !uploadDestination.allowed) return;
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
    if (!canUploadHere || !uploadDestination.allowed) return;
    const files = event.dataTransfer?.files ? Array.from(event.dataTransfer.files) : [];
    if (files.length) {
      onuploadfiles(files, uploadDestination.shareId, uploadDestination.path);
    }
  }
</script>

<WorkPanel title="Files" closeLabel="Close files" {onclose}>
  {#if capabilities.filesRead && offers.length > 0 && !reconnect}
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
                disabled={transfersFull}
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

  {#if transfers.length > 0 || earlierFailures > 0}
    <section aria-labelledby="{uid}-transfers">
      <h3 id="{uid}-transfers">Transfers</h3>
      {#if earlierFailures}
        <div class="notice danger" role="status">
          <span>Earlier transfers that failed: {earlierFailures}</span>
          <WorkButton variant="ghost" icon="x" label="Dismiss earlier failures" onclick={ondismissearlier} />
        </div>
      {/if}
      <ul class="rows">
        {#each shownTransfers as item (item.transferId)}
          <li>
            <div class="what">
              {#if troubled(item.state)}
                <div class="fact trouble"><FailureText title={progress(item)} detail={item.message} /></div>
              {:else}
                <span class="name">{item.name}</span>
                <span class="fact num">{progress(item)}</span>
                {#if item.message && item.state === 'completed'}<span class="fact">{item.message}</span>{/if}
              {/if}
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
            {:else if troubled(item.state)}
              <WorkButton variant="ghost" icon="x" label="Dismiss" onclick={() => ondismissfailure(item.transferId)} />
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

  <section bind:this={foldersSection} tabindex="-1" aria-label="Shared folders">
    {#if reconnect || folderError}
      <div class="notice danger" role="alert" {@attach revealFailure}>
        {#if reconnect}
          <FailureText title="Reconnect to the second desktop to use files again." detail={folderError} />
          <WorkButton onclick={onclose}>Close files</WorkButton>
        {:else}
          <FailureText title="Could not load shared folders." detail={folderError} />
          <WorkButton icon="refresh" onclick={refresh}>Look again</WorkButton>
        {/if}
      </div>
    {/if}
    {#if !sharesReady && !folderError && !reconnect}
      <p class="quiet" role="status">Checking shared folders…</p>
    {:else if sharesReady && sharedFolders.length === 0 && !folderError && !reconnect}
      <p class="quiet">No folder is shared. On the PC, open Rubylight, go to Second desktop and share one.</p>
      <div class="buttons"><WorkButton icon="refresh" onclick={refresh}>Look again</WorkButton></div>
    {:else if sharesReady && sharedFolders.length && !reconnect}
      <div class="shares">
        <div class="folders" role="group" aria-label="Choose a folder">
          {#each sharedFolders as folder (folder.id)}
            <button type="button" class="share" aria-pressed={activeShare?.id === folder.id} onclick={() => onselectshare(folder.id)}>
              {folder.name}
              {#if folder.readOnly}<span class="fact">Read-only</span>{/if}
            </button>
          {/each}
        </div>
        {#if !folderError}
          <WorkButton variant="ghost" icon="refresh" label="Look again" onclick={refresh} />
        {/if}
      </div>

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
                      disabled={transfersFull}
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

  {#if capabilities.filesWrite && sharesReady && !reconnect}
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
              : 'Drop files here to put them on the private desktop’s clipboard.'}
          </p>
          <WorkButton icon="upload" disabled={transfersFull} onclick={() => fileInput?.click()}>Choose files…</WorkButton>
          {#key uploadDestination}
            <input
              bind:this={fileInput}
              class="visually-hidden"
              type="file"
              disabled={transfersFull}
              multiple
              tabindex="-1"
              aria-label="Files to upload"
              onchange={handlePickedFiles}
            />
          {/key}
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
