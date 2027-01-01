<script lang="ts" module>
  import type {
    EffectiveWorkCapabilities,
    WorkDisplayTarget,
    WorkIndicators,
    WorkPresentationTarget,
    WorkRole,
    WorkTheme,
  } from '../lib/webrtc/work';

  /** What the bar and its More menu show and do. */
  export interface WorkControls {
    role: WorkRole;
    capabilities: EffectiveWorkCapabilities;
    indicators: WorkIndicators;
    displays?: WorkDisplayTarget[];
    activeDisplayId?: string | null;
    presentations?: WorkPresentationTarget[];
    activePresentationId?: string | null;
    switchingPresentation?: boolean;
    muted?: boolean;
    audioBlocked?: boolean;
    volume?: number;
    fullscreen?: boolean;
    canFullscreen?: boolean;
    pinned?: boolean;
    theme?: WorkTheme;
    displayOpen?: boolean;
    audienceOpen?: boolean;
    diagnosticsOpen?: boolean;
    onswitchdisplay: (displayId: string) => void;
    ontoggledisplay?: () => void;
    onswitchpresentation: (presentationId: string) => void;
    ontogglemute: () => void;
    onresumeaudio?: () => void;
    onvolumechange?: (nextVolume: number) => void;
    ontogglemic: () => void;
    onhandoff: () => void;
    ontoggleaudience: () => void;
    ontogglediagnostics: () => void;
    ontogglefullscreen: () => void;
    ontogglepin: () => void;
    onthemechange: (next: WorkTheme) => void;
    onrestart: () => void;
    onend: () => void;
  }
</script>

<script lang="ts">
  /**
   * The bar over the live desktop: whose PC it is and where the keyboard goes, then one row of quiet
   * icon buttons grouped by space. It covers only its own width, opaque and without a blur, and what
   * few people need is behind More (WorkMenu.svelte).
   */
  import { onMount } from 'svelte';
  import WorkButton from './WorkButton.svelte';
  import WorkMenu from './WorkMenu.svelte';
  import WorkTool from './WorkTool.svelte';
  import WorkVolume from './WorkVolume.svelte';
  import WorkWhat from './WorkWhat.svelte';
  import { percent } from '../lib/i18n';
  import { INPUT_RELEASE_SHORTCUT_LABEL, formatRemainingGrant } from '../lib/webrtc/work';

  let {
    visible = true,
    hostName,
    generation,
    remainingGrantSec,
    clipboardOpen = false,
    clipboardUnread = false,
    filesOpen = false,
    activeTransferCount = 0,
    height = $bindable(0),
    onhold,
    onreleaseinput,
    ontoggleclipboard,
    onclipboardpaste,
    onclipboardcopy,
    ontogglefiles,
    onfiletransfer,
    ondisconnect,
    ...controls
  }: WorkControls & {
    visible?: boolean;
    hostName: string;
    generation: number;
    remainingGrantSec: number;
    clipboardOpen?: boolean;
    clipboardUnread?: boolean;
    filesOpen?: boolean;
    activeTransferCount?: number;
    height?: number;
    onhold?: (held: boolean) => void;
    onreleaseinput: () => void;
    ontoggleclipboard?: () => void;
    onclipboardpaste?: () => void;
    onclipboardcopy?: () => void;
    ontogglefiles?: () => void;
    onfiletransfer?: () => void;
    ondisconnect: () => void;
  } = $props();

  const uid = $props.id();
  const menuId = `${uid}-more`;

  let compact = $state(false);
  let narrow = $state(false);
  let menuOpen = $state(false);
  let bar = $state<HTMLDivElement>();

  const can = $derived(controls.capabilities);
  const indicators = $derived(controls.indicators);
  const controller = $derived(controls.role === 'controller');
  const pinned = $derived(controls.pinned === true);
  const nearExpiry = $derived(remainingGrantSec > 0 && remainingGrantSec <= 180);
  const display = $derived(controls.displays?.find((d) => d.id === controls.activeDisplayId) ?? controls.displays?.[0] ?? null);
  const watching = $derived(indicators.viewerCount);
  const standing = $derived(
    !controller
      ? ['View only', compact && watching > 0 && `${watching} watching`].filter(Boolean).join(' · ')
      : indicators.inputCaptured
        ? 'Keyboard on the PC'
        : 'Keyboard stays here',
  );

  /** What someone in front of the picture has to know without looking for it. */
  const alerts = $derived.by(() => {
    const found: { text: string; tone: 'danger' | 'warn' | '' }[] = [];
    if (indicators.recordingActive) found.push({ text: 'Recording', tone: 'danger' });
    if (indicators.microphoneActive) found.push({ text: 'Microphone on', tone: 'warn' });
    if (indicators.sharingDesktop) found.push({ text: 'Sharing desktop', tone: watching > 0 ? 'warn' : '' });
    if (compact && controller && watching > 0) found.push({ text: `${watching} watching`, tone: '' });
    if (nearExpiry) found.push({ text: formatRemainingGrant(remainingGrantSec), tone: 'warn' });
    return found;
  });

  function setMenuOpen(next: boolean) {
    menuOpen = next;
    onhold?.(next);
  }

  function closeMenu() {
    if (menuOpen) setMenuOpen(false);
  }

  const more = () => bar?.querySelector<HTMLButtonElement>('[aria-controls]');

  /** Every control closes the menu before it acts. What was pressed in the menu is gone then, so More holds the
      focus for a panel or question to give back. */
  function pick(action: () => void) {
    if (menuOpen) {
      closeMenu();
      more()?.focus({ preventScroll: true });
    }
    action();
  }

  function handleClipboardClick() {
    if (ontoggleclipboard) ontoggleclipboard();
    else if (can.clipboardWrite && onclipboardpaste) onclipboardpaste();
    else if (can.clipboardRead && onclipboardcopy) onclipboardcopy();
  }

  function handleFilesClick() {
    if (ontogglefiles) ontogglefiles();
    else onfiletransfer?.();
  }

  function handleAudioClick() {
    if (controls.audioBlocked && controls.onresumeaudio) controls.onresumeaudio();
    else controls.ontogglemute();
  }

  /** Left and right walk the bar's buttons; Tab works too. A slider and a menu keep their own keys. */
  function walk(event: KeyboardEvent) {
    const from = event.target;
    if (!(from instanceof HTMLButtonElement) || !bar || from.closest('.menu')) return;
    const step = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0;
    if (!step) return;
    const buttons = [...bar.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')].filter((b) => !b.closest('.menu'));
    const direction = getComputedStyle(bar).direction === 'rtl' ? -step : step;
    event.preventDefault();
    buttons.at((buttons.indexOf(from) + direction) % buttons.length)?.focus();
  }

  $effect(() => {
    if (!visible && !pinned && menuOpen) menuOpen = false;
  });

  onMount(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    // The whole row with the host's longest names needs about 1100 px.
    const compactMq = window.matchMedia('(max-width: 1199px)');
    const narrowMq = window.matchMedia('(max-width: 599px)');
    const syncViewport = () => {
      compact = compactMq.matches;
      narrow = narrowMq.matches;
    };
    syncViewport();
    compactMq.addEventListener('change', syncViewport);
    narrowMq.addEventListener('change', syncViewport);

    const onWindowPointerDown = (event: PointerEvent) => {
      if (!menuOpen) return;
      const target = event.target as Node | null;
      if (target && bar?.contains(target)) return;
      closeMenu();
    };
    const onWindowKeyDown = (event: KeyboardEvent) => {
      if (menuOpen && event.key === 'Escape') {
        event.preventDefault();
        closeMenu();
        more()?.focus();
      }
    };
    window.addEventListener('pointerdown', onWindowPointerDown, true);
    window.addEventListener('keydown', onWindowKeyDown, true);

    return () => {
      compactMq.removeEventListener('change', syncViewport);
      narrowMq.removeEventListener('change', syncViewport);
      window.removeEventListener('pointerdown', onWindowPointerDown, true);
      window.removeEventListener('keydown', onWindowKeyDown, true);
    };
  });
