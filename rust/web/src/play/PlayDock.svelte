<script lang="ts">
  /**
   * The play dock: the stream's controls on one deck, hidden while the game plays. Holding Back,
   * Escape or the pad's left centre button for a second opens it, and so does the handle at the
   * top edge.
   *
   * It floats over live video, so its surfaces are solid media tokens: no `backdrop-filter`, which
   * stalls the compositor of TV browsers. Every control is 44 px or taller and carries `data-nav`,
   * so a remote, a pad and the arrow keys move over it (Play.svelte's `move`).
   */
  import { onDestroy } from 'svelte';
  import Icon, { type IconName } from '../components/Icon.svelte';
  import { CHORDS } from '../lib/webrtc/input';
  import PlayGlyphBar from './PlayGlyphBar.svelte';
  import type { InputSource } from './play-input-source';

  let {
    title,
    picture,
    codecs = [],
    codec = '',
    sizes = [],
    size = '',
    rates = [],
    rate = 0,
    bitrates = [],
    bitrate = 0,
    recommended = false,
    recommendedPicture = '',
    muted,
    volume = 1,
    stats,
    fullscreen,
    canFullscreen,
    pointerLock = false,
    canPointerLock = false,
    trackpad = false,
    screenPad = false,
    sharper = false,
    nintendoLayout = false,
    dropped = '',
    source,
    box = $bindable(),
    onresume,
    oncodec,
    onsize,
    onrate,
    onbitrate,
    onrecommended,
    oncopydiagnostics,
    onvolume,
    onfullscreen,
    onpointerlock,
    ontrackpad,
    onscreenpad,
    onsharper,
    onnintendo,
    onmute,
    onstats,
    ontype,
    onchord,
    ondisconnect,
    onquit,
  }: {
    /** The game that plays. */
    title: string;
    /** The picture in words: "HEVC · 1080p60". */
    picture: string;
    /** Receivable video codecs when more than one is offered. */
    codecs?: readonly { id: string; name: string }[];
    /** Active codec id. */
    codec?: string;
    /** Offered stream resolutions for the active codec when more than one exists. */
    sizes?: readonly { id: string; label: string }[];
    /** Active resolution id ("1920x1080"). */
    size?: string;
    /** Offered frame rates for the active codec and resolution when more than one exists. */
    rates?: readonly { fps: number; label: string }[];
    /** Active frame rate in fps. */
    rate?: number;
    /** Bitrates to choose from, 0 for automatic. */
    bitrates?: readonly { kbps: number; label: string }[];
    /** Active bitrate in kbps. */
    bitrate?: number;
    /** True when the active stream already uses the hardware-recommended default with no saved override. */
    recommended?: boolean;
    /** Human-readable description of the recommended picture default (e.g. "HEVC · 1080p60"). */
    recommendedPicture?: string;
    muted: boolean;
    /** Stream output volume in [0, 1], synchronized with mute. */
    volume?: number;
    /** Whether the stats capsule shows. */
    stats: boolean;
    fullscreen: boolean;
    /** False where the browser has no full screen (an iPhone). */
    canFullscreen: boolean;
    /** Whether clicking the picture locks the mouse for relative FPS motion. */
    pointerLock?: boolean;
    /** False where the browser has no Pointer Lock API. */
    canPointerLock?: boolean;
    /** Whether a finger on the picture works as on a touchpad. */
    trackpad?: boolean;
    /** Whether the on-screen controls show. */
    screenPad?: boolean;
    /** Whether the picture is enlarged and sharpened with WebGPU. */
    sharper?: boolean;
    /** Whether Nintendo pads go by the letters on their buttons. */
    nintendoLayout?: boolean;
    /** Which controls the PC does not take from this device; empty when it takes all. */
    dropped?: string;
    /** The input in the player's hands, for the hints under the controls. */
    source: InputSource;
    /** The dock's element, for the page's focus moves. */
    box?: HTMLElement;
    onresume: () => void;
    oncodec?: (id: string) => void;
    onsize?: (id: string) => void;
    onrate?: (fps: number) => void;
    onbitrate?: (kbps: number) => void;
    onrecommended?: () => void;
    oncopydiagnostics?: () => Promise<boolean | void> | boolean | void;
    onvolume?: (value: number) => void;
    onfullscreen: () => void;
    onpointerlock?: () => void;
    ontrackpad?: () => void;
    onscreenpad?: () => void;
    /** None where the browser cannot draw the picture with WebGPU. */
    onsharper?: () => void;
    onnintendo?: () => void;
    onmute: () => void;
    onstats: () => void;
    /** Opens the field for text; none where the page cannot send any. */
    ontype?: () => void;
    /** Presses keys on the PC together, given by their DOM codes. */
    onchord?: (codes: readonly string[]) => void;
    ondisconnect: () => void;
    onquit: () => void;
  } = $props();

  const showCodecs = $derived(codecs.length > 1 && Boolean(oncodec));
  const showSizes = $derived(sizes.length > 1 && Boolean(onsize));
  const showRates = $derived(rates.length > 1 && Boolean(onrate));
  const showBitrates = $derived(bitrates.length > 1 && Boolean(onbitrate));
  /** Offered only while the picture is another one: there is nothing to go back to otherwise. */
  const showRecommended = $derived(Boolean(onrecommended) && !recommended);
  const showPictureRow = $derived(showCodecs || showSizes || showRates || showBitrates || showRecommended);
  const shownVolume = $derived(muted ? 0 : Math.max(0, Math.min(1, volume)));
  const volumePercent = $derived(Math.round(shownVolume * 100));

  let confirmQuit = $state(false);
  let diagCopied = $state(false);
  let diagTimer: ReturnType<typeof setTimeout> | undefined;

  async function handleCopyDiagnostics() {
    if (!oncopydiagnostics) return;
    try {
      const ok = await oncopydiagnostics();
      if (ok === false) return;
      diagCopied = true;
      clearTimeout(diagTimer);
      diagTimer = setTimeout(() => (diagCopied = false), 1800);
    } catch {
      diagCopied = false;
    }
  }

  onDestroy(() => {
    clearTimeout(diagTimer);
  });

  // A native <dialog>: the browser traps Tab inside it and Escape fires cancel, which resumes the game.
  let element = $state<HTMLDialogElement>();
  /** No showModal (an old TV browser): the dock renders as a plain overlay instead of claiming to be modal. */
  let fallback = $state(false);
  $effect(() => {
    box = element;
    if (!element || element.open) return;
    if (typeof element.showModal === 'function') {
      try {
        element.showModal();
        return;
      } catch {
        // Fall through to the overlay rendering below.
      }
    }
    fallback = true;
    element.setAttribute('open', '');
  });
  function cancel(event: Event) {
    event.preventDefault();
    onresume();
  }
  function escape(event: KeyboardEvent) {
    if (fallback && event.key === 'Escape') {
      event.preventDefault();
      onresume();
    }
  }

  function pressQuit() {
    if (!confirmQuit) {
      confirmQuit = true;
      return;
    }
    confirmQuit = false;
    onquit();
  }
