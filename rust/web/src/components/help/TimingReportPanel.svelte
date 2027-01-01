<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { api, type TimingReport } from '../../lib/api';
  import Button from '../Button.svelte';
  import Panel from '../Panel.svelte';

  let { initial = [] }: { initial?: TimingReport[] } = $props();
  let reports = $state(untrack(() => initial));
  let selected = $state('');
  let job = $derived(reports.find(r => r.stream === selected) ?? reports.find(r => r.phase !== 'idle') ?? reports[0]);
  let busy = $state(false);
  let failed = $state(false);
  let sequence = 0;
  let activeUrl: string | undefined;
  let urlTimer: ReturnType<typeof setTimeout>;
  function revoke() {
    clearTimeout(urlTimer);
    if (activeUrl) URL.revokeObjectURL(activeUrl);
    activeUrl = undefined;
  }
  let refreshing = false;
  let time = (ms: number) => [Math.floor(ms / 60000), Math.floor(ms / 1000) % 60].map(n => String(n).padStart(2, '0')).join(':');

  async function refresh() {
    if (refreshing) return;
    refreshing = true;
    const turn = sequence;
    try {
      const result = await api.timing.list();
      if (turn === sequence) {
        if (activeUrl && !result.some(r => r.phase === 'ready' && r.handle === job?.handle)) revoke();
        reports = result;
        failed = false;
      }
    } catch { if (turn === sequence) failed = true; }
    finally { refreshing = false; }
  }
  onMount(() => {
    void refresh();
    const timer = setInterval(() => {
      if (!busy && !document.hidden) void refresh();
    }, 1000);
    return () => { clearInterval(timer); revoke(); sequence++; };
  });

  async function run(action: string, target = job) {
    if (busy) return;
    busy = true;
    failed = false;
    const turn = ++sequence;
    try {
      if (action === 'refresh') await refresh();
      else if (!target) return;
      else if (action === 'download') {
        const link = document.createElement('a');
        link.download = 'stream-timing.zip';
        const data = await api.timing.download(target);
        if (turn !== sequence) return;
        revoke();
        activeUrl = URL.createObjectURL(data);
        link.href = activeUrl;
        link.click();
        urlTimer = setTimeout(revoke, 30000);
      } else {
        if (action === 'discard') revoke();
        reports = await api.timing.act(target, action);
      }
    } catch { failed = true; }
    finally { busy = false; }
  }
</script>

<Panel title="Stream timing report">
  <div class="stack">
    {#if job && reports.length > 1}
      <select aria-label="Stream" value={job.stream} onchange={(e) => selected = e.currentTarget.value}>
        {#each reports as r, i}
          <option value={r.stream}>#{i + 1}{#if r.width} · {r.width}×{r.height} · {(r.rate ?? 0)/1000} Hz{/if}</option>
        {/each}
      </select>
    {/if}
    {#if failed}
      <div class="row"><span role="alert">Couldn’t update the timing report.</span><Button onclick={() => run('refresh')}>Retry</Button></div>
    {/if}
    {#each reports as other, index}
      {#if other.phase === 'recording' && other.stream !== job?.stream}
        <div class="row spread">
          <strong>#{index + 1} · <span>Recording timings</span> · {time(other.elapsed_ms)}</strong>
          <Button variant="primary" icon="stop" disabled={busy} onclick={() => run('stop', other)}>Stop timing report</Button>
        </div>
      {/if}
    {/each}
    {#if !job}
      <p>Start a stream to record timings.</p>
    {:else}
      {@const recording = job.phase === 'recording'}
      {@const ready = job.phase === 'ready'}
      {@const idle = job.phase === 'idle'}
      {@const paired = idle ? job.available : job.consent && job.partial !== 3}
      {@const ends = paired ? 'PC and Nightjar' : 'PC only'}
      {#if idle}<p>If the stream stutters or feels slow, start a timing report. Keep playing until it happens again, then stop the report here or in Nightjar.</p>{/if}
      <div class="row spread" class:ready>
        <div>
          <strong role="status" class:live={recording}>
            {#if idle}{ends}
            {:else if recording}Recording timings
            {:else if ready}Timing report ready
            {:else if job.phase === 'waiting'}Waiting for Nightjar
            {:else if job.phase === 'failed'}Couldn’t prepare the report.
            {:else}Preparing report{/if}
          </strong>
          {#if !idle}<p class="num">{ends} · {time(recording ? job.elapsed_ms : Math.min(job.elapsed_ms,120000))}{#if ready}<span class="size">· {(job.bytes / 1048576).toFixed(1)} MiB</span>{/if}</p>{/if}
        </div>
        {#if idle}
          <Button variant="primary" icon="play" disabled={busy || reports.some(r => r.phase === 'recording')} onclick={() => run('start')}>Start timing report</Button>
        {:else if recording}
          <Button variant="primary" icon="stop" disabled={busy} onclick={() => run('stop')}>Stop timing report</Button>
        {/if}
      </div>
      {#if idle || recording}
        {#if recording}<p>You can close Help and keep playing. Stop the report here or in Nightjar.</p>{/if}
        <p>No video, sound, keystrokes or names. Runs until you stop it, for up to 30 minutes, and keeps the last 2 minutes.</p>
      {:else}
        {#if job.partial === 1 || job.partial === 2 || job.partial === 3}<p>No device timings.</p>
        {:else if job.partial}<p>Some device timings are missing.</p>{/if}
        <div class="row">
          {#if ready}
            <Button icon="download" variant="primary" disabled={busy} onclick={() => run('download')}>Download report</Button>
            <Button icon="external" target="_blank" href="https://github.com/RamazanKara/Rubylight/issues/new?template=timing-report.yml">Open a report</Button>
          {:else if job.phase === 'failed'}<Button disabled={busy} onclick={() => run('retry')}>Retry</Button>
          {:else if job.host_only}<Button disabled={busy} onclick={() => run('host_only')}>Save PC only</Button>{/if}
          <Button variant="ghost" disabled={busy} onclick={() => run('discard')}>Discard</Button>
        </div>
        {#if ready}<p>Attach stream-timing.zip to your issue. GitHub issues are public. Nothing has been posted.</p>{/if}
        {@const minutes = Math.floor(job.remaining_ms / 60000)}
        {#if minutes >= 2}<p>Kept for another {minutes} minutes</p>
        {:else}<p>Removed in less than two minutes</p>{/if}
      {/if}
    {/if}
  </div>
</Panel>

<style>
  .spread { justify-content: space-between; gap: var(--space-3); }
  .size { margin-inline-start: .33em; white-space: nowrap; }
  @media (max-width: 600px) {
    .ready { padding-block-start: var(--space-1); }
  }
  p { color: var(--muted); }
  strong { display: flex; align-items: center; gap: var(--space-2); }
  strong::before { content: ''; width: 8px; height: 8px; border-radius: 50%; background: var(--ok); }
  strong.live { color: var(--ok); }
  select { max-width: 100%; }
</style>