</script>

<div
  class="bar"
  class:hidden={!visible && !pinned}
  class:narrow
  role="toolbar"
  tabindex="-1"
  aria-label="Second desktop controls"
  data-generation={generation}
  bind:this={bar}
  bind:offsetHeight={height}
  onpointerenter={() => onhold?.(true)}
  onpointerleave={() => {
    if (!menuOpen) onhold?.(false);
  }}
  onfocusin={() => onhold?.(true)}
  onfocusout={() => {
    if (!menuOpen) onhold?.(false);
  }}
  onkeydown={walk}
>
  <div class="where">
    <bdi class="host">{hostName}</bdi>
    <span class="state">{standing}</span>
  </div>

  {#if alerts.length > 0}
    <ul class="alerts" aria-label="Status">
      {#each alerts as alert (alert.text)}<li class="alert num {alert.tone}">{alert.text}</li>{/each}
    </ul>
  {/if}

  {#if !compact && controller && (display || (controls.presentations?.length ?? 0) > 0)}
    <div class="group">
      <WorkWhat {...controls} />
      {#if display && controls.ontoggledisplay}
        <WorkTool
          icon="monitor"
          name="Display"
          fact={`${display.width} × ${display.height}${display.scalePercent ? ` · ${percent(display.scalePercent)}` : ''}`}
          pressed={controls.displayOpen === true}
          onclick={() => pick(controls.ontoggledisplay!)}
        />
      {/if}
    </div>
  {/if}

  {#if (can.playback && (!narrow || controls.audioBlocked)) || (!compact && can.microphone)}
    <div class="group">
      {#if can.playback}
        <WorkTool
          icon={controls.muted ? 'mute' : 'sound'}
          name={controls.audioBlocked ? 'Turn on sound' : 'Mute'}
          pressed={controls.muted === true}
          tone={controls.audioBlocked ? 'warn' : undefined}
          onclick={handleAudioClick}
        />
        {#if !compact}<div class="volume"><WorkVolume volume={controls.volume} muted={controls.muted} onchange={controls.onvolumechange} /></div>{/if}
      {/if}
      {#if !compact && can.microphone}
        <WorkTool icon="mic" name="Microphone" pressed={indicators.microphoneActive} onclick={() => pick(controls.ontogglemic)} />
      {/if}
    </div>
  {/if}

  <div class="group">
    {#if can.clipboardRead || can.clipboardWrite}
      <WorkTool
        icon="copy"
        name={clipboardUnread ? 'Clipboard, something new' : 'Clipboard'}
        dot={clipboardUnread}
        pressed={clipboardOpen}
        onclick={() => pick(handleClipboardClick)}
      />
    {/if}
    {#if can.filesRead || can.filesWrite}
      <WorkTool
        icon="folder"
        name={activeTransferCount > 0 ? `Files, ${activeTransferCount} moving` : 'Files'}
        count={activeTransferCount}
        pressed={filesOpen}
        onclick={() => pick(handleFilesClick)}
      />
    {/if}
    {#if !compact}
      <WorkTool
        icon="people"
        name={watching > 0 ? `People, ${watching} watching` : 'People'}
        count={watching}
        pressed={controls.audienceOpen === true}
        onclick={() => pick(controls.ontoggleaudience)}
      />
    {/if}
  </div>

  <div class="group">
    {#if controller}
      <WorkTool
        icon="keyboard"
        name="Release keyboard"
        fact={INPUT_RELEASE_SHORTCUT_LABEL}
        onclick={() => pick(onreleaseinput)}
      />
    {/if}
    {#if controls.canFullscreen && !narrow}
      <WorkTool icon="fullscreen" name="Full screen" pressed={controls.fullscreen === true} onclick={() => pick(controls.ontogglefullscreen)} />
    {/if}
    <WorkTool icon="menu" name="More" expanded={menuOpen} controls={menuId} edge={narrow ? 'end' : undefined} onclick={() => setMenuOpen(!menuOpen)} />
    <WorkTool icon="signout" name="Leave" fact="Your apps keep running" edge="end" onclick={() => pick(ondisconnect)} />
  </div>

  {#if can.handoff && !controller}
    <div class="take"><WorkButton variant="primary" onclick={() => pick(controls.onhandoff)}>Continue here</WorkButton></div>
  {/if}

  {#if menuOpen}<WorkMenu {...controls} id={menuId} {compact} {narrow} onpick={pick} />{/if}
</div>

<style>
  .bar {
    position: fixed;
    top: max(var(--space-2), env(safe-area-inset-top));
    inset-inline: var(--space-2);
    /* Over the panels, so the menu that hangs from it is too. */
    z-index: calc(var(--z-dock) + 1);
    display: flex;
    /* One row, unless long names leave no room for it: then a second one, never past the window. */
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-4);
    width: fit-content;
    margin-inline: auto;
    padding: var(--space-1);
    padding-inline-start: var(--space-4);
    border-radius: var(--radius-lg);
    background: var(--panel-raised);
    color: var(--ink);
    box-shadow: var(--edge), var(--shadow-raised);
    transition:
      opacity var(--duration-base) var(--ease-standard),
      transform var(--duration-base) var(--ease-standard);
  }
  .bar:focus {
    outline: none;
  }
  .hidden {
    opacity: 0;
    transform: translateY(calc(-100% - var(--space-4)));
    pointer-events: none;
  }
  .where {
    display: grid;
    /* As wide as its longer state, so the bar does not move when the keyboard changes hands. */
    min-width: 8.75rem;
    line-height: var(--leading-snug);
  }
  .host {
    max-width: 15rem;
    overflow: hidden;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .state {
    color: var(--muted);
    font-size: var(--text-xs);
    white-space: nowrap;
  }
  .alerts {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--space-3);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .alert {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    color: var(--ink-2);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    white-space: nowrap;
  }
  .alert::before {
    content: '';
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: currentColor;
  }
  .alert.warn {
    color: var(--warn);
  }
  .alert.danger {
    color: var(--danger);
  }
  .group {
    display: flex;
    flex: none;
    align-items: center;
    gap: 2px;
  }
  .group:empty {
    display: none;
  }
  .volume {
    width: 8.25rem;
  }
  .narrow {
    justify-content: flex-end;
    width: auto;
    column-gap: 0;
  }
  .narrow .where {
    flex: 1 1 0;
    min-width: 0;
  }
  /* Where the keys go is never cut: on a small phone, or in a longer language, it takes a second line. */
  .narrow .state {
    overflow-wrap: anywhere;
    text-wrap: balance;
    white-space: normal;
  }
  .narrow .alerts {
    order: 1;
    flex: 1 1 100%;
    padding: 0 var(--space-2) var(--space-1-5) 0;
  }
  .narrow .take {
    order: 2;
    flex: 1 1 100%;
    display: grid;
    padding: var(--space-1) 0 0;
    margin-inline-start: calc(var(--space-3) * -1);
  }
  @media (forced-colors: active) {
    .bar {
      border: 1px solid CanvasText;
    }
  }
</style>
