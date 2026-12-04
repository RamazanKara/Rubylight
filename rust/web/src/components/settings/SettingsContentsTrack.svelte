<script lang="ts">
  import Icon from '../Icon.svelte';
  import { groupAnchor } from '../../lib/settings-schema';
  import { prefersReducedMotion, scrollSectionIntoTrack } from './settings-page';

  let {
    sections,
    current,
    onjump,
  }: {
    sections: string[];
    current: string;
    onjump: (event: MouseEvent, name: string) => void;
  } = $props();

  let track = $state<HTMLElement>();
  let more = $state({ start: false, end: false });

  function measure() {
    if (!track) return;
    const hidden = Math.max(0, track.scrollWidth - track.clientWidth);
    const at = Math.abs(track.scrollLeft);
    more = { start: at > 1, end: at < hidden - 1 };
  }

  function scrollForward() {
    if (!track) return;
    track.scrollBy({
      left: Math.max(120, Math.round(track.clientWidth * 0.65)),
      behavior: prefersReducedMotion() ? 'auto' : 'smooth',
    });
  }

  $effect(() => {
    void sections;
    if (!track || typeof ResizeObserver === 'undefined') {
      measure();
      return;
    }
    const observer = new ResizeObserver(measure);
    observer.observe(track);
    measure();
    return () => observer.disconnect();
  });

  // Keep the current section's link in view in a contents bar that scrolls sideways.
  $effect(() => {
    void sections;
    scrollSectionIntoTrack(track, current);
    measure();
  });
</script>

<div class="track-wrap">
  <div
    class="track"
    class:more-start={more.start}
    class:more-end={more.end}
    bind:this={track}
    onscroll={measure}
  >
    {#each sections as name (name)}
      <a
        href="#{groupAnchor(name)}"
        data-section={name}
        aria-current={current === name ? 'location' : undefined}
        onclick={(event) => onjump(event, name)}
      >{name}</a>
    {/each}
  </div>
  {#if more.end}
    <button
      type="button"
      class="scroll-cue"
      aria-label="Scroll sections right"
      onclick={scrollForward}
    >
      <Icon name="chevron" size={16} />
    </button>
  {/if}
</div>

<style>
  .track-wrap {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    min-width: 0;
  }
  .track {
    display: flex;
    flex: 1 1 auto;
    flex-wrap: wrap;
    gap: 2px var(--space-1);
    min-width: 0;
  }
  .track::-webkit-scrollbar {
    display: none;
  }
  .track a {
    display: inline-flex;
    align-items: center;
    flex: none;
    min-height: var(--control-height);
    padding: 0 calc(var(--space-4) - 2px);
    border: 1px solid transparent;
    border-radius: var(--radius-pill);
    color: var(--ink-2);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    text-decoration: none;
    white-space: nowrap;
    transition: background var(--duration-fast), color var(--duration-fast);
  }
  .track a:hover {
    background: var(--panel);
    color: var(--ink);
  }
  .track a[aria-current='location'] {
    border-color: var(--line-strong);
    background: var(--panel);
    color: var(--ink);
  }
  .scroll-cue {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--control-height);
    height: var(--control-height);
    padding: 0;
    border: 0;
    border-radius: var(--radius-pill);
    background: transparent;
    color: var(--ink-2);
    cursor: pointer;
    transition: background var(--duration-fast), color var(--duration-fast);
  }
  .scroll-cue:hover {
    background: var(--panel);
    color: var(--ink);
  }
  .scroll-cue:focus-visible {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: calc(var(--focus-width) * -1);
  }
  @container (max-width: 720px) {
    /* Only edges that overflow fade out, with a chevron cue when more sections wait ahead. */
    .track {
      flex-wrap: nowrap;
      overflow-x: auto;
      scrollbar-width: none;
      scroll-padding-inline: var(--space-6);
    }
    .track.more-end {
      mask-image: linear-gradient(to left, transparent, var(--mask-solid) var(--space-7));
    }
    .track.more-start {
      mask-image: linear-gradient(to right, transparent, var(--mask-solid) var(--space-7));
    }
    .track.more-start.more-end {
      mask-image: linear-gradient(
        to right,
        transparent,
        var(--mask-solid) var(--space-7),
        var(--mask-solid) calc(100% - var(--space-7)),
        transparent
      );
    }
  }
</style>
