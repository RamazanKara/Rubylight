<script lang="ts">
  /**
   * AI troubleshooting under its switch: who asks, who has access and until when,
   * what was read, and suggested settings to apply, decline or undo. Everything the
   * assistant wrote itself is shown as its own words.
   */
  import { onDestroy, onMount } from 'svelte';
  import Badge from '../Badge.svelte';
  import Button from '../Button.svelte';
  import CopyButton from '../CopyButton.svelte';
  import Disclosure from '../Disclosure.svelte';
  import { api } from '../../lib/api';
  import {
    assistantConfigSnippet,
    callText,
    RIGHTS,
    stateText,
    timeLeft,
    type AssistantClick,
    type AssistantStatus,
    type ProposalState,
  } from '../../lib/assistant';
  import { errorMessage } from '../../lib/errors';
  import { failed, notify } from '../../lib/feedback.svelte';
  import { poll } from '../../lib/format';

  let {
    unsaved = false,
    initial = undefined,
  }: {
    /** True while the switch has unsaved changes in Settings. */
    unsaved?: boolean;
    /** The first state, for tests. */
    initial?: AssistantStatus;
  } = $props();

  let loaded = $state<AssistantStatus | null>(null);
  let loadError = $state('');
  let busy = $state('');
  let alive = true;
  let latest = 0;

  const status = $derived(loaded ?? initial ?? null);
  // One row for each kind of call, so none is ever pushed out.
  const rows = $derived(status?.activity ?? []);
  const snippet = assistantConfigSnippet();
  const TONES: Record<ProposalState, 'accent' | 'ok' | 'neutral'> = {
    waiting: 'accent', applied: 'ok', declined: 'neutral', undone: 'neutral', lapsed: 'neutral',
  };

  async function refresh() {
    const run = ++latest;
    try {
      const reply = await api.assistant.status();
      if (!alive || run !== latest) return;
      loaded = reply;
      loadError = '';
    } catch (error) {
      if (alive && run === latest) loadError = errorMessage(error);
    }
  }

  async function click(what: AssistantClick, done: string) {
    if (busy) return;
    busy = `${what.action}:${'id' in what ? what.id : ''}`;
    const run = ++latest;
    try {
      const reply = await api.assistant.click(what);
      if (!alive || run !== latest) return;
      loaded = reply;
      loadError = '';
      notify(done, 'ok');
    } catch (error) {
      if (!alive) return;
      failed('That did not work', error);
      void refresh();
    } finally {
      busy = '';
    }
  }

  let stop: (() => void) | undefined;
  onMount(() => {
    stop = poll(() => (alive && !document.hidden && !busy ? refresh() : undefined), 2000);
  });
  onDestroy(() => {
    alive = false;
    stop?.();
  });
</script>

