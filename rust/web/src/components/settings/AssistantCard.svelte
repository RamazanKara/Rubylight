<script lang="ts">
  import FailureText from '../FailureText.svelte';
  import { onMount, untrack } from 'svelte';
  import Badge from '../Badge.svelte';
  import Button from '../Button.svelte';
  import Switch from './Switch.svelte';
  import McpSetupCard from './McpSetupCard.svelte';
  import Disclosure from '../Disclosure.svelte';
  import { api } from '../../lib/api';
  import {
    callText,
    hotkey,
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
    onchange,
    initial = undefined,
  }: {
    onchange?: (on: boolean) => void;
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
  const agent = $derived(status?.agent);
  const control = $derived(agent?.awaiting_approval ? agent.pending_request_id : null);
  let desktopFor = $state('');
  const question = $derived(status?.pending?.id ?? control);
  function focusDenial(actions: HTMLElement) {
    actions.querySelector('button')?.focus();
  }
  function deny() {
    if (status?.pending) void click({ action: 'deny', id: status.pending.id }, 'Access refused.');
    else if (control) void supervise('deny_agent');
  }
  function escape(event: KeyboardEvent) {
    if (question && event.key === 'Escape' && !event.defaultPrevented && !document.querySelector('dialog[open]')) {
      event.preventDefault();
      deny();
    }
  }

  async function supervise(action: Parameters<typeof api.workstations.agentAction>[0], id?: string) {
    if (busy) return;
    busy = action;
    ++latest;
    try {
      await api.workstations.agentAction(action, id);
      await refresh();
    } catch (error) {
      loadError = errorMessage(error);
    } finally {
      busy = '';
    }
  }
  const TONES: Record<ProposalState, 'accent' | 'ok' | 'neutral'> = {
    waiting: 'accent', applied: 'ok', declined: 'neutral', undone: 'neutral', lapsed: 'neutral',
  };

  async function refresh() {
    if (!alive || document.hidden) return;
    const run = ++latest;
    try {
      const reply = await api.assistant.status();
      if (!alive || document.hidden || run !== latest) return;
      loaded = reply;
      loadError = '';
    } catch (error) {
      if (alive && !document.hidden && run === latest) loadError = errorMessage(error);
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
      if (what.action === 'requests') onchange?.(reply.requests);
      notify(done, 'ok');
    } catch (error) {
      if (!alive) return;
      failed('That did not work', error);
      void refresh();
    } finally {
      busy = '';
    }
  }

  onMount(() => {
    let stop: (() => void) | undefined;
    function visibility() {
      stop?.();
      stop = document.hidden ? undefined : poll(() => {
        if (alive && !document.hidden && !busy) return refresh();
      }, 2000);
    }
    document.addEventListener('visibilitychange', visibility);
    visibility();
    return () => {
      alive = false;
      stop?.();
      document.removeEventListener('visibilitychange', visibility);
    };
  });
</script>

<svelte:window onfocus={() => !busy && refresh()} onkeydown={escape} />
<section class="assistant" aria-label="AI assistant" data-assistant id="ai-assistant">
  <h2>AI assistant</h2>
  {#if loadError}
    <div class="line" role="alert"><FailureText title="That did not work." detail={loadError} /><Button size="sm" onclick={refresh}>Retry</Button></div>
  {/if}
  {#if status}
    <div class="line" data-setting="mcp_allow_requests">
      <div class="text">
        <label for="allow-requests">Allow requests</label>
        <p class="sub" id="assistant-help">You decide each time an assistant asks to check a stream or use the PC.</p>
      </div>
      <span class="control"><Switch id="allow-requests" describedby="assistant-help" checked={status.requests} disabled={!!busy}
        onchange={(on) => void click({ action: 'requests', on }, on ? 'Requests allowed.' : 'Access ended and requests turned off.')} /></span>
    </div>
    {#if status.notice}
      <div class="line" role="status">
        <p>AI settings changed. {#if status.notice & 1}Turn on Allow requests to use either feature. {/if}{#if status.notice & 2}Screen control now needs your approval every time.{/if}</p>
        <Button size="sm" onclick={() => void click({ action: 'acknowledge' }, 'Notice dismissed.')}>Got it</Button>
      </div>
    {/if}
  {:else if !loadError}
    <p role="status">Checking access…</p>
  {/if}
  {#if status?.requests}
    {#if !status.enabled}
      <div class="line"><p>The assistant helper is waiting for Rubylight.</p><Button size="sm" onclick={() => void click({ action: 'requests', on: true }, 'Checking again.')}>Retry</Button></div>
    {:else if agent?.enabled && !agent.takeover_hotkey_registered}
      <div class="line">
        <p>Screen control is blocked because {hotkey(agent.hotkey)} is unavailable.</p>
        {#if agent.hotkey !== 'Ctrl+Alt+Esc'}
          <Button size="sm" onclick={() => void click({ action: 'restore_shortcut' }, 'Default shortcut restored.')}>Restore Ctrl+Alt+Esc</Button>
        {:else}
          <Button size="sm" onclick={refresh}>Retry</Button>
        {/if}
      </div>
    {/if}

    {#if status.pending}
      {@const asked = status.pending}
      {#key asked.id}
        {@const askedId = untrack(() => asked.id)}
        <div class="ask" role="group" aria-labelledby="measure-question">
          <h3 id="measure-question">Read stream measurements?</h3>
          <p>“<bdi>{asked.client || 'An assistant'}</bdi>” says “<bdi>{asked.reason || 'No reason given'}</bdi>”</p>
          <p>For one hour it can read measurements, stream settings, hardware details and recent stream history. It cannot see the screen, type, click or change a setting. The log and suggestions stay off until you turn them on.</p>
          <p class="sub">What it reads may go to its provider.</p>
          <div class="actions" use:focusDenial>
            <Button disabled={!!busy} onclick={deny}>Don't allow</Button>
            <Button variant="primary" busy={busy === `allow:${asked.id}`} disabled={!!busy}
              onclick={() => void click({ action: 'allow', id: askedId }, 'Access allowed for one hour.')}>Allow for one hour</Button>
          </div>
        </div>
      {/key}
    {:else if agent && control}
      {@const desktop = agent.signed_in || desktopFor === control}
      {@const available = desktop || status.separate_available}
      {#key desktop + control}
        {@const requestId = untrack(() => control)}
        {@const signedIn = untrack(() => desktop && !agent.signed_in)}
        <div class="ask" role="group" aria-labelledby="control-question">
          <h3 id="control-question">{desktop ? 'Use my signed-in desktop?' : 'Use the separate display?'}</h3>
          <p>The assistant asks “<bdi>{agent.reason || 'No reason given'}</bdi>”</p>
          {#if available}
            <p>For up to one hour it can see this screen, click and type. It could open files or send messages. Pictures may go to its provider.</p>
            <p>Move the mouse to pause or press <kbd>{hotkey(agent.hotkey)}</kbd> to take over.</p>
          {:else}
            <p>A separate display cannot be verified on this PC. The assistant has no screen access.</p>
          {/if}
          <div class="actions" use:focusDenial>
            <Button disabled={!!busy} onclick={deny}>Don't allow</Button>
            {#if !desktop && status.target === 'ask'}
              <Button disabled={!!busy} onclick={() => desktopFor = requestId}>Use my signed-in desktop…</Button>
            {/if}
            {#if available && agent.takeover_hotkey_registered}
              <Button variant="primary" disabled={!!busy}
                onclick={() => signedIn
                  ? void click({ action: 'signed_in', id: requestId }, 'Desktop control allowed for this session.')
                  : void supervise('approve_agent', requestId)}>Allow for one hour</Button>
            {/if}
          </div>
        </div>
      {/key}
    {:else if agent?.active}
      <div class="line active" role="status" data-screen-control>
        <div class="text"><h3>{agent.signed_in ? 'Using your signed-in desktop' : 'Using the separate display'}</h3>
          <p>{timeLeft(agent.remaining_seconds)} left · Press <kbd>{hotkey(agent.hotkey)}</kbd> to take over.</p>
        </div>
        <div class="actions">
          <Button disabled={!!busy} onclick={() => void supervise('pause_agent')}>Pause</Button>
          <Button variant="danger" disabled={!!busy} onclick={() => void supervise('takeover_agent')}>Take over</Button>
        </div>
      </div>
    {:else if agent?.killed}
      <div class="line"><p>Control stopped. Reset lets an assistant ask again.</p>
        <Button disabled={!!busy} onclick={() => void supervise('reset_agent')}>Reset</Button>
      </div>
    {:else if agent?.paused}
      <p role="status">Control paused. The assistant must ask again.</p>
    {/if}

  {#if status?.grant}
    <div class="line">
      <div class="text grant">
        <Badge tone="ok">Reading stream measurements</Badge>
        <p>“<bdi>{status.grant.client || 'An assistant'}</bdi>” · {timeLeft(status.grant.remaining_seconds)} left</p>
      </div>
      <Button size="sm" variant="secondary" busy={busy === 'end:'} disabled={!!busy}
        onclick={() => void click({ action: 'end' }, 'Access ended.')}>End access</Button>
    </div>
    {#key status.grant.id}
    {@const grant = status.grant}
    {#each RIGHTS as text (text.right)}
      {@const on = grant.rights[text.right]}
      <div class="line" data-right={text.right} data-on={on}>
        <p>{on ? text.on : text.off}</p>
        <Button size="sm" variant="secondary" busy={busy === `right:${grant.id}`} disabled={!!busy}
          onclick={() => void click({ action: 'right', id: grant.id, right: text.right, on: !on }, on ? 'Turned off.' : 'Turned on for this access.')}>{on ? text.withdraw : text.allow}</Button>
      </div>
    {/each}
    {/key}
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
      <p class="sub">The assistant says: “<bdi>{proposal.reason}</bdi>”</p>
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

    <McpSetupCard {status} retry={refresh} />
  {/if}
</section>

<style>
  .assistant { display: grid; gap: var(--space-4); min-width: 0; overflow-wrap: anywhere; }
  h2, h3, p, ul, dl, dd { margin: 0; }
  h2 { font-size: var(--text-lg); }
  h3, label { font-size: var(--text); font-weight: var(--weight-semibold); }
  ul { padding-inline-start: var(--space-5); }
  .grant { justify-items: start; }
  .sub, .muted { color: var(--muted); font-size: var(--text-sm); }
  .ask, .line, .proposal {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--panel);
  }
  .ask { border-color: var(--accent); background: var(--accent-soft); }
  .active { background: var(--ok-soft); border-color: var(--ok); }
  .text { display: grid; gap: var(--space-1); }
  .actions, .line, .head { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); }
  .line { justify-content: space-between; }
  .line > p, .line > .text { flex: 1 1 14rem; }
  .line[data-setting] { flex-wrap: nowrap; gap: var(--space-4); }
  .control { display: flex; align-items: center; }
  .calls, dl { display: grid; gap: var(--space-1); }
  dl div { display: flex; gap: var(--space-3); }
  dt { font-family: var(--mono); color: var(--muted); }
  @media (max-width: 36rem) {
    .ask .actions { display: grid; grid-template-columns: minmax(0, 1fr); }
    .ask .actions :global(button) { width: 100%; white-space: normal; }
    .grant { flex-basis: 100%; }
  }
</style>
