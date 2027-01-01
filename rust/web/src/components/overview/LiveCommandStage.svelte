<script lang="ts">
  // The host poll supplies both the compact health summary and the charts.
  // A single stream opens in place. With several, open the relevant device row.
  import ArtStage from '../ArtStage.svelte';
  import Button from '../Button.svelte';
  import Icon from '../Icon.svelte';
  import PrivacyCurtainControl from './PrivacyCurtainControl.svelte';
  import StreamCard from './StreamCard.svelte';
  import SuspendButton from '../session/SuspendButton.svelte';
  import TelemetrySparklines from './TelemetrySparklines.svelte';
  import { diagnosticsText, enhancementCost, leadStream, networkSummary, pipelinePhases, shortMs, specPills, stageFacts, stageTitle, traces, worstHealth } from './studio-telemetry';
  import { api, type App, type PrivacyCurtainStatus, type QuickSuspendStatus, type SessionStatus, type StreamSession, type StutterStageId } from '../../lib/api';
  import { copyText } from '../../lib/clipboard';
  import { confirm, failed } from '../../lib/feedback.svelte';
  import { duration, ms } from '../../lib/format';
  import { homeMove, requestMove } from '../../lib/webrtc/home-move';
  import { navigate, link } from '../../lib/router.svelte';

  interface Props {
    /** The streams to devices, the first one leading. Never empty. */
    streams: StreamSession[];
    /** The game that plays, when the host knows it. */
    game?: { name: string; app?: App | null } | null;
    /** The running app, for Quit game; without it the stage offers no quit. */
    status?: SessionStatus | null;
    /** Quick Suspend's state: Pause shows when the host can pause the game now. */
    quick?: QuickSuspendStatus | null;
    /** Live physical monitor privacy curtain snapshot when the host supports it. */
    curtain?: PrivacyCurtainStatus | null;
    /** The last poll went unanswered: the figures stay, marked as old. */
    stale?: boolean;
    /** A signed-in browser can connect, with no restart or pairing. */
    browserReady?: boolean;
    /** The region's name. */
    label?: string;
    /** uuid of the device being disconnected. */
    disconnecting?: string | null;
    ondisconnect: (stream: StreamSession) => void;
    /** After the game was quit. */
    onchange?: () => void;
  }
  let { streams, game = null, status = null, quick = null, curtain = null, stale = false, browserReady = false, label = 'Live stream', disconnecting = null, ondisconnect, onchange }: Props = $props();

  const lead = $derived(leadStream(streams) as StreamSession);
  const health = $derived(worstHealth(streams));
  const measured = $derived(lead.performance.sample_frames > 0);
  const single = $derived(streams.length === 1 ? lead : null);
  // Multiple streams already show each warning on their own card.
  const chatWarning = $derived(single?.warnings?.find(w => w.code === 'voice_chat')?.message);
  const move = $derived(browserReady && !stale ? homeMove(single, status, game?.app) : null);

  function continueHere() {
    if (!move) return;
    requestMove(move);
    navigate('/stream', { cover: move.app?.uuid });
  }
  let rows = $state<HTMLElement>();
  const detailsId = $props.id();
  let detailsOpen = $state(false);
  const readings = $derived(single && detailsOpen ? traces(lead) : []);
  const facts = $derived(stageFacts(lead));
  /** Colour format, encoder and capture: what the line under the name leaves to the details. */
  const rest = $derived(specPills(lead).slice(facts.length));
  const title = $derived(single && detailsOpen ? stageTitle(streams, game?.name ?? null) : '');
  const appName = $derived(status?.app?.name || status?.appName || game?.name || 'the game');
  const presentToSent = $derived(single && detailsOpen && measured && lead.performance.stages && lead.performance.stages.frames > 0 ? lead.performance.stages.present_to_sent : null);
  const stutter = $derived(single && detailsOpen ? (lead.stutter_recent ?? lead.stutter ?? null) : null);
  const lostStage = $derived(stutter?.stages.find((stage) => stage.id === stutter?.dominant) ?? null);
  const pipeline = $derived(single && detailsOpen ? (lead.pipeline_rates ?? null) : null);
  const enhancement = $derived(single ? enhancementCost(single) : null);
  const timing = (value: number) => (measured ? ms(value) : '–');
  const hz = (mhz: number | null) => (mhz == null ? '–' : (mhz / 1000).toFixed(mhz < 100_000 ? 1 : 0));
  const stageWords: Record<StutterStageId, string> = {
    capture: 'capture',
    convert: 'conversion',
    encode: 'encoding',
    packetize: 'packetizing',
    send: 'sending',
  };

  const network = $derived(networkSummary(lead));
  const otherCount = $derived(streams.filter((item) => item.state === 'RUNNING' && item !== lead).length);
  const device = $derived(lead.device_name || 'a device');
  const name = $derived(game?.name || status?.app?.name || status?.appName || 'Live stream');
  let quitting = $state(false);
  let copied = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => () => clearTimeout(copyTimer));

  /** Show the device named in the header, even while an earlier stream is stopping. */
  function showDetails() {
    if (single) {
      detailsOpen = !detailsOpen;
      return;
    }
    const details = rows?.children.item(streams.indexOf(lead))?.querySelector('details');
    if (!details) return;
    details.open = true;
    details.scrollIntoView({ block: 'nearest', behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth' });
    details.querySelector('summary')?.focus({ preventScroll: true });
  }

  async function copyDiagnostics() {
    const text = streams.map((stream) => diagnosticsText(stream, game?.name ?? null)).join('\n\n');
    try {
      await copyText(text);
      copied = true;
      clearTimeout(copyTimer);
      copyTimer = setTimeout(() => (copied = false), 1500);
    } catch (failure) {
      failed('Copying the figures failed', failure);
    }
  }

  async function quit() {
    const app = appName;
    const launch = status?.launch;
    const ok = await confirm({
      title: `Quit ${app}?`,
      message: 'It closes on this PC and every stream ends. Unsaved progress may be lost.',
      confirm: 'Quit game',
      danger: true,
    });
    if (!ok) return;
    quitting = true;
    try {
      await api.apps.close(launch);
    } catch (failure) {
      failed('Quitting the game failed', failure);
    } finally {
      quitting = false;
      onchange?.();
    }
  }
</script>

{#snippet copyButton()}
  <Button size="sm" variant="ghost" icon={copied ? 'check' : 'copy'} onclick={copyDiagnostics}>
    <span role="status">{#key copied}<span class="copy-label">{copied ? 'Copied' : 'Copy diagnostics'}</span>{/key}</span>
  </Button>
{/snippet}

{#snippet figures()}
  <!-- The health and the figures are one control: what they add up to is in the details. -->
  <button type="button" class="quality {health?.level ?? ''}" aria-label="Stream details" title="Stream details"
    aria-describedby="{detailsId}-summary" aria-expanded={single ? detailsOpen : undefined}
    aria-controls={single && detailsOpen ? detailsId : undefined} onclick={showDetails}>
    <span class="values" class:stale id="{detailsId}-summary">
      <span class="health"><span class="dot" aria-hidden="true"></span><strong>{stale ? 'Waiting for PC' : health?.label}</strong></span>
      {#if measured}
        <span class="figure"><b class="num">{Math.round(lead.performance.fps)}</b> fps</span>
        <span class="figure rate"><span class="visually-hidden">Bitrate </span><b class="num">{lead.performance.bitrate_mbps.toFixed(1)}</b> Mbps</span>
        {#if network}
          <span class="figure timing"><span>{network.label}</span> <span><b class="num">{network.now}</b> {network.unit}</span></span>
        {:else}
          <span class="figure timing"><span>Host processing</span> <span><b class="num">{shortMs(lead.performance.host_processing_mean_ms)}</b> ms</span></span>
        {/if}
      {:else}
        <span>Still picture</span>
      {/if}
    </span>
    <span class="toggle">
      <span class="detail-label">{single && detailsOpen ? 'Hide details' : 'Stream details'}</span>
      <span class="arrow" class:expanded={single && detailsOpen}><Icon name="chevron" size={17} /></span>
    </span>
  </button>
{/snippet}

<section class="stage" aria-label={label}>
  <ArtStage {game} footer={figures}>
    <p class="device">
      <span>{lead.state === 'STOPPING' ? 'Leaving' : status?.paused ? 'Paused on' : game ? 'Playing on' : 'Streaming to'}
      <strong>{device}</strong>{#if otherCount}{' '}and {otherCount} more{/if}</span>
      {#if move}
        <button type="button" class="continue" onclick={continueHere}>Continue here</button>
      {/if}
    </p>
    <h2>{name}</h2>
    <p class="format">{facts.join(' · ')}</p>
    {#if stale}
      <p class="old" role="status">Waiting for this PC. These figures are a few seconds old.</p>
    {:else if health?.level === 'action'}
      <p class="notice danger" role="status">
        {health.cause} <a href="/help" use:link>Get help</a>
      </p>
    {/if}
    {#if !stale && chatWarning}
      <p class="old" role="status">{chatWarning}</p>
    {/if}
    {#if single || status?.appRunning}
      <div class="deck" role="group" aria-label="Session actions">
        {#if single}
          <Button busy={disconnecting === single.uuid} disabled={single.state === 'STOPPING'} onclick={() => ondisconnect(single)}>
            Leave<span class="visually-hidden"> on {single.device_name}</span>
          </Button>
        {/if}
        {#if status?.appRunning}
          <SuspendButton {quick} {onchange} /><Button variant="danger" icon="power" busy={quitting} onclick={quit}>Quit game</Button>
        {/if}
      </div>
    {/if}
  </ArtStage>
  {#if single && detailsOpen}
    <div class="drawer" id={detailsId} role="region" aria-label="Stream details">
      <div class="spec">
        <div>
          <h3>{title}</h3>
          {#if rest.length}<p class="format">{rest.join(' · ')}</p>{/if}
          <p>
            {#if lead.uptime_seconds}Connected for <span class="num">{duration(lead.uptime_seconds)}</span>.{/if}
            {#if !stale && health && health.level !== 'action' && health.cause !== chatWarning}
              {health.cause}{#if health.level === 'attention'}{' '}<a href="/help" use:link>Get help</a>{/if}
            {/if}
          </p>
          {#each lead.notes ?? [] as note (note.code)}<p data-note={note.code}>{note.message}</p>{/each}
        </div>
        {@render copyButton()}
      </div>
      <TelemetrySparklines traces={readings} phases={pipelinePhases(lead.performance.stages, measured)} {stale} />
      <dl class="metrics">
        <div>
          <dt>Frame rate</dt>
          <dd class="value num">{measured ? `${Math.round(single.performance.fps)} fps` : '–'}</dd>
          <dd class="sub">
            Target <span class="num">{single.fps}</span>
            {#if single.requested_fps && single.requested_fps !== single.fps}
              (asked for <span class="num">{single.requested_fps}</span>)
            {/if}
          </dd>
        </div>
        <div>
          <dt>Encoding (95% below)</dt>
          <dd class="value num">{timing(single.performance.encode_p95_ms)}</dd>
          <dd class="sub">Average <span class="num">{timing(single.performance.encode_mean_ms)}</span></dd>
        </div>
        {#if enhancement}
          <div>
            <dt>{enhancement.name}</dt>
            <dd class="value num">{ms(enhancement.halfMs)}</dd>
            <dd class="sub">Part of the encoding time; 95% below <span class="num">{ms(enhancement.mostMs)}</span></dd>
          </div>
        {/if}
        <div>
          <dt>Host processing</dt>
          <dd class="value num">{timing(single.performance.host_processing_mean_ms)}</dd>
          <dd class="sub">99% below <span class="num">{timing(single.performance.host_processing_p99_ms)}</span></dd>
        </div>
        <div>
          <dt>Present to sent</dt>
          <dd class="value num">{presentToSent ? ms(presentToSent.mean_ms) : '–'}</dd>
          <dd class="sub">
            {#if presentToSent}
              99% below <span class="num">{ms(presentToSent.p99_ms)}</span>
            {:else if single.performance.stages?.frames === 0}
              No new pictures in the last <span class="num">{single.performance.stages.window_seconds}</span> seconds.
            {:else}
              No timing available
            {/if}
          </dd>
        </div>
        {#if stutter && stutter.pictures > 0}
          <div class="whole">
            <dt>Where pictures lost time</dt>
            <dd class="value">{lostStage ? `${lostStage.percent}% in ${stageWords[lostStage.id]}` : 'No dominant stage'}</dd>
            <dd class="sub">
              {#if stutter.late_pictures > 0}
                <span class="num">{stutter.late_pictures}</span> of <span class="num">{stutter.pictures}</span> new pictures lost <span class="num">{ms(stutter.lost_ms)}</span>{#if lostStage}, {lostStage.percent}% in {stageWords[lostStage.id]}{/if}.
              {:else}
                No new picture took longer than this stream’s usual path on this PC.
              {/if}
            </dd>
          </div>
        {/if}
        {#if pipeline}
          <div class="whole">
            <dt>Pipeline frame rates</dt>
            <dd class="value num">{hz(pipeline.source_mhz)} → {hz(pipeline.capture_mhz)} → {hz(pipeline.submit_mhz)} → {hz(pipeline.output_mhz)} fps</dd>
            <dd class="sub">Display → capture → encode → send over <span class="num">{(pipeline.window_ms / 1000).toFixed(1)}</span> s (<span class="num">{hz(pipeline.repeat_mhz)}</span> fps repeats).</dd>
          </div>
        {/if}
      </dl>
    </div>
  {/if}

  {#if streams.length > 1}
    <div class="drawer rows">
      <div class="spec"><h3>Streams</h3>{@render copyButton()}</div>
      <div bind:this={rows}>
        <!-- A reconnect may overlap a stopping stream with the same device UUID. -->
        {#each streams as stream, index (`${stream.uuid}:${stream.state}:${index}`)}
          <StreamCard {stream} {stale} busy={disconnecting === stream.uuid} {ondisconnect} />
        {/each}
      </div>
    </div>
  {/if}

  <!-- After the details, which belong right under the figures that open them. -->
  <PrivacyCurtainControl {curtain} {onchange} />
</section>

<style>
  .stage {
    display: grid;
    gap: var(--space-4);
    min-width: 0;
  }
  h2 {
    font-size: clamp(var(--text-2xl), 5cqw, var(--text-hero));
    letter-spacing: var(--tracking-display);
    overflow-wrap: anywhere;
    text-wrap: balance;
  }
  /* The way to this browser stands beside the device, or under it where a name is long. */
  .device {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0 var(--space-4);
    color: var(--ink-2);
    font-size: var(--text-md);
  }
  .continue {
    color: var(--accent-text);
    background: none;
    border: 0;
    padding: var(--space-2) 0;
    margin-block: calc(-1 * var(--space-2));
    font: inherit;
    font-weight: var(--weight-semibold);
    text-decoration: underline;
    text-underline-offset: .2em;
    cursor: pointer;
  }
  .device strong {
    color: var(--ink);
    font-weight: var(--weight-semibold);
  }
  .format {
    color: var(--ink-2);
    font-variant-numeric: tabular-nums;
    text-wrap: pretty;
  }
  .deck {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-block-start: var(--space-3);
  }
  .old { color: var(--warn); }
  .quality {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    width: 100%;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--ink-2);
    text-align: start;
    cursor: pointer;
  }
  .values, .health, .toggle { display: inline-flex; align-items: center; }
  .values { flex-wrap: wrap; gap: var(--space-2) var(--space-6); }
  .values.stale .figure { opacity: 0.6; }
  .health { gap: var(--space-2); }
  .health strong { color: var(--ink); font-weight: var(--weight-semibold); }
  .dot {
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--ok);
  }
  .attention .dot { background: var(--warn); }
  .action .dot { background: var(--danger); }
  .figure { white-space: nowrap; }
  .timing { display: flex; flex-wrap: wrap; align-items: baseline; gap: 0 var(--space-2); white-space: normal; }
  .timing > :last-child { white-space: nowrap; }
  .figure b {
    color: var(--ink);
    font-size: var(--text-xl);
    font-weight: var(--weight-bold);
    letter-spacing: var(--tracking-display);
    line-height: var(--leading-tight);
  }
  .toggle { flex: none; gap: var(--space-1); font-weight: var(--weight-medium); }
  .quality:hover .toggle { color: var(--ink); }
  .arrow { display: grid; transform: rotate(90deg); transition: transform var(--duration-base) var(--ease-standard); }
  .arrow.expanded { transform: rotate(-90deg); }
  .drawer { animation: console-enter var(--duration-base) var(--ease-enter); }
  .copy-label { animation: console-fade var(--duration-fast) var(--ease-enter); }
  .drawer {
    display: grid;
    gap: var(--space-5);
    padding: var(--space-5);
    border-radius: var(--radius-lg);
    background: var(--panel);
    box-shadow: var(--edge), var(--shadow);
    container-type: inline-size;
  }
  .rows { gap: var(--space-2); }
  .rows :global(.stream) { padding-inline: 0; }
  .rows :global(.stream + .stream) { border-top: 1px solid var(--line); }
  .spec {
    display: flex;
    flex-wrap: wrap;
    align-items: start;
    justify-content: space-between;
    gap: var(--space-2) var(--space-4);
  }
  .spec > div { flex: 1 1 16rem; }
  .spec p { margin-block-start: var(--space-1); color: var(--muted); }
  /* The button sits on the title's line, its words ending at the surface's inset. */
  .spec > :global(.button) {
    margin-block: calc(-1 * (var(--space-2) + 3px));
    margin-inline-end: calc(-1 * (var(--space-3) + 3px));
  }
  .rows .spec { align-items: center; }
  .metrics {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: var(--space-4) var(--space-5);
    margin: 0;
    padding-block-start: var(--space-5);
    border-top: 1px solid var(--line);
  }
  .metrics .whole { grid-column: span 2; }
  .metrics dt { color: var(--muted); font-size: var(--text-xs); }
  .metrics dd { margin: 0; }
  .metrics .value {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    line-height: var(--leading-snug);
  }
  .metrics .sub { color: var(--muted); font-size: var(--text-xs); }
  @container (max-width: 760px) {
    .metrics { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    .metrics .whole { grid-column: 1 / -1; }
  }
  /* On a phone the figures fill the row and the health takes the one above, beside the arrow. */
  @container (max-width: 560px) {
    .quality { position: relative; align-items: start; }
    .values { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); width: 100%; gap: var(--space-3) var(--space-2); }
    .health { grid-column: 1 / -1; min-height: var(--space-5); }
    .toggle { position: absolute; inset-block-start: 0; inset-inline-end: 0; min-height: var(--space-5); }
    .figure { font-size: var(--text-xs); }
    .timing { grid-column: 1 / -1; }
    .figure b { font-size: var(--text-lg); }
  }
  @media (max-width: 600px) {
    .drawer { padding: var(--space-4); }
  }
</style>
