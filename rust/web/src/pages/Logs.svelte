<script lang="ts">
  import { onMount } from 'svelte';
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import SearchField from '../components/SearchField.svelte';
  import PageHeader from '../components/PageHeader.svelte';
  import Toggle from '../components/Toggle.svelte';
  import LogView from '../components/logs/LogView.svelte';
  import { countMatches, parse, passes, searchPattern, type LevelFilter, type LogLine } from '../components/logs/logtext';
  import { api, type LogChunk } from '../lib/api';
  import { copyText } from '../lib/clipboard';
  import { failed } from '../lib/feedback.svelte';
  import { poll } from '../lib/format';

  const TAIL_BYTES = 512 * 1024;
  const MAX_LINES = 5000;
  /** A line this long without a newline is shown anyway. */
  const MAX_CARRY = 64 * 1024;

  let lines = $state.raw<LogLine[]>([]);
  let loaded = $state(false);
  let error = $state('');
  let paused = $state(false);
  let follow = $state(true);
  let filter = $state<LevelFilter>('all');
  let query = $state('');
  let current = $state<{ id: number; n: number } | null>(null);
  let copied = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => () => clearTimeout(copyTimer));

  // Read position in the file, header fingerprint, and an unfinished last line.
  let offset = -1;
  let head = '';
  let carry = '';
  let alive = true;
  let requestId = 0;

  const visible = $derived(filter === 'all' ? lines : lines.filter((line) => passes(line, filter)));
  const pattern = $derived(searchPattern(query));
  const hits = $derived.by(() => {
    const list: { id: number; first: number; count: number }[] = [];
    const matched = new Set<number>();
    const byId = new Map<number, { id: number; first: number; count: number }>();
    let total = 0;
    if (pattern) {
      for (let i = 0; i < visible.length; i++) {
        const line = visible[i]!;
        const count = countMatches(line.text, pattern);
        if (count) {
          const entry = { id: line.id, first: total, count };
          list.push(entry);
          matched.add(line.id);
          byId.set(line.id, entry);
          total += count;
        }
      }
    }
    return { list, matched, byId, total };
  });
  const matched = $derived(hits.matched);
  /** 1-based position of the current match, or 0. */
  const position = $derived.by(() => {
    const at = current;
    if (!at) return 0;
    const entry = hits.byId.get(at.id);
    return entry && at.n < entry.count ? entry.first + at.n + 1 : 0;
  });
  const matchLabel = $derived(
    !pattern
      ? ''
      : hits.total === 0
        ? 'No matches'
        : position
          ? `${position} of ${hits.total}`
          : `${hits.total} ${hits.total === 1 ? 'match' : 'matches'}`,
  );
  const placeholder = $derived(!loaded ? (error ? 'The log could not be read.' : 'Loading the log…') : '');
  /** Nothing to show, said as the card Sessions and Tokens use. */
  const empty = $derived(
    !loaded
      ? null
      : lines.length === 0
        ? { title: 'The log is empty', text: 'Messages from Rubylight show here as it writes them.' }
        : visible.length === 0
          ? {
              title: filter === 'error' ? 'No errors' : 'No warnings or errors',
              text: `Nothing at this level in the last ${lines.length} lines. All levels shows every line.`,
            }
          : null,
  );

  /** Older hosts only report the offset, so assume a partial line after a seek. */
  function startsMidLine(chunk: LogChunk) {
    return chunk.starts_mid_line ?? (chunk.offset > new TextEncoder().encode(chunk.text).length);
  }

  async function read() {
    if (paused || !alive) return;
    const req = ++requestId;
    const fresh = offset < 0;
    try {
      const chunk = fresh ? await api.logs.read(-1, TAIL_BYTES) : await api.logs.read(offset, 256 * 1024, head);
      if (!alive || req !== requestId || paused) return;
      let text = chunk.text;
      let base = lines;
      if (fresh || chunk.reset) {
        base = [];
        carry = '';
        head = chunk.head ?? '';
        if (startsMidLine(chunk)) {
          const nl = text.indexOf('\n');
          text = nl >= 0 ? text.slice(nl + 1) : '';
        }
      } else if (chunk.head) {
        head = chunk.head;
      }
      const parts = (carry + text).split('\n');
      carry = parts.pop() ?? '';
      if (carry.length > MAX_CARRY) {
        parts.push(carry);
        carry = '';
      }
      if (parts.length || base !== lines) {
        const next = base.concat(parse(parts, base.at(-1)?.level ?? null));
        lines = next.length > MAX_LINES ? next.slice(-MAX_LINES) : next;
      }
      offset = chunk.offset;
      error = '';
      loaded = true;
    } catch (failure) {
      if (!alive || req !== requestId || paused) return;
      error = failure instanceof Error ? failure.message : String(failure);
    }
  }

  function go(step: 1 | -1) {
    const total = hits.total;
    if (!total) return;
    const index = position ? (position - 1 + step + total) % total : step > 0 ? 0 : total - 1;
    const list = hits.list;
    let lo = 0;
    let hi = list.length - 1;
    let entry: { id: number; first: number; count: number } | undefined;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      const item = list[mid]!;
      if (index < item.first) hi = mid - 1;
      else if (index >= item.first + item.count) lo = mid + 1;
      else {
        entry = item;
        break;
      }
    }
    if (!entry) return;
    follow = false;
    current = { id: entry.id, n: index - entry.first };
  }

  function searchKeys(event: KeyboardEvent) {
    if (event.key === 'Enter') {
      event.preventDefault();
      go(event.shiftKey ? -1 : 1);
    } else if (event.key === 'Escape') {
      query = '';
      current = null;
    }
  }

  async function copy() {
    try {
      await copyText(visible.map((line) => line.text).join('\n'));
      copied = true;
      clearTimeout(copyTimer);
      copyTimer = setTimeout(() => (copied = false), 1500);
    } catch (failure) {
      failed('Copying failed', failure);
    }
  }

  onMount(() => {
    const stop = poll(read, 1000);
    return () => {
      alive = false;
      stop();
    };
  });