<section class="assistant" aria-label="AI troubleshooting" data-assistant>
  {#if unsaved}
    <p class="hint" role="status">Save your changes first. Then an assistant on this PC can ask for access.</p>
  {:else if loadError}
    <p class="hint warn" role="status">The assistant's state could not be read: {loadError}</p>
  {/if}

  {#if status?.pending}
    {@const asked = status.pending}
    <div class="ask" role="status">
      <div class="text">
        <h4>An AI assistant asks for access</h4>
        <p>It calls itself <q>{asked.client || 'nothing'}</q> and says: <q>{asked.reason || 'nothing'}</q></p>
        <p class="sub">For one hour it could read stream measurements, streaming settings, this PC's graphics card and monitors, and when devices streamed. The log and suggesting settings stay off until you turn them on. It usually sends what it reads to its provider. It cannot see the screen, type, click or change a setting.</p>
      </div>
      <div class="actions">
        <Button variant="primary" busy={busy === `allow:${asked.id}`} disabled={!!busy}
          onclick={() => void click({ action: 'allow', id: asked.id }, 'Access allowed for one hour.')}>Allow for one hour</Button>
        <Button variant="secondary" busy={busy === `deny:${asked.id}`} disabled={!!busy}
          onclick={() => void click({ action: 'deny', id: asked.id }, 'Access refused.')}>Don't allow</Button>
      </div>
    </div>
  {/if}

  {#if status?.grant}
    <div class="line">
      <p><Badge tone="ok">Has access</Badge> <q>{status.grant.client || 'An assistant'}</q>, {timeLeft(status.grant.remaining_seconds)} left</p>
      <Button size="sm" variant="secondary" busy={busy === 'end:'} disabled={!!busy}
        onclick={() => void click({ action: 'end' }, 'Access ended.')}>End access</Button>
    </div>
    {@const grant = status.grant}
    {#each RIGHTS as text (text.right)}
      {@const on = grant.rights[text.right]}
      <div class="line" data-right={text.right} data-on={on}>
        <p>{on ? text.on : text.off}</p>
        <Button size="sm" variant="secondary" busy={busy === `right:${grant.id}`} disabled={!!busy}
          onclick={() => void click({ action: 'right', id: grant.id, right: text.right, on: !on }, on ? 'Turned off.' : 'Turned on for this access.')}>{on ? text.withdraw : text.allow}</Button>
      </div>
    {/each}
  {:else if status && !status.pending && !unsaved}
    <p class="sub">No assistant has access now.</p>
  {/if}

  {#each status?.proposals ?? [] as proposal (proposal.id)}
    <div class="proposal" data-state={proposal.state}>
      <p class="head">
        <Badge tone={TONES[proposal.state] ?? 'neutral'}>{stateText(proposal.state)}</Badge>
        <span>Suggested for {proposal.device ? proposal.device : 'all devices'}</span>
      </p>
      <ul>
        {#each proposal.changes as change (change.setting)}
          <li><strong>{change.label}</strong>: {change.from} <span aria-hidden="true">→</span><span class="visually-hidden"> to </span> {change.to}</li>
        {/each}
      </ul>
      <p class="sub">The assistant says: <q>{proposal.reason}</q></p>
      {#if proposal.state === 'waiting'}
        <div class="actions">
          <Button size="sm" variant="primary" busy={busy === `apply:${proposal.id}`} disabled={!!busy}
            onclick={() => void click({ action: 'apply', id: proposal.id }, 'Applied. It counts from the next stream.')}>Apply</Button>
          <Button size="sm" variant="secondary" busy={busy === `decline:${proposal.id}`} disabled={!!busy}
            onclick={() => void click({ action: 'decline', id: proposal.id }, 'Declined.')}>Decline</Button>
        </div>
      {:else if proposal.state === 'applied'}
        <div class="actions">
          <Button size="sm" variant="secondary" busy={busy === `undo:${proposal.id}`} disabled={!!busy}
            onclick={() => void click({ action: 'undo', id: proposal.id }, 'Undone.')}>Undo</Button>
        </div>
      {/if}
    </div>
  {/each}

  {#if rows.length}
    <Disclosure variant="inline" title="What it read">
      <ul class="calls">
        {#each rows as row, index (index)}
          <li>{callText(row.call)}{row.times > 1 ? ` (${row.times} times)` : ''}{row.ok ? '' : ', refused'}<span class="muted">, {row.seconds_ago < 60 ? 'just now' : `${Math.round(row.seconds_ago / 60)} min ago`}</span></li>
        {/each}
      </ul>
    </Disclosure>
  {/if}

  {#if status?.devices.length && (status.grant || status.proposals.length)}
    <Disclosure variant="inline" title="Which device is which">
      <p class="sub">The assistant never learns a device's name. It uses these marks.</p>
      <dl>
        {#each status.devices as device (device.mark)}
          <div><dt>{device.mark}</dt><dd>{device.name}</dd></div>
        {/each}
      </dl>
    </Disclosure>
  {/if}

  <Disclosure variant="inline" title="Connect an assistant">
    <p class="sub">Add this to the MCP settings of Claude, Codex, Cursor or another assistant on this PC. Then ask it, for example: "My stream stutters on the TV. Find out why."</p>
    <div class="snippet">
      <CopyButton value={snippet} label="Copy the assistant's configuration" what="the configuration" showLabel />
      <pre><code>{snippet}</code></pre>
    </div>
  </Disclosure>
</section>

<style>
  .assistant {
    display: grid;
    gap: var(--space-4);
    padding: var(--space-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--sunken);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  h4, p, ul, dl, dd { margin: 0; }
  h4 { font-size: var(--text); font-weight: var(--weight-semibold); }
  ul { padding-inline-start: var(--space-5); }
  q { unicode-bidi: isolate; }
  .sub, .muted { color: var(--muted); }
  .hint { color: var(--ink-2); }
  .hint.warn { color: var(--warn); }
  .ask {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    background: var(--accent-soft);
  }
  .text { display: grid; gap: var(--space-2); }
  .actions { display: flex; flex-wrap: wrap; gap: var(--space-2); }
  .line, .head { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); }
  .line { justify-content: space-between; }
  .proposal {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--panel);
  }
  .calls, dl { display: grid; gap: var(--space-1); }
  dl div { display: flex; gap: var(--space-3); }
  dt { font-family: var(--mono); color: var(--muted); }
  .snippet { display: grid; gap: var(--space-2); justify-items: start; }
  pre {
    max-width: 100%;
    margin: 0;
    padding: var(--space-3);
    overflow-x: auto;
    border-radius: var(--radius-sm);
    background: var(--panel);
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
</style>
