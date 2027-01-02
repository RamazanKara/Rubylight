<script lang="ts">
  import { linuxHost } from '../../lib/platform';
  import { untrack } from 'svelte';
  import Banner from '../Banner.svelte';
  import Button from '../Button.svelte';
  import Dialog from '../Dialog.svelte';
  import StatusPill from '../StatusPill.svelte';
  import AgentControlPanel from './AgentControlPanel.svelte';
  import {
    activityPathMeta,
    formatActivityTime,
    presentationLabel,
    sessionPhaseLabel,
    sessionPhasePill,
    type WorkstationAgentState,
    type WorkstationSession,
    type WorkstationSessionMember,
    type WorkstationTelemetryMetric,
  } from '../../lib/workstations';

  let {
    session,
    disabled = false,
    busyAction = '',
    ondisconnectcontroller,
    onremoveviewer,
    onrevokeviewer,
    onemergencydisconnect,
    onrestart,
    onend,
    onpauseagent,
    ontakeoveragent,
    onapproveagent,
    ondenyagent,
    onresetagent,
    agentOverride = null,
  }: {
    session: WorkstationSession;
    disabled?: boolean;
    busyAction?: string;
    ondisconnectcontroller: () => Promise<void> | void;
    onremoveviewer: (viewer: WorkstationSessionMember) => Promise<void> | void;
    onrevokeviewer: (viewer: WorkstationSessionMember) => Promise<void> | void;
    onemergencydisconnect: () => Promise<void> | void;
    onrestart: () => Promise<void> | void;
    onend: () => Promise<void> | void;
    onpauseagent?: () => Promise<void> | void;
    ontakeoveragent?: () => Promise<void> | void;
    onapproveagent?: (requestId: string) => Promise<void> | void;
    ondenyagent?: () => Promise<void> | void;
    onresetagent?: () => Promise<void> | void;
    agentOverride?: WorkstationAgentState | null;
  } = $props();

  type ConfirmKind = 'emergency' | 'restart' | 'end' | null;
  let confirmKind = $state<ConfirmKind>(null);
  let pendingRevokeViewer = $state<WorkstationSessionMember | null>(null);

  const busy = $derived(busyAction !== '');
  const locked = $derived(disabled || busy || session.phase === 'ending');
  const started = $derived(session.started_at_ms ? formatActivityTime(session.started_at_ms) : null);
  const presentation = $derived(presentationLabel(session.presentation, session.presentation_label));
  const agent = $derived(agentOverride ?? session.agent ?? null);
  const approveRequestId = $derived(
    agent?.awaiting_approval && typeof agent.pending_request_id === 'string'
      ? agent.pending_request_id.trim()
      : '',
  );

  const telemetryRows = $derived.by(() => {
    const t = session.telemetry;
    if (!t) return [];
    const items: { id: string; label: string; metric: WorkstationTelemetryMetric }[] = [];
    if (t.cpu) items.push({ id: 'cpu', label: 'CPU', metric: t.cpu });
    if (t.gpu) items.push({ id: 'gpu', label: 'GPU', metric: t.gpu });
    if (t.vram) items.push({ id: 'vram', label: 'VRAM', metric: t.vram });
    if (t.ram) items.push({ id: 'ram', label: 'RAM', metric: t.ram });
    if (t.bandwidth) items.push({ id: 'bandwidth', label: 'Bandwidth', metric: t.bandwidth });
    return items;
  });

  function formatMetricValue(metric: WorkstationTelemetryMetric): string {
    if (metric.value === null) return 'Unavailable';
    const digits = metric.unit === 'Mbps' || metric.unit === 'GiB' ? 1 : 0;
    const base = `${metric.value.toFixed(digits)} ${metric.unit}`;
    if (metric.limit !== null && metric.limit !== undefined) {
      return `${base} / ${metric.limit.toFixed(digits)} ${metric.unit}`;
    }
    return base;
  }

  async function runConfirmed() {
    const kind = confirmKind;
    confirmKind = null;
    if (kind === 'emergency') await onemergencydisconnect();
    else if (kind === 'restart') await onrestart();
    else if (kind === 'end') await onend();
  }

  async function runRevokeViewer() {
    const viewer = pendingRevokeViewer;
    pendingRevokeViewer = null;
    if (viewer) await onrevokeviewer(viewer);
  }