</script>

<div class="page">
  <PageHeader title="Logs" subtitle="Messages from Rubylight, updated every second. The latest {MAX_LINES} lines are kept.">
    {#snippet actions()}
      <Button href={api.logs.downloadUrl} icon="download">Download log</Button>
      <Button href={api.logs.supportBundleUrl} icon="download"><span class="long">Download support bundle</span><span class="short">Support bundle</span></Button>
    {/snippet}
  </PageHeader>

  <div class="toolbar">
    <div class="search"><SearchField label="Search the log" bind:value={query} onsearch={() => (current = null)} onkeydown={searchKeys} /></div>
    <!-- The count stays in the page, so the first result is read out too. -->
    <span class="count num" class:visually-hidden={!pattern} aria-live="polite">{matchLabel}</span>
    {#if pattern}
      <div class="steps">
        <button class="step" aria-label="Previous match" aria-keyshortcuts="Shift+Enter" title="Previous match (Shift+Enter)" disabled={!hits.total} onclick={() => go(-1)}>
          <span class="up"><Icon name="chevron" size={18} /></span>
        </button>
        <button class="step" aria-label="Next match" aria-keyshortcuts="Enter" title="Next match (Enter)" disabled={!hits.total} onclick={() => go(1)}>
          <span class="down"><Icon name="chevron" size={18} /></span>
        </button>
      </div>
    {/if}
    <select class="select" aria-label="Level" bind:value={filter} onchange={() => (current = null)}>
      <option value="all">All levels</option>
      <option value="warn">Warnings and errors</option>
      <option value="error">Errors</option>
    </select>
    <div class="controls">
      <Toggle label="Follow latest" bind:checked={follow} />
      <Button icon={paused ? 'play' : 'pause'} onclick={() => (paused = !paused)}>{paused ? 'Resume' : 'Pause'}</Button>
      <Button icon={copied ? 'check' : 'copy'} disabled={!visible.length} title="Copy visible lines" onclick={copy}>{#if copied}<span>Copied</span>{:else}<span>Copy<span class="visually-hidden">{" "}visible lines</span></span>{/if}</Button>
    </div>
  </div>

  {#if error}
    <p class="notice danger" role="alert">Could not read the log: {error.replace(/\.+$/, '')}. {paused ? 'Resume updates to try again.' : 'Trying again every second.'}</p>
  {/if}

  <LogView lines={visible} {pattern} {matched} {current} {placeholder} {empty} bind:follow />
</div>

<style>
  .page {
    display: grid;
    gap: var(--space-5);
    min-width: 0;
  }
  /* One line: what to find, how much of it, then what the view does. On a phone each is its own line. */
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
  }
  .search {
    flex: 1 1 240px;
    min-width: 0;
  }
  .select {
    width: auto;
  }
  .steps,
  .controls {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  .controls {
    margin-inline-start: auto;
  }
  .controls > :global(:first-child) {
    margin-inline-end: var(--space-2);
  }
  .steps {
    gap: 0;
  }
  .count {
    color: var(--muted);
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .step {
    display: grid;
    place-items: center;
    padding: 0;
    border: 0;
    border-radius: var(--radius);
    background: none;
    color: var(--ink-2);
    cursor: pointer;
  }
  .step:hover:not(:disabled) {
    background: var(--sunken);
    color: var(--ink);
  }
  .step:disabled {
    color: var(--muted);
    opacity: 0.6;
    cursor: default;
  }
  .up {
    transform: rotate(-90deg);
  }
  .down {
    transform: rotate(90deg);
  }
  .short {
    display: none;
  }
  @media (max-width: 600px) {
    /* Both downloads on one line, so the log starts higher. The icon says what they do. */
    .page > :global(.page-header .button) {
      padding-inline: var(--space-3);
    }
    .long {
      display: none;
    }
    .short {
      display: inline;
    }
    .search {
      flex-basis: 100%;
    }
    .select {
      flex: 1 1 0;
    }
    /* The level shares its line with Copy, Follow latest with Pause. */
    .controls {
      display: contents;
    }
    .controls > :global(:first-child) {
      order: 1;
      flex: 1 1 55%;
    }
    .controls > :global(:nth-child(2)) {
      order: 2;
    }
  }
</style>
