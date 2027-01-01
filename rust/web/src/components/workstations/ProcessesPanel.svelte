<script lang="ts">
  import Button from '../Button.svelte';
  import Dialog from '../Dialog.svelte';
  import WorkSection from './WorkSection.svelte';
  import { keepRowFocus } from '../../lib/design/focus';
  import { formatActivityTime, type WorkstationProcess } from '../../lib/workstations';

  let {
    processes,
    generation = null,
    disabled = false,
    terminatingPid = null,
    onterminate,
  }: {
    processes: WorkstationProcess[];
    generation?: number | null;
    disabled?: boolean;
    terminatingPid?: number | null;
    onterminate: (proc: WorkstationProcess) => Promise<void> | void;
  } = $props();

  let pending = $state<WorkstationProcess | null>(null);
  const count = $derived(processes.length);
  const canTerminate = $derived(generation !== null && !disabled);

  function usage(proc: WorkstationProcess): string {
    const cpu = proc.cpu_percent == null ? '' : ` · ${proc.cpu_percent.toFixed(1)}% CPU`;
    const memory = proc.memory_mib == null ? '' : ` · ${Math.round(proc.memory_mib)} MiB`;
    return cpu + memory;
  }

  async function confirmTerminate() {
    const proc = pending;
    if (!proc) return;
    pending = null;
    await onterminate(proc);
  }
</script>

<WorkSection title="Second desktop processes" meta={count ? `${count} ${count === 1 ? 'process' : 'processes'}` : 'None running'}>
  <p class="intro">
    Only programs running in the private desktop. What runs on this PC’s own desktop is not listed.
  </p>

  {#if count === 0}
    <p class="empty">No user processes are currently reported in the second desktop session.</p>
  {:else}
    <ul class="items" {@attach keepRowFocus}>
      {#each processes as proc (`${proc.pid}-${proc.start_time_ms}`)}
        <li>
          <div class="info">
            <p class="name"><strong>{proc.name}</strong>{proc.title ? ` · ${proc.title}` : ''}</p>
            <p class="meta num">PID {proc.pid}{usage(proc)} · Started {formatActivityTime(proc.start_time_ms).label}</p>
          </div>
          <!-- Windows' own processes keep the session alive, so they get no button. -->
          {#if proc.protected}
            <span class="meta">Protected</span>
          {:else}
            <Button
              size="sm"
              variant="danger"
              disabled={!canTerminate || terminatingPid !== null}
              busy={terminatingPid === proc.pid}
              onclick={() => (pending = proc)}
            >
              Terminate<span class="visually-hidden"> {proc.name}</span>
            </Button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</WorkSection>

<Dialog
  open={pending !== null}
  title={pending ? `Terminate ${pending.name}?` : ''}
  description="Ending a process immediately can lose unsaved changes in that application."
  dismissible={terminatingPid === null}
  onclose={() => { if (terminatingPid === null) pending = null; }}
>
  {#if pending}
    {@const started = formatActivityTime(pending.start_time_ms)}
    <dl class="facts">
      <dt>Process</dt>
      <dd>{pending.name}</dd>
      {#if pending.title}
        <dt>Window</dt>
        <dd>{pending.title}</dd>
      {/if}
      <dt>Process ID</dt>
      <dd class="num">{pending.pid}</dd>
      <dt>Verified start time</dt>
      <dd>{started.label}</dd>
    </dl>
  {/if}
  {#snippet actions()}
    <Button variant="secondary" disabled={terminatingPid !== null} onclick={() => (pending = null)}>Cancel</Button>
    <Button variant="danger" busy={terminatingPid !== null} onclick={() => void confirmTerminate()}>
      Terminate process
    </Button>
  {/snippet}
</Dialog>

<style>
  .intro {
    max-width: 70ch;
    color: var(--ink-2);
    margin-bottom: var(--space-3);
    font-size: var(--text-sm);
  }
  .empty {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .items {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2) var(--space-4);
    padding-block: var(--space-3);
    font-size: var(--text-sm);
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  .info {
    display: grid;
    flex: 1 1 260px;
    gap: 2px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .meta {
    color: var(--muted);
  }
</style>