</script>

{#snippet path(role: string, route: WorkstationSessionMember['path'])}
  {@const meta = activityPathMeta(route)}
  {role}{#if meta}{' · '}<span class:outside={meta.tone === 'warn'}>{meta.label}</span>{/if}
{/snippet}

<section class="session-panel" aria-labelledby="active-session-title">
  <header class="session-head">
    <div>
      <h2 id="active-session-title">Active second desktop session</h2>
      <p class="meta">
        <strong>{presentation}</strong>{#if started?.iso}{' · Started '}<time datetime={started.iso}>{started.label}</time>{/if}
      </p>
    </div>
    <StatusPill status={sessionPhasePill(session.phase)} label={sessionPhaseLabel(session.phase)} />
  </header>

  {#if session.phase === 'blocked' && session.block_reason}
    <Banner tone="danger" title="Second desktop delivery blocked">
      {session.block_reason}
    </Banner>
  {/if}

  {#key approveRequestId}
    {@const boundRequestId = untrack(() => approveRequestId)}
    <AgentControlPanel
      {agent}
      disabled={locked}
      allowEmergency={true}
      {busyAction}
      {onpauseagent}
      {ontakeoveragent}
      onapproveagent={boundRequestId && onapproveagent ? () => onapproveagent(boundRequestId) : undefined}
      {ondenyagent}
      {onresetagent}
    />
  {/key}

  <ul class="people">
    <li>
      {#if session.controller}
        <div class="who">
          <h3><bdi>{session.controller.name}</bdi></h3>
          <p>{@render path('In control', session.controller.path)}{#if session.controller.away}{' · '}<span>Offline</span>{:else if session.controller.connected_at_ms}{` · Attached ${formatActivityTime(session.controller.connected_at_ms).label}`}{/if}</p>
          <p class="hint">Your apps stay open when this device leaves.</p>
        </div>
        <div class="acts">
          <Button size="sm" disabled={locked} busy={busyAction === 'disconnect_controller'} onclick={() => void ondisconnectcontroller()}>
            Remove device
          </Button>
        </div>
      {:else}
        <p class="hint">
          No device is in control. Your apps stay open until you end the second desktop.
        </p>
      {/if}
    </li>
    {#each session.viewers as viewer (viewer.id)}
      <li>
        <div class="who">
          <h3><bdi>{viewer.name}</bdi></h3>
          <p>{@render path('Viewer', viewer.path)}{#if viewer.away}{' · '}<span>Offline</span>{/if}{#if viewer.presentation_label || viewer.presentation}{` · ${presentationLabel(viewer.presentation ?? session.presentation, viewer.presentation_label)}`}{/if}</p>
        </div>
        <div class="acts">
          <Button size="sm" disabled={locked} busy={busyAction === `remove_viewer:${viewer.id}`} onclick={() => void onremoveviewer(viewer)}>
            Remove<span class="visually-hidden">{` ${viewer.name}`}</span>
          </Button>
          <Button size="sm" variant="danger" disabled={locked} busy={busyAction === `revoke_viewer:${viewer.id}`} onclick={() => (pendingRevokeViewer = viewer)}>
            Revoke<span class="visually-hidden">{` ${viewer.name}`}</span>
          </Button>
        </div>
      </li>
    {/each}
  </ul>

  {#if telemetryRows.length > 0}
    <details class="telemetry">
      <summary>
        <span class="summary-label">Second desktop telemetry</span>
        <span class="summary-meta">
          {#if session.telemetry?.throttled}
            Throttled · {session.telemetry.throttle_reason || 'Contention detected'}
          {:else}
            {telemetryRows.map((row) => row.label).join(', ')}
          {/if}
        </span>
      </summary>
      <div class="telemetry-body">
        {#if session.telemetry?.throttled}
          <p class="throttle-note">
            Adaptive scaling active: {session.telemetry.throttle_reason || 'Scaling back second desktop capture to protect local responsiveness.'}
          </p>
        {/if}
        <dl class="metric-grid">
          {#each telemetryRows as row (row.id)}
            <div class="metric">
              <dt>{row.label}</dt>
              <dd class="metric-value num">{formatMetricValue(row.metric)}</dd>
              <dd class="metric-scope">Scope: {row.metric.scope}</dd>
              {#if row.metric.detail}
                <dd class="metric-detail">{row.metric.detail}</dd>
              {/if}
            </div>
          {/each}
        </dl>
      </div>
    </details>
  {/if}

  <footer class="session-actions">
    <Button
      size="sm"
      variant="secondary"
      disabled={locked}
      busy={busyAction === 'emergency_disconnect'}
      onclick={() => (confirmKind = 'emergency')}
    >
      Emergency disconnect
    </Button>
    <Button
      size="sm"
      variant="secondary"
      disabled={locked}
      busy={busyAction === 'restart_session'}
      onclick={() => (confirmKind = 'restart')}
    >
      Restart second desktop
    </Button>
    <Button
      size="sm"
      variant="danger"
      disabled={locked}
      busy={busyAction === 'end_session'}
      onclick={() => (confirmKind = 'end')}
    >
      End second desktop
    </Button>
  </footer>
</section>

<Dialog
  open={confirmKind === 'emergency'}
  title="Emergency disconnect everyone from the second desktop?"
  description="Removes all devices, viewers and forwarded peripherals immediately. Running second desktop apps stay open and saved permissions remain on disk, but new attachments will require local approval until Rubylight restarts."
  dismissible={!busy}
  onclose={() => { if (!busy) confirmKind = null; }}
>
  {#snippet actions()}
    <Button variant="secondary" disabled={busy} onclick={() => (confirmKind = null)}>Cancel</Button>
    <Button variant="danger" busy={busyAction === 'emergency_disconnect'} onclick={() => void runConfirmed()}>
      Emergency disconnect
    </Button>
  {/snippet}
</Dialog>

<Dialog
  open={confirmKind === 'restart'}
  title="Restart second desktop session?"
  description={linuxHost ? 'Only files in ~/Documents are kept. The PC itself keeps running.' : 'Restarts only the second desktop session and its worker. This never reboots this PC or interrupts local games on the physical desktop.'}
  dismissible={!busy}
  onclose={() => { if (!busy) confirmKind = null; }}
>
  <div class="dialog-body">
    {#if session.affected_apps.length > 0}
      <p class="dialog-note">The following applications inside the private desktop will stop:</p>
      <ul class="affected-list">
        {#each session.affected_apps as app, index (`${index}-${app}`)}
          <li>{app}</li>
        {/each}
      </ul>
    {:else}
      <p class="dialog-note">Any applications currently open inside the private desktop will stop. Save open documents before restarting.</p>
    {/if}
  </div>
  {#snippet actions()}
    <Button variant="secondary" disabled={busy} onclick={() => (confirmKind = null)}>Cancel</Button>
    <Button variant="primary" busy={busyAction === 'restart_session'} onclick={() => void runConfirmed()}>
      Restart second desktop
    </Button>
  {/snippet}
</Dialog>

<Dialog
  open={confirmKind === 'end'}
  title="End second desktop session?"
  description={linuxHost ? 'Only files in ~/Documents are kept. Choose Leave to keep apps running.' : 'Signs out the second desktop session and closes every application running inside it. Any unsaved documents will be lost.'}
  dismissible={!busy}
  onclose={() => { if (!busy) confirmKind = null; }}
>
  <div class="dialog-body">
    {#if session.affected_apps.length > 0}
      <p class="dialog-note">Applications that will be closed:</p>
      <ul class="affected-list">
        {#each session.affected_apps as app, index (`${index}-${app}`)}
          <li>{app}</li>
        {/each}
      </ul>
    {/if}
    <p class="dialog-note">Choose Remove device to keep your apps running.</p>
  </div>
  {#snippet actions()}
    <Button variant="secondary" disabled={busy} onclick={() => (confirmKind = null)}>Cancel</Button>
    <Button variant="danger" busy={busyAction === 'end_session'} onclick={() => void runConfirmed()}>
      End second desktop
    </Button>
  {/snippet}
</Dialog>

<Dialog
  open={pendingRevokeViewer !== null}
  title={pendingRevokeViewer ? `Revoke viewer access for ${pendingRevokeViewer.name}?` : ''}
  description="Immediately disconnects this viewer and removes its saved the second desktop viewing permission."
  dismissible={!busy}
  onclose={() => { if (!busy) pendingRevokeViewer = null; }}
>
  {#snippet actions()}
    <Button variant="secondary" disabled={busy} onclick={() => (pendingRevokeViewer = null)}>Cancel</Button>
    <Button variant="danger" busy={pendingRevokeViewer !== null && busyAction === `revoke_viewer:${pendingRevokeViewer.id}`} onclick={() => void runRevokeViewer()}>
      Revoke viewer
    </Button>
  {/snippet}
</Dialog>

<style>
  .session-panel {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-4);
    padding: var(--inset);
    border-radius: var(--radius-lg);
    background: var(--panel);
    box-shadow: var(--edge), var(--shadow);
    min-width: 0;
  }
  .session-head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-2) var(--space-4);
  }
  .session-head h2 {
    font-size: var(--text-xl);
  }
  .meta {
    margin-top: var(--space-1);
    color: var(--muted);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
  .meta strong {
    color: var(--ink);
    font-weight: var(--weight-semibold);
  }
  .people {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .people li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2) var(--space-4);
    padding-block: var(--space-3);
    border-top: 1px solid var(--line);
  }
  .who {
    flex: 1 1 240px;
    min-width: 0;
    color: var(--ink-2);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
  h3 {
    color: var(--ink);
    font-size: var(--text);
    font-weight: var(--weight-semibold);
    letter-spacing: normal;
    line-height: var(--leading-snug);
    overflow-wrap: anywhere;
  }
  .outside {
    color: var(--warn);
  }
  .hint {
    max-width: 70ch;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .telemetry {
    margin-top: calc(var(--space-4) * -1);
    border-top: 1px solid var(--line);
  }
  .telemetry summary {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, auto) auto;
    align-items: center;
    gap: var(--space-1) var(--space-3);
    min-height: var(--bar-height);
    padding-block: var(--space-3);
  }
  .telemetry summary::after {
    margin-inline-end: var(--space-2);
  }
  @container (max-width: 560px) {
    .telemetry summary {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .summary-meta {
      grid-column: 1;
    }
    .telemetry summary::after {
      grid-area: 1 / 2 / span 2;
    }
  }
  .summary-label {
    font-size: var(--text);
    font-weight: var(--weight-semibold);
    color: var(--ink);
  }
  .summary-meta {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .telemetry-body {
    display: grid;
    gap: var(--space-3);
    padding-bottom: var(--space-4);
  }
  .throttle-note {
    font-size: var(--text-sm);
    color: var(--warn);
  }
  .metric-grid {
    margin: 0;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(136px, 100%), 1fr));
    gap: var(--space-4) var(--space-5);
  }
  .metric {
    min-width: 0;
  }
  /* On a phone two stand side by side; the odd last one, with the longest value, takes the line. */
  @container (max-width: 560px) {
    .metric:last-child:nth-child(odd) {
      grid-column: 1 / -1;
    }
  }
  .metric dt {
    font-size: var(--text-xs);
    color: var(--muted);
  }
  .metric dd {
    margin: 0;
  }
  .metric-value {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--ink);
  }
  .metric-scope,
  .metric-detail {
    font-size: var(--text-xs);
    line-height: var(--leading-snug);
    color: var(--muted);
  }
  .session-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding-top: var(--space-4);
    border-top: 1px solid var(--line);
  }
  .telemetry + .session-actions {
    margin-top: calc(var(--space-4) * -1);
  }
  .dialog-body {
    display: grid;
    gap: var(--space-3);
  }
  .dialog-note {
    font-size: var(--text-sm);
    line-height: var(--leading-snug);
    color: var(--ink-2);
  }
  .affected-list {
    margin: 0;
    padding-inline-start: var(--space-5);
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-sm);
    color: var(--ink);
  }
</style>
