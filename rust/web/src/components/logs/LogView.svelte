<script lang="ts">
  import { tick, untrack } from 'svelte';
  import Button from '../Button.svelte';
  import EmptyState from '../EmptyState.svelte';
  import { indexOfId, markedRange, pieces, type LogLine } from './logtext';

  let {
    lines,
    pattern,
    matched,
    current,
    placeholder,
    empty = null,
    follow = $bindable(true),
  }: {
    lines: LogLine[];
    pattern: RegExp | null;
    /** Ids of the lines that contain a match. Their matches are marked near the view and on the current match's line. */
    matched: Set<number>;
    current: { id: number; n: number } | null;
    /** Shown instead of the lines when set. */
    placeholder: string;
    /** The log holds nothing to show (empty, or nothing at the chosen level): an icon card says so. */
    empty?: { title: string; text: string } | null;
    /** Keep the newest line in view. */
    follow?: boolean;
  } = $props();

  /** Lines either side of the one in view whose matches are marked. */
  const MARK_SPAN = 200;
  /** How far the view moves before other lines are marked: more than half a tall window stays covered. */
  const MARK_SLACK = 60;

  /** Lines drawn above and below the view, so a fast scroll does not show blank rows. */
  const OVERSCAN = 40;
  /** Where lines wrap (LogView's narrow layout), they have no fixed height and all of them are drawn. */
  const WRAPS = '(max-width: 520px)';

  let scroller = $state<HTMLDivElement>();
  let height = $state(480);
  let top = $state(0);
  /** Height of one line in px, measured once one is drawn. */
  let row = $state(20.8);
  let wraps = $state(typeof matchMedia === 'function' && matchMedia(WRAPS).matches);
  $effect(() => {
    if (typeof matchMedia !== 'function') return;
    const query = matchMedia(WRAPS);
    const change = () => (wraps = query.matches);
    query.addEventListener('change', change);
    return () => query.removeEventListener('change', change);
  });

  // Up to 5000 lines: drawing all of them made each update, filter and search lay out every one.
  const end = $derived(wraps ? lines.length : Math.min(lines.length, Math.ceil((top + height) / row) + OVERSCAN));
  const start = $derived(wraps ? 0 : Math.max(0, Math.min(end, Math.floor(top / row) - OVERSCAN)));
  const drawn = $derived(wraps ? lines : lines.slice(start, end));
  /** The longest line in characters: the font is monospaced, so lines not drawn still set the scroll width. */
  const widest = $derived(lines.reduce((most, line) => Math.max(most, line.text.length), 0));

  function measure() {
    const line = scroller?.querySelector<HTMLElement>('.line');
    const size = line?.getBoundingClientRect().height;
    if (size && Math.abs(size - row) > 0.01) row = size;
  }
  /** Id of the line the marked lines are centred on. */
  let anchor = $state(0);
  const marked = $derived(markedRange(lines, anchor, MARK_SPAN));

  // Moves the marked lines to the line in the middle of the view, once it has moved far enough.
  function locate() {
    if (!scroller || !pattern) return;
    const box = scroller.getBoundingClientRect();
    const line = document.elementFromPoint(box.left + 24, box.top + box.height / 2)?.closest<HTMLElement>('.line');
    const id = Number(line?.dataset.id);
    if (!id || !scroller.contains(line ?? null)) return;
    if (Math.abs(indexOfId(lines, id) - indexOfId(lines, anchor)) > MARK_SLACK) anchor = id;
  }

  // Fill the window below the toolbar; the page itself should not scroll.
  function fit() {
    if (!scroller) return;
    const offset = scroller.getBoundingClientRect().top + window.scrollY;
    const main = scroller.closest('main');
    const bottom = main ? parseFloat(getComputedStyle(main).paddingBottom) || 0 : 24;
    height = Math.max(280, Math.floor(window.innerHeight - offset - bottom));
    measure();
  }

  $effect(() => {
    // Content above (a pairing request, a wrapped toolbar) moves the viewer.
    const main = scroller?.closest('main');
    if (!main) return;
    let frame = 0;
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(fit);
    });
    observer.observe(main);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
  });

  $effect(() => {
    void lines;
    void height;
    void pattern;
    if (follow && scroller) {
      scroller.scrollTop = scroller.scrollHeight;
      // Drawn before the scroll event comes, or the new lines show blank for a frame.
      top = scroller.scrollTop;
    }
    measure();
    // New lines push the old ones up without a scroll event.
    locate();
  });

  $effect(() => {
    if (!current || !scroller) return;
    const at = current;
    // The current match may be on a line that is not drawn: bring it into the drawn range first.
    // Untracked, so scrolling away from the match does not pull the view back to it.
    untrack(() => {
      if (wraps || !scroller) return;
      const index = indexOfId(lines, at.id);
      if (index < start || index >= end) {
        scroller.scrollTop = index * row - (height - row) / 2;
        top = scroller.scrollTop;
      }
    });
    tick().then(() => scroller?.querySelector('mark.current')?.scrollIntoView({ block: 'center', inline: 'nearest' }));
  });

  let locating = 0;

  function onscroll() {
    if (!scroller) return;
    top = scroller.scrollTop;
    const atBottom = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 8;
    if (atBottom !== follow) follow = atBottom;
    cancelAnimationFrame(locating);
    locating = requestAnimationFrame(locate);
  }

  $effect(() => () => cancelAnimationFrame(locating));
