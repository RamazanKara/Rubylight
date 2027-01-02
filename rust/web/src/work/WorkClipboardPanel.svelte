<script lang="ts">
  /**
   * Text and pictures between this device's clipboard and the workstation's. Each move is a press
   * here: the page never reads this device's clipboard by itself.
   */
  import { onDestroy } from 'svelte';
  import WorkButton from './WorkButton.svelte';
  import WorkPanel, { revealFailure } from './WorkPanel.svelte';
  import FailureText from '../components/FailureText.svelte';
  import { errorMessage } from '../lib/errors';
  import {
    ALLOWED_CLIPBOARD_IMAGE_MIMES,
    formatTransferBytes,
    transcodeClipboardImageToPng,
    type EffectiveWorkCapabilities,
    type WorkBrowserCapabilities,
    type WorkClipboardImage,
  } from '../lib/webrtc/work';

  let {
    capabilities,
    browserCaps,
    attachmentToken = 0,
    attachmentSignal = null,
    receivedText = '',
    receivedImage = null,
    statusMessage = '',
    controlFailure = null,
    onsendtext,
    onsendimage,
    onrequesttext,
    onrequestimage,
    onlatefailure,
    onclose,
  }: {
    capabilities: EffectiveWorkCapabilities;
    browserCaps: WorkBrowserCapabilities;
    attachmentToken?: number;
    attachmentSignal?: AbortSignal | null;
    receivedText?: string;
    receivedImage?: WorkClipboardImage | null;
    statusMessage?: string;
    controlFailure?: string | null;
    onsendtext: (text: string) => Promise<void> | void;
    onsendimage: (mime: string, bytes: Uint8Array) => Promise<void> | void;
    onrequesttext: () => Promise<void> | void;
    onrequestimage: () => Promise<void> | void;
    onlatefailure: (title: string, detail?: string) => void;
    onclose: () => void;
  } = $props();

  const uid = $props.id();

  let draftText = $state('');
  let localFeedback = $state('');
  let localError = $state.raw<{ title: string; detail?: string; label: string; localOnly: boolean; recover: () => void } | null>(null);
  let busy = $state(false);
  let imageInput = $state<HTMLInputElement>();
  let textInput = $state<HTMLTextAreaElement>();
  let received = $state<HTMLPreElement>();
  let closed = false;
  onDestroy(() => (closed = true));
  let syncedToken = -1;

  $effect(() => {
    if (attachmentToken !== syncedToken) {
      syncedToken = attachmentToken;
      draftText = '';
      localFeedback = '';
      localError = null;
      busy = false;
    }
  });

  function isTokenActive(token: number, signal: AbortSignal | null): boolean {
    return token === attachmentToken && !signal?.aborted;
  }

  // Keep the draft, never the clipboard contents or a file in a retry callback.
  function fail(title: string, label: string, action: () => void, error?: unknown) {
    const token = attachmentToken;
    const signal = attachmentSignal;
    const detail = error === undefined ? undefined : errorMessage(error);
    if (closed) {
      onlatefailure(title, detail);
      return;
    }
    localError = {
      title, detail, label, localOnly: action === selectText || action === handleSaveReceivedImage,
      recover: () => {
        if (!isTokenActive(token, signal)) return;
        localError = null;
        action();
      },
    };
  }

  function editText() {
    textInput?.focus();
  }

  function choosePicture() {
    if (canWrite && canImage) imageInput?.click();
  }

  function selectText() {
    if (received) window.getSelection()?.selectAllChildren(received);
  }

  const canWrite = $derived(capabilities.clipboardWrite && controlFailure === null);
  const canRead = $derived(capabilities.clipboardRead);
  const canImage = $derived(capabilities.clipboardImage === true);
  const receivedImageUrl = $derived(
    receivedImage && receivedImage.mime === 'image/png' && receivedImage.dataBase64
      ? `data:image/png;base64,${receivedImage.dataBase64}`
      : '',
  );

  async function handleSendDraftText() {
    localError = null;
    localFeedback = '';
    if (!canWrite || !draftText) return;
    const token = attachmentToken;
    const signal = attachmentSignal;
    const text = draftText;
    busy = true;
    try {
      await onsendtext(text);
      if (!isTokenActive(token, signal)) return;
      localFeedback = `Sent ${text.length} characters.`;
    } catch (error) {
      if (!isTokenActive(token, signal)) return;
      fail('The second desktop couldn’t send the text.', 'Edit text', editText, error);
    } finally {
      if (isTokenActive(token, signal)) busy = false;
    }
  }

  async function handlePasteBrowserText() {
    localError = null;
    localFeedback = '';
    if (!canWrite) return;
    if (typeof navigator === 'undefined' || !navigator.clipboard?.readText) {
      fail('This browser couldn’t read the clipboard.', 'Edit text', editText);
      return;
    }
    const token = attachmentToken;
    const signal = attachmentSignal;
    busy = true;
    try {
      let text: string;
      try {
        text = await navigator.clipboard.readText();
      } catch (error) {
        if (!isTokenActive(token, signal)) return;
        fail('This browser couldn’t read the clipboard.', 'Edit text', editText, error);
        return;
      }
      if (closed || !isTokenActive(token, signal) || !canWrite) return;
      draftText = text;
      await onsendtext(text);
      if (!isTokenActive(token, signal)) return;
      localFeedback = 'Sent.';
    } catch (error) {
      if (!isTokenActive(token, signal)) return;
      fail('The second desktop couldn’t send the text.', 'Edit text', editText, error);
    } finally {
      if (isTokenActive(token, signal)) busy = false;
    }
  }

  async function sendImageBlob(blob: Blob, token = attachmentToken, signal = attachmentSignal) {
    localError = null;
    localFeedback = '';
    if (!canWrite || !canImage || !isTokenActive(token, signal)) return;
    busy = true;
    try {
      const { bytes } = await transcodeClipboardImageToPng(blob);
      if (closed || !isTokenActive(token, signal) || !canWrite) return;
      await onsendimage('image/png', bytes);
      if (!isTokenActive(token, signal)) return;
      localFeedback = `Sent the picture (${formatTransferBytes(bytes.byteLength)}).`;
    } catch (error) {
      if (!isTokenActive(token, signal)) return;
      fail('The second desktop couldn’t send the picture.', 'Choose picture…', choosePicture, error);
    } finally {
      if (isTokenActive(token, signal)) busy = false;
    }
  }

  async function handlePasteBrowserImage() {
    localError = null;
    localFeedback = '';
    if (!canWrite || !canImage) return;
    if (typeof navigator === 'undefined' || typeof navigator.clipboard?.read !== 'function') {
      fail('This browser couldn’t read the clipboard.', 'Choose picture…', choosePicture);
      return;
    }
    const token = attachmentToken;
    const signal = attachmentSignal;
    busy = true;
    try {
      const items = await navigator.clipboard.read();
      if (closed || !isTokenActive(token, signal) || !canWrite) return;
      for (const item of items) {
        const mime = item.types.find((type) => ALLOWED_CLIPBOARD_IMAGE_MIMES.has(type.toLowerCase()));
        if (mime) {
          const blob = await item.getType(mime);
          if (closed || !isTokenActive(token, signal)) return;
          await sendImageBlob(blob, token, signal);
          return;
        }
      }
      if (!isTokenActive(token, signal)) return;
      fail('There is no PNG, JPEG or WebP picture on your clipboard.', 'Choose picture…', choosePicture);
    } catch (error) {
      if (!isTokenActive(token, signal)) return;
      fail('This browser couldn’t read the clipboard.', 'Choose picture…', choosePicture, error);
    } finally {
      if (isTokenActive(token, signal)) busy = false;
    }
  }

  function handleDraftPaste(event: ClipboardEvent) {
    if (!canWrite || !canImage) return;
    const items = event.clipboardData?.items;
    if (!items) return;
    const token = attachmentToken;
    const signal = attachmentSignal;
    for (const item of items) {
      if (item.kind === 'file' && ALLOWED_CLIPBOARD_IMAGE_MIMES.has(item.type.toLowerCase())) {
        const file = item.getAsFile();
        if (file) {
          event.preventDefault();
          void sendImageBlob(file, token, signal);
          return;
        }
      }
    }
  }

  async function handleImagePicked(event: Event & { currentTarget: HTMLInputElement }) {
    const input = event.currentTarget;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    await sendImageBlob(file, attachmentToken, attachmentSignal);
  }

  async function handleRequestText() {
    localError = null;
    localFeedback = '';
    if (!canRead || controlFailure !== null) return;
    const token = attachmentToken;
    const signal = attachmentSignal;
    busy = true;
    try {
      await onrequesttext();
    } catch (error) {
      if (!isTokenActive(token, signal)) return;
      fail('The second desktop couldn’t get the text.', 'Try again', handleRequestText, error);
    } finally {
      if (isTokenActive(token, signal)) busy = false;
    }
  }

  async function handleRequestImage() {
    localError = null;
    localFeedback = '';
    if (!canRead || !canImage || controlFailure !== null) return;
    const token = attachmentToken;
    const signal = attachmentSignal;
    busy = true;
    try {
      await onrequestimage();
    } catch (error) {
      if (!isTokenActive(token, signal)) return;
      fail('The second desktop couldn’t get the picture.', 'Try again', handleRequestImage, error);
    } finally {
      if (isTokenActive(token, signal)) busy = false;
    }
  }

  async function handleCopyReceivedText() {
    localError = null;
    localFeedback = '';
    if (!receivedText) return;
    if (typeof navigator === 'undefined' || !navigator.clipboard?.writeText) {
      fail('This browser couldn’t copy the text.', 'Select text', selectText);
      return;
    }
    const token = attachmentToken;
    const signal = attachmentSignal;
    try {
      await navigator.clipboard.writeText(receivedText);
      if (!isTokenActive(token, signal)) return;
      localFeedback = 'Copied to this device.';
    } catch (error) {
      if (!isTokenActive(token, signal)) return;
      fail('This browser couldn’t copy the text.', 'Select text', selectText, error);
    }
  }

  async function handleCopyReceivedImage() {
    localError = null;
    localFeedback = '';
    if (!receivedImage || receivedImage.bytes.byteLength === 0) return;
    if (
      typeof navigator === 'undefined' ||
      typeof navigator.clipboard?.write !== 'function' ||
      typeof ClipboardItem === 'undefined'
    ) {
      fail('This browser couldn’t copy the picture.', 'Save', handleSaveReceivedImage);
      return;
    }
    const token = attachmentToken;
    const signal = attachmentSignal;
    try {
      // Construct Blob directly from already-decoded bytes — never call fetch(data:...),
      // which violates production CSP (`connect-src 'self'`).
      const copy = new Uint8Array(receivedImage.bytes.byteLength);
      copy.set(receivedImage.bytes);
      const blob = new Blob([copy.buffer], { type: 'image/png' });
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
      if (!isTokenActive(token, signal)) return;
      localFeedback = 'Copied to this device.';
    } catch (error) {
      if (!isTokenActive(token, signal)) return;
      fail('This browser couldn’t copy the picture.', 'Save', handleSaveReceivedImage, error);
    }
  }

  function handleSaveReceivedImage() {
    if (!canRead || !canImage || !receivedImage || !receivedImageUrl) return;
    localError = null;
    const anchor = document.createElement('a');
    anchor.href = receivedImageUrl;
    anchor.download = 'work-clipboard.png';
    anchor.click();
    localFeedback = 'Saved as work-clipboard.png.';
  }