</script>

{#snippet toggle(icon: IconName, label: string, on: boolean, action: () => void)}
  <button class="control" data-nav aria-pressed={on} onclick={action}>
    <Icon name={icon} />
    <span class="label">{label}</span>
    <span class="switch" aria-hidden="true"></span>
  </button>
{/snippet}

{#snippet options(name: string, label: string, items: readonly { id: string | number; label: string }[], active: string | number, choose: (id: string | number) => void)}
  <div class="line" role="group" aria-label={name}>
    <span class="line-label">{label}</span>
    <div class="options">
      {#each items as item (item.id)}
        <button type="button" class="option" data-nav aria-pressed={item.id === active} onclick={() => item.id !== active && choose(item.id)}>{item.label}</button>
      {/each}
    </div>
  </div>
{/snippet}

<dialog class="scrim" class:fallback bind:this={element} aria-label="Stream menu" aria-modal={fallback ? undefined : true} oncancel={cancel} onkeydown={escape}>
  <!-- A click beside the dock goes back to the game, as Back does. -->
  <button class="away" tabindex="-1" aria-hidden="true" onclick={onresume}></button>
  <div class="dock">
    <header>
      <div class="what">
        <h2>{title || 'Game'}</h2>
        {#if picture}<p class="picture">{picture}</p>{/if}
      </div>
      <!-- First in the page's order, so opening the menu and pressing OK is a safe way back. -->
      <button class="control primary" data-nav onclick={() => { confirmQuit = false; onresume(); }}>
        <Icon name="play" />
        <span class="label">Back to game</span>
      </button>
    </header>
    {#if dropped}<p class="picture">{dropped}</p>{/if}
    <div class="controls">
      {#if canFullscreen}{@render toggle('fullscreen', 'Full screen', fullscreen, onfullscreen)}{/if}
      {#if canPointerLock && source !== 'touch' && onpointerlock}{@render toggle('lock', 'Lock mouse', pointerLock, onpointerlock)}{/if}
      {#if source === 'touch' && ontrackpad}{@render toggle('trackpad', 'Trackpad', trackpad, ontrackpad)}{/if}
      {#if source === 'touch' && onscreenpad}{@render toggle('gamepad', 'On-screen controls', screenPad, onscreenpad)}{/if}
      {#if source === 'nintendo' && onnintendo}{@render toggle('gamepad', 'Nintendo button layout', nintendoLayout, onnintendo)}{/if}
      {@render toggle(muted ? 'mute' : 'sound', 'Sound', !muted, onmute)}
      {#if onsharper}{@render toggle('image', 'Sharper picture', sharper, onsharper)}{/if}
      {@render toggle('stats', 'Stats', stats, onstats)}
      {#if ontype}
        <button class="control" data-nav onclick={ontype}>
          <Icon name="keyboard" />
          <span class="label">Type text</span>
        </button>
      {/if}
    </div>
    {#if showPictureRow || onvolume || onchord}
      <div class="lines">
        {#if onvolume}
          <div class="line" role="group" aria-label="Stream volume">
            <span class="line-label">Volume</span>
            <div class="volume">
              <input
                type="range"
                data-nav
                aria-label="Stream volume"
                aria-valuetext="{volumePercent}%"
                min="0"
                max="1"
                step="0.05"
                value={shownVolume}
                oninput={(event) => onvolume(Number(event.currentTarget.value))}
              />
              <span class="volume-value num" aria-hidden="true">{volumePercent}%</span>
            </div>
          </div>
        {/if}
        {#if onchord}
          <div class="line" role="group" aria-label="Keys to press on the PC">
            <span class="line-label">Keys</span>
            <div class="options">
              {#each CHORDS as chord (chord.name)}
                <button type="button" class="option" data-nav onclick={() => onchord(chord.codes)}>{chord.name}</button>
              {/each}
            </div>
          </div>
        {/if}
        {#if showSizes && onsize}{@render options('Resolution', 'Resolution', sizes, size, (id) => onsize(String(id)))}{/if}
        {#if showRates && onrate}{@render options('Frame rate', 'Frame rate', rates.map((item) => ({ id: item.fps, label: item.label })), rate, (id) => onrate(Number(id)))}{/if}
        {#if showBitrates && onbitrate}{@render options('Bitrate in Mbps', 'Bitrate', bitrates.map((item) => ({ id: item.kbps, label: item.label })), bitrate, (id) => onbitrate(Number(id)))}{/if}
        {#if showCodecs && oncodec}{@render options('Video codec', 'Codec', codecs.map((item) => ({ id: item.id, label: item.name })), codec, (id) => oncodec(String(id)))}{/if}
        {#if showRecommended && onrecommended}
          <div class="line" role="group" aria-label="Picture quality reset">
            <span class="line-label"></span>
            <div class="options">
              <button type="button" class="option" data-nav onclick={() => onrecommended()}>
                Use Recommended{recommendedPicture ? ` (${recommendedPicture})` : ''}
              </button>
            </div>
          </div>
        {/if}
      </div>
    {/if}
    <div class="controls leave">
      <button class="control" data-nav onclick={() => { confirmQuit = false; ondisconnect(); }}>
        <Icon name="signout" />
        <span class="label">Disconnect</span>
        <span class="detail">The game keeps running</span>
      </button>
      <button class="control danger" class:confirming={confirmQuit} data-nav onclick={pressQuit} onblur={() => (confirmQuit = false)}>
        <Icon name="power" />
        <span class="label">{confirmQuit ? 'Confirm quit?' : 'Quit game'}</span>
        <span class="detail">{confirmQuit ? 'Press again to close on PC' : 'Closes it on the PC'}</span>
      </button>
    </div>
    <footer>
      <PlayGlyphBar {source} context="dock" />
      {#if oncopydiagnostics}
        <button type="button" class="diagnostics" data-nav onclick={handleCopyDiagnostics}>
          <Icon name={diagCopied ? 'check' : 'copy'} size={15} />
          <span>{diagCopied ? 'Copied' : 'Copy diagnostics'}</span>
        </button>
        <span class="visually-hidden" role="status">{diagCopied ? 'Copied stream diagnostics.' : ''}</span>
      {/if}
    </footer>
  </div>
</dialog>

<style>
  /* Dims the picture without blurring it. */
  .scrim {
    /* A top-layer <dialog>: fixed to the viewport, and no UA dialog chrome. */
    position: fixed;
    inset: 0;
    z-index: var(--z-overlay);
    width: auto;
    height: auto;
    max-width: none;
    max-height: none;
    margin: 0;
    border: 0;
    display: grid;
    align-items: end;
    justify-items: center;
    padding: 5vh 5vw;
    box-sizing: border-box;
    background: var(--media-scrim);
    overflow: auto;
  }
  .scrim::backdrop {
    background: transparent;
  }
  /* Without showModal the element carries `open` but is no top-layer modal; the fixed positioning above still covers the picture. */
  .scrim.fallback {
    display: grid;
  }
  .away {
    position: absolute;
    inset: 0;
    border: 0;
    background: none;
    cursor: default;
  }
  .dock {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 1.2em;
    box-sizing: border-box;
    width: min(50em, 100%);
    padding: 1.5em;
    border-radius: var(--radius-xl);
    background: var(--media-panel);
    box-shadow: var(--media-edge), var(--media-shadow);
    color: var(--media-ink);
    animation: rise var(--duration-base) var(--ease-standard);
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(1em);
    }
  }
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.8em 1.5em;
    min-width: 0;
  }
  .what {
    min-width: 0;
  }
  h2,
  p {
    margin: 0;
  }
  h2 {
    overflow: hidden;
    font-size: 1.5em;
    letter-spacing: var(--tracking-display);
    line-height: var(--leading-tight);
    text-overflow: ellipsis;
  }
  .picture {
    color: var(--media-idle);
    font-size: 0.8em;
    font-variant-numeric: tabular-nums;
  }
  .controls {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 9.6em), 1fr));
    gap: 0.6em;
  }
  .control {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: 0 0.65em;
    min-height: max(44px, 3.4em);
    padding: 0.5em 0.95em;
    border: 0;
    border-radius: var(--radius);
    background: var(--media-panel-raised);
    color: var(--media-ink);
    font: inherit;
    font-size: 0.85em;
    font-weight: var(--weight-semibold);
    text-align: start;
    cursor: pointer;
    transition: background-color var(--duration-fast) var(--ease-standard);
  }
  .control :global(svg) {
    width: 1.3em;
    height: 1.3em;
  }
  .label {
    overflow-wrap: break-word;
  }
  /* Two columns on a phone break translated names in the middle of a word. */
  @media (max-width: 30em) {
    :global(:root:not(:lang(en))) .controls {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .detail {
    grid-column: 2;
    color: var(--media-idle);
    font-size: 0.85em;
    font-weight: var(--weight-regular);
  }
  .leave .control :global(svg) {
    grid-row: span 2;
  }
  .control:hover,
  .option:hover {
    background: var(--media-control);
  }
  .primary,
  .primary:hover {
    grid-template-columns: auto auto;
    padding-inline: 1.3em;
    background: var(--media-accent);
    color: var(--media-accent-ink);
  }
  .primary:hover {
    background: var(--media-accent-strong);
  }
  .danger .label {
    color: var(--media-danger);
  }
  .danger.confirming {
    background: color-mix(in srgb, var(--media-danger) 24%, var(--media-panel));
  }
  .danger.confirming .detail {
    color: var(--media-ink-2);
  }
  /* The same switch as everywhere: ruby while it is on. */
  .switch {
    position: relative;
    width: 2.5em;
    height: 1.45em;
    border-radius: var(--radius-pill);
    background: var(--media-control);
    transition: background-color var(--duration-fast) var(--ease-standard);
  }
  .switch::before {
    content: '';
    position: absolute;
    inset-block: 0.2em;
    inset-inline-start: 0.2em;
    width: 1.05em;
    border-radius: 50%;
    background: var(--media-ink-2);
    transition: transform var(--duration-fast) var(--ease-spring);
  }
  .control[aria-pressed='true'] .switch {
    background: var(--media-accent);
  }
  .control[aria-pressed='true'] .switch::before {
    background: var(--media-ink);
    transform: translateX(1.05em);
  }
  .lines {
    display: grid;
    gap: 0.25em;
  }
  .line {
    display: grid;
    grid-template-columns: 6.5em minmax(0, 1fr);
    align-items: center;
    gap: 0 1em;
    min-height: max(44px, 2.6em);
  }
  .line-label {
    color: var(--media-idle);
    font-size: 0.85em;
  }
  .options {
    display: flex;
    flex-wrap: wrap;
    gap: 0.3em;
  }
  .option {
    min-height: max(44px, 2.6em);
    padding: 0.3em 0.95em;
    border: 0;
    border-radius: var(--radius);
    background: none;
    color: var(--media-ink-2);
    font: inherit;
    font-size: 0.85em;
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .option[aria-pressed='true'] {
    background: var(--media-control-hover);
    color: var(--media-ink);
    font-weight: var(--weight-semibold);
  }
  .volume {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 3em;
    align-items: center;
    gap: 0.8em;
  }
  .volume input {
    width: 100%;
    min-height: max(44px, 2.3em);
    margin: 0;
    background: none;
    accent-color: var(--media-accent);
    cursor: pointer;
  }
  .volume-value {
    color: var(--media-ink-2);
    font-size: 0.85em;
    text-align: end;
  }
  footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.4em 1em;
  }
  .diagnostics {
    display: inline-flex;
    align-items: center;
    gap: 0.5em;
    min-height: 44px;
    margin-inline-start: auto;
    padding: 0.2em 0.8em;
    border: 0;
    border-radius: var(--radius);
    background: none;
    color: var(--media-idle);
    font: inherit;
    font-size: 0.75em;
    cursor: pointer;
  }
  .diagnostics:hover {
    color: var(--media-ink);
  }
  .control:focus,
  .option:focus,
  .diagnostics:focus,
  .volume input:focus {
    outline: 3px solid var(--media-focus);
    outline-offset: 3px;
  }
  @media (max-width: 520px) {
    .scrim {
      padding: var(--space-2);
    }
    .dock {
      gap: 1em;
      padding: 1em;
    }
    header .primary {
      width: 100%;
      justify-content: center;
    }
    .controls {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    /* Two to a row leave a phone no room to spare: a label must not break inside a word. */
    .control {
      gap: 0 0.4em;
      padding-inline: 0.55em;
    }
    .control .switch {
      font-size: 0.85em;
    }
    .line {
      grid-template-columns: minmax(0, 1fr);
      gap: 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .dock {
      animation: none;
    }
  }
</style>
