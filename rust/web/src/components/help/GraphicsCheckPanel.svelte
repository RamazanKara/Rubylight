<script lang="ts">
  /**
   * The graphics card check: somebody starts it, reads its report, and decides whether to pass it
   * on. The page shows the whole report before it offers to copy or save it.
   */
  import { onDestroy, onMount } from 'svelte';
  import Button from '../Button.svelte';
  import CopyButton from '../CopyButton.svelte';
  import Panel from '../Panel.svelte';
  import { api } from '../../lib/api';
  import { errorMessage } from '../../lib/errors';
  import { poll } from '../../lib/format';
  import { progressText, saveReport, type GraphicsCheck, type GraphicsCheckAction } from '../../lib/graphics-check';

  let {
    initial = null,
  }: {
    /** The first state, for tests. */
    initial?: GraphicsCheck | null;
  } = $props();

  let loaded = $state<GraphicsCheck | null>(null);
  let problem = $state('');
  let busy = $state('');
  let alive = true;
  let latest = 0;
  const check = $derived(loaded ?? initial);

  async function ask(request: () => Promise<GraphicsCheck>) {
    const run = ++latest;
    try {
      const reply = await request();
      if (!alive || run !== latest) return;
      loaded = reply;
      problem = '';
    } catch (error) {
      if (alive && run === latest) problem = errorMessage(error);
    }
  }

  async function send(action: GraphicsCheckAction) {
    if (busy) return;
    busy = action;
    await ask(() => api.graphicsCheck.send(action));
    busy = '';
  }

  let stop: (() => void) | undefined;
  onMount(() => {
    void ask(api.graphicsCheck.get);
    stop = poll(() => (alive && !document.hidden && !busy && check?.running ? ask(api.graphicsCheck.get) : undefined), 1000);
  });
  onDestroy(() => {
    alive = false;
    stop?.();
  });
</script>

<Panel id="graphics-check" title="Graphics card check" description="Tries a few made-up streams on this PC’s graphics card and writes down how it did. It takes about a minute. Close games first. Nothing is sent anywhere: you read the report and decide.">
  <div class="stack">
    {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
    {#if check?.running}
      <p role="status">{progressText(check)}</p>
      <div class="row"><Button busy={busy === 'stop'} onclick={() => void send('stop')}>Stop</Button></div>
    {:else if check?.report}
      <p>This is the whole report. Names, addresses and serial numbers are left out as far as Rubylight recognizes them, so read it before you share it.</p>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre tabindex="0" aria-label="Report of the graphics card check">{check.report}</pre>
      <div class="row">
        <CopyButton value={check.report} label="Copy report" what="the report" showLabel />
        <Button icon="download" onclick={() => saveReport(check.report ?? '')}>Save as a file</Button>
        <Button variant="ghost" busy={busy === 'start'} onclick={() => void send('start')}>Check again</Button>
        <Button variant="ghost" busy={busy === 'forget'} onclick={() => void send('forget')}>Discard</Button>
      </div>
    {:else}
      <div class="row"><Button busy={busy === 'start'} onclick={() => void send('start')}>Start the check</Button></div>
    {/if}
  </div>
</Panel>

<style>
  p { margin: 0; }
  .problem { color: var(--warn); }
  pre {
    max-height: 24rem;
    margin: 0;
    padding: var(--space-3);
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--sunken);
    font-family: var(--mono);
    font-size: var(--text-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