</script>

<WorkPanel title="Clipboard" closeLabel="Close clipboard" lead="Nothing is read or sent until you press a button." {onclose}>
  {#if controlFailure !== null}
    <div class="notice danger" role="alert" {@attach revealFailure}>
      <FailureText title="Reconnect to the second desktop to use the clipboard again." detail={controlFailure} />
      <WorkButton onclick={onclose}>Close clipboard</WorkButton>
    </div>
  {/if}
  {#if localError && (controlFailure === null || localError.localOnly)}
    <div class="notice danger" role="alert" {@attach revealFailure}>
      <FailureText title={localError.title} detail={localError.detail} />
      <WorkButton disabled={busy} onclick={localError.recover}>{localError.label}</WorkButton>
    </div>
  {:else if localFeedback || (controlFailure === null && statusMessage)}
    <p class="said" role="status">{localFeedback || statusMessage}</p>
  {/if}

  {#if canWrite || draftText}
    <section aria-labelledby="{uid}-send">
      <h3 id="{uid}-send">To the private desktop</h3>
      <textarea
        bind:this={textInput}
        class="textarea"
        rows="3"
        aria-label="Text to send"
        bind:value={draftText}
        readonly={!canWrite}
        onpaste={handleDraftPaste}
        placeholder={canImage ? 'Type, or paste text or a picture' : 'Type, or paste text'}
      ></textarea>
      <div class="buttons">
        <WorkButton variant="primary" disabled={busy || !canWrite || !draftText} onclick={() => void handleSendDraftText()}>Send text</WorkButton>
        {#if browserCaps.clipboardRead}
          <WorkButton disabled={busy || !canWrite} onclick={() => void handlePasteBrowserText()}>Send copied text</WorkButton>
        {/if}
        {#if canImage}
          {#if browserCaps.clipboardImageRead}
            <WorkButton disabled={busy || !canWrite} onclick={() => void handlePasteBrowserImage()}>Send copied picture</WorkButton>
          {/if}
          <WorkButton disabled={busy || !canWrite} onclick={choosePicture}>Choose picture…</WorkButton>
          <input
            bind:this={imageInput}
            class="visually-hidden"
            type="file"
            disabled={!canWrite}
            accept="image/png,image/jpeg,image/webp"
            tabindex="-1"
            aria-label="Picture for the private desktop’s clipboard"
            onchange={handleImagePicked}
          />
        {/if}
      </div>
    </section>
  {/if}

  {#if canRead}
    <section aria-labelledby="{uid}-recv">
      <h3 id="{uid}-recv">From the private desktop</h3>
      <div class="buttons">
        <WorkButton disabled={busy || controlFailure !== null} onclick={() => void handleRequestText()}>Get text</WorkButton>
        {#if canImage}
          <WorkButton disabled={busy || controlFailure !== null} onclick={() => void handleRequestImage()}>Get picture</WorkButton>
        {/if}
      </div>

      {#if receivedText}
        <figure>
          <pre bind:this={received}>{receivedText}</pre>
          <figcaption>
            <span class="fact">{receivedText.length} characters</span>
            <WorkButton variant="ghost" icon="copy" onclick={() => void handleCopyReceivedText()}>Copy text</WorkButton>
          </figcaption>
        </figure>
      {/if}

      {#if receivedImage && receivedImageUrl}
        <figure>
          <img src={receivedImageUrl} alt="On the private desktop’s clipboard" />
          <figcaption>
            <span class="fact">{formatTransferBytes(receivedImage.byteLength)}</span>
            {#if browserCaps.clipboardImageWrite}
              <WorkButton variant="ghost" icon="copy" onclick={() => void handleCopyReceivedImage()}>Copy picture</WorkButton>
            {/if}
            <WorkButton variant="ghost" icon="download" onclick={handleSaveReceivedImage}>Save</WorkButton>
          </figcaption>
        </figure>
      {/if}
    </section>
  {/if}
</WorkPanel>

<style>
  .said {
    color: var(--ink-2);
    line-height: var(--leading-snug);
  }
  .textarea {
    font-family: inherit;
    font-size: var(--text);
  }
  figure {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    margin: 0;
  }
  figcaption {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
  }
  figcaption .fact {
    flex: 1;
  }
  pre {
    max-height: 9rem;
    margin: 0;
    padding: var(--space-3);
    overflow: auto;
    border-radius: var(--radius);
    background: var(--sunken);
    line-height: var(--leading-snug);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  img {
    display: block;
    max-width: 100%;
    max-height: 12rem;
    object-fit: contain;
    border-radius: var(--radius-sm);
  }
</style>