</script>

<svelte:window onresize={fit} />

{#snippet highlighted(line: LogLine, pattern: RegExp)}{#each pieces(line, pattern, current?.id === line.id ? current.n : 0) as piece}{#if piece.hit >= 0}<mark class:current={current?.id === line.id && current.n === piece.hit}>{piece.text}</mark>{:else if piece.time}<span class="time">{piece.text}</span>{:else}{piece.text}{/if}{/each}{/snippet}

<div class="frame">
  <!-- role="log" is a live region by default; announcing every line each second would drown out everything else. -->
  <div class="viewer" bind:this={scroller} {onscroll} style:height="{height}px" role="log" aria-live="off" aria-label="Host log">
    {#if placeholder}
      <p class="placeholder">{placeholder}</p>
    {:else if empty}
      <div class="placeholder"><EmptyState icon="logs" title={empty.title}><p>{empty.text}</p></EmptyState></div>
    {:else}
      <div
        class="lines"
        class:windowed={!wraps}
        style:padding-top={wraps ? null : `calc(var(--space-2) + ${start * row}px)`}
        style:padding-bottom={wraps ? null : `calc(var(--space-2) + ${(lines.length - end) * row}px)`}
        style:min-width={wraps ? null : `max(100%, calc(${widest}ch + 2 * var(--space-3)))`}
      >
        <!-- Lines keep their spacing (white-space: pre), so nothing may sit between these tags. -->
        {#each drawn as line (line.id)}
          <div class="line" class:warn={line.level === 'WARN'} class:error={line.level === 'ERROR'} data-id={line.id}>{#if pattern && matched.has(line.id) && ((line.id >= marked.from && line.id <= marked.to) || current?.id === line.id)}{@render highlighted(line, pattern)}{:else}<span class="time">{line.text.slice(0, line.time)}</span>{line.text.slice(line.time)}{/if}</div>
        {/each}
      </div>
    {/if}
  </div>
  {#if !follow && !placeholder && !empty}
    <div class="jump">
      <Button size="sm" variant="primary" onclick={() => (follow = true)}>Jump to latest</Button>
    </div>
  {/if}
</div>

<style>
  .frame {
    position: relative;
    min-width: 0;
  }
  .viewer {
    overflow: auto;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    font-family: var(--mono);
    font-size: var(--text-xs);
    line-height: 1.6;
    overscroll-behavior: contain;
  }
  .lines {
    width: max-content;
    min-width: 100%;
    padding: var(--space-2) 0;
  }
  .line {
    white-space: pre;
    min-height: 1.6em;
    padding: 0 var(--space-3);
  }
  /* Drawn lines stand in for all of them by count, so each is exactly one line high. */
  .windowed .line {
    height: 1.6em;
  }
  .line:hover {
    background: var(--sunken);
  }
  .warn {
    color: var(--warn);
  }
  .error {
    color: var(--danger);
  }
  .time {
    color: var(--muted);
  }
  mark {
    background: var(--accent-soft);
    color: inherit;
    border-radius: var(--radius-xs);
    outline: 1px solid var(--accent);
  }
  mark.current {
    background: var(--accent);
    color: var(--accent-ink);
  }
  /* Centred in the empty viewer, so it reads as a state and not as a log line. */
  .placeholder {
    display: grid;
    place-items: center;
    min-height: 100%;
    padding: var(--space-5);
    text-align: center;
    color: var(--muted);
    font-family: var(--font);
    font-size: var(--text-sm);
  }
  @media (max-width: 520px) {
    .lines {
      width: 100%;
    }
    .line {
      white-space: pre-wrap;
      overflow-wrap: anywhere;
    }
  }
  .jump {
    position: absolute;
    right: var(--space-4);
    bottom: var(--space-4);
  }
</style>
