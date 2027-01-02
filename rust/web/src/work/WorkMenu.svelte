<script lang="ts">
  /**
   * What the bar keeps behind More: the controls a narrow window has no room for, what people set
   * once, and what ends the work. `compact` and `narrow` say what the bar itself leaves out.
   */
  import Icon, { type IconName } from '../components/Icon.svelte';
  import WorkSegments from './WorkSegments.svelte';
  import WorkVolume from './WorkVolume.svelte';
  import WorkWhat from './WorkWhat.svelte';
  import { percent } from '../lib/i18n';
  import type { WorkControls } from './WorkToolbar.svelte';
  import type { WorkTheme } from '../lib/webrtc/work';

  let {
    id,
    compact = false,
    narrow = false,
    onpick,
    ...bar
  }: WorkControls & {
    id?: string;
    compact?: boolean;
    narrow?: boolean;
    /** Closes the menu, then does what was picked. */
    onpick: (action: () => void) => void;
  } = $props();

  const THEMES: readonly { value: WorkTheme; label: string }[] = [
    { value: 'system', label: 'System' },
    { value: 'light', label: 'Light' },
    { value: 'dark', label: 'Dark' },
  ];
  const can = $derived(bar.capabilities);
  const controller = $derived(bar.role === 'controller');
  const display = $derived(bar.displays?.find((d) => d.id === bar.activeDisplayId) ?? bar.displays?.[0]);
  const watching = $derived(bar.indicators.viewerCount);
</script>

{#snippet row(icon: IconName, name: string, action: () => void, more: { fact?: string; pressed?: boolean; danger?: boolean } = {})}
  <button type="button" class="row" class:danger={more.danger} aria-pressed={more.pressed} onclick={() => onpick(action)}>
    <Icon name={icon} size={18} />
    <span class="words">{name}{#if more.fact}<span class="fact">{more.fact}</span>{/if}</span>
    {#if more.pressed}<Icon name="check" size={16} />{/if}
  </button>
{/snippet}

<div {id} class="menu" role="region" aria-label="More controls">
  {#if compact && controller && (display || (bar.presentations?.length ?? 0) > 0)}
    <div class="group">
      <div class="fields"><WorkWhat {...bar} wide onswitchpresentation={(next) => onpick(() => bar.onswitchpresentation(next))} /></div>
      {#if display && bar.ontoggledisplay}
        {@render row('monitor', 'Display', bar.ontoggledisplay, {
          fact: `${display.width} × ${display.height}${display.scalePercent ? ` · ${percent(display.scalePercent)}` : ''}`,
          pressed: bar.displayOpen,
        })}
      {/if}
    </div>
  {/if}

  {#if compact && (can.playback || can.microphone)}
    <div class="group">
      {#if can.playback}
        <div class="sound">
          <button type="button" class="mute" aria-pressed={bar.muted} onclick={() => (bar.audioBlocked && bar.onresumeaudio ? bar.onresumeaudio() : bar.ontogglemute())}>
            <Icon name={bar.muted ? 'mute' : 'sound'} size={18} />
            <span class="visually-hidden">{bar.audioBlocked ? 'Turn on sound' : 'Mute'}</span>
          </button>
          <WorkVolume volume={bar.volume} muted={bar.muted} onchange={bar.onvolumechange} />
        </div>
      {/if}
      {#if can.microphone}
        {@render row('mic', 'Microphone', bar.ontogglemic, { pressed: bar.indicators.microphoneActive })}
      {/if}
    </div>
  {/if}

  <div class="group">
    {#if compact}
      {@render row('people', 'People', bar.ontoggleaudience, { fact: watching ? `${watching} watching` : undefined, pressed: bar.audienceOpen })}
    {/if}
    {@render row('stats', 'Diagnostics', bar.ontogglediagnostics, { pressed: bar.diagnosticsOpen })}
    {#if narrow && bar.canFullscreen}
      {@render row('fullscreen', 'Full screen', bar.ontogglefullscreen, { pressed: bar.fullscreen })}
    {/if}
    {@render row('pin', 'Keep this bar in sight', bar.ontogglepin, { pressed: bar.pinned })}
    <div class="fields"><WorkSegments legend="Theme" options={THEMES} value={bar.theme ?? 'system'} onchange={bar.onthemechange} /></div>
  </div>

  {#if (can.handoff && controller) || can.restartWorkstation || can.endWorkstation}
    <div class="group">
      {#if can.handoff && controller}{@render row('devices', 'Hand off control', bar.onhandoff, { fact: 'Another device continues' })}{/if}
      {#if can.restartWorkstation}{@render row('refresh', 'Restart second desktop', bar.onrestart)}{/if}
      {#if can.endWorkstation}{@render row('power', 'End second desktop', bar.onend, { danger: true })}{/if}
    </div>
  {/if}
</div>

<style>
  .menu {
    position: absolute;
    top: calc(100% + var(--space-2));
    inset-inline-end: 0;
    z-index: var(--z-raised);
    width: min(20rem, 100%);
    max-height: calc(100dvh - var(--work-bar-space, 0px) - var(--space-5));
    overflow-y: auto;
    overscroll-behavior: contain;
    padding: var(--space-2);
    border-radius: var(--radius-lg);
    background: var(--panel-raised);
    color: var(--ink);
    box-shadow: var(--edge), var(--shadow-pop);
    animation: enter var(--duration-base) var(--ease-enter);
  }
  .group + .group {
    margin-top: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--line);
  }
  .fields {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
  }
  .row,
  .mute {
    border: 1px solid transparent;
    border-radius: var(--radius);
    background: none;
    color: var(--ink);
    cursor: pointer;
  }
  .row {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--space-3);
    width: 100%;
    padding: var(--space-2) var(--space-3);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    line-height: var(--leading-snug);
    text-align: start;
  }
  .row :global(svg:first-child),
  .mute {
    color: var(--ink-2);
  }
  .row:hover,
  .mute:hover {
    background: var(--control);
  }
  .row.danger,
  .row.danger :global(svg:first-child) {
    color: var(--danger);
  }
  .row.danger:hover {
    background: var(--danger-soft);
  }
  .words {
    display: grid;
  }
  .fact {
    color: var(--muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-regular);
  }
  .sound {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: var(--space-1);
    padding-inline-end: var(--space-3);
  }
  .mute {
    display: grid;
    place-items: center;
    padding: 0;
  }
  .mute[aria-pressed='true'] {
    background: var(--ink);
    color: var(--bg);
  }
  @keyframes enter {
    from {
      opacity: 0;
      transform: translateY(calc(var(--space-2) * -1));
    }
  }
  @media (max-width: 599px) {
    .menu {
      width: 100%;
    }
  }
  @media (forced-colors: active) {
    .menu {
      border: 1px solid CanvasText;
    }
    .mute[aria-pressed='true'] {
      outline: 2px solid Highlight;
    }
  }
</style>
