<script lang="ts">
  import FailureText from '../components/FailureText.svelte';
  /**
   * The browser desktop before and after the picture: the one-time code, the wait for a yes at the
   * PC, and why the desktop is gone. One column of words beside the stone, like sign in.
   */
  import AuthLayout from '../components/AuthLayout.svelte';
  import Field from '../components/Field.svelte';
  import Icon from '../components/Icon.svelte';
  import Input from '../components/Input.svelte';
  import WorkButton from './WorkButton.svelte';
  import WorkSegments from './WorkSegments.svelte';
  import { endingWords } from './ending';
  import {
    WORK_AUTH_CODE_BYTES,
    formatRemainingGrant,
    validateWorkAuthInput,
    type WorkAuthRequest,
    type WorkEnding,
    type WorkRole,
    type WorkTheme,
  } from '../lib/webrtc/work';

  let {
    phase,
    returning = null,
    retryBlocked = false,
    onreconnect,
    code = $bindable(''),
    deviceName = $bindable(''),
    requestedRole = $bindable<WorkRole>('controller'),
    offerControl = true,
    theme = 'system',
    error = '',
    ending = null,
    approvalRemainingSec = null,
    hostName = '',
    busy = false,
    onsubmit,
    oncancel,
    onretry,
    onthemechange,
    onopendiagnostics,
  }: {
    returning?: 'waiting' | 'retry' | 'replaced' | null;
    retryBlocked?: boolean;
    onreconnect?: () => void;
    phase: 'auth' | 'approving' | 'connecting' | 'disconnected' | 'ended';
    code?: string;
    deviceName?: string;
    requestedRole?: WorkRole;
    offerControl?: boolean;
    theme?: WorkTheme;
    error?: string;
    ending?: WorkEnding | null;
    approvalRemainingSec?: number | null;
    hostName?: string;
    busy?: boolean;
    onsubmit: (request: WorkAuthRequest) => Promise<void> | void;
    oncancel: () => void;
    onretry: () => void;
    onthemechange: (next: WorkTheme) => void;
    onopendiagnostics: () => void;
  } = $props();

  const uid = $props.id();
  const codeId = `${uid}-code`;
  const nameId = `${uid}-name`;
  const ROLES: readonly { value: WorkRole; label: string }[] = [
    { value: 'controller', label: 'Control' },
    { value: 'viewer', label: 'Only watch' },
  ];
  const THEMES: readonly { value: WorkTheme; label: string }[] = [
    { value: 'system', label: 'Like this device' },
    { value: 'light', label: 'Light' },
    { value: 'dark', label: 'Dark' },
  ];

  let attemptedSubmit = $state(false);
  const validation = $derived(validateWorkAuthInput(code, deviceName));
  const codeError = $derived.by(() => {
    if (!validation.codeError || !(attemptedSubmit || code.trim().length > 0)) return '';
    const length = validation.codeBytes;
    return length > 0 && length !== WORK_AUTH_CODE_BYTES
      ? `A code has ${WORK_AUTH_CODE_BYTES} characters. This one has ${length}.`
      : validation.codeError;
  });
  const nameError = $derived(attemptedSubmit || deviceName.length > 0 ? validation.deviceNameError : '');
  const canSubmit = $derived(!busy && validation.valid);
  const words = $derived(ending ? endingWords(ending) : null);

  function handleSubmit(event: SubmitEvent) {
    event.preventDefault();
    attemptedSubmit = true;
    if (!canSubmit) return;
    void onsubmit({
      code: code.trim(),
      deviceName: deviceName.trim(),
      requestedRole: offerControl ? requestedRole : 'viewer',
    });
  }
</script>

<AuthLayout art nested>
  {#if returning === 'waiting'}
    <header>
      <span class="beacon returning" aria-hidden="true"></span>
      <h1 role="status">Reconnecting…</h1>
      {#if hostName}<p><bdi>{hostName}</bdi></p>{/if}
    </header>
    <div><WorkButton onclick={oncancel}>Cancel</WorkButton></div>
  {:else if returning}
    <header>
      {#if returning === 'replaced'}
        <h1 role="status">Another tab took over the stream.</h1>
      {:else}
        <h1 role="status">{words?.title}</h1>
        {#if ending?.code === 'approval-declined' || ending?.code === 'approval-expired'}<p>{words?.what}</p>{/if}
      {/if}
    </header>
    <div class="return">
      <WorkButton variant="primary" disabled={retryBlocked} onclick={onreconnect}>Reconnect</WorkButton>
      <WorkButton onclick={onretry}>Enter a code</WorkButton>
    </div>
  {:else if phase === 'auth'}
    <header>
      <h1>Open Second desktop</h1>
      <p>Paste the one-time code you got from the PC’s owner.</p>
    </header>

    {#if error}
      <div class="notice danger" role="alert">
        <Icon name="alert" size={18} />
        <FailureText title="This PC could not start the second desktop." detail={error} />
      </div>
    {/if}

    <form onsubmit={handleSubmit}>
      <Field label="Code" id={codeId} error={codeError}>
        <Input
          id={codeId}
          mono
          autocomplete="one-time-code"
          autocapitalize="off"
          spellcheck="false"
          required
          disabled={busy}
          invalid={Boolean(codeError)}
          describedby={codeError ? `${codeId}-error` : undefined}
          bind:value={() => code, (next) => (code = String(next ?? ''))}
        />
      </Field>
      <Field label="Name of this device" id={nameId} hint="The PC lists you under this name." error={nameError}>
        <Input
          id={nameId}
          required
          disabled={busy}
          invalid={Boolean(nameError)}
          describedby={nameError ? `${nameId}-error` : `${nameId}-hint`}
          bind:value={() => deviceName, (next) => (deviceName = String(next ?? ''))}
        />
      </Field>
      {#if offerControl}
        <WorkSegments
          legend="What you want to do"
          hideLegend
          options={ROLES}
          value={requestedRole}
          disabled={busy}
          onchange={(next) => (requestedRole = next)}
        />
      {:else}
        <p>Only watch</p>
      {/if}
      <div class="submit">
        <WorkButton variant="primary" type="submit" disabled={!canSubmit} {busy}>{busy ? 'Connecting…' : 'Connect'}</WorkButton>
      </div>
    </form>
  {:else if phase === 'approving'}
    <header>
      <span class="beacon" aria-hidden="true"></span>
      <h1>Waiting for a yes</h1>
      <p role="status">Someone at <bdi>{hostName || 'the PC'}</bdi> has to let you in.</p>
      {#if approvalRemainingSec !== null}<p class="time num">{formatRemainingGrant(approvalRemainingSec)}</p>{/if}
    </header>
    <div><WorkButton onclick={oncancel}>Cancel</WorkButton></div>
  {:else if phase === 'connecting'}
    <header>
      <span class="beacon" aria-hidden="true"></span>
      <h1 role="status">Connecting…</h1>
      {#if hostName}<p><bdi>{hostName}</bdi></p>{/if}
    </header>
    <div><WorkButton onclick={oncancel}>Cancel</WorkButton></div>
  {:else if words}
    <header>
      <h1>{words.title}</h1>
      <p role="status">{words.what}</p>
      <p>{words.next}</p>
    </header>
    <div><WorkButton variant="primary" onclick={onretry}>Enter a code</WorkButton></div>
  {/if}

  {#if phase === 'auth' || words}
    <div class="aside">
      <button type="button" onclick={onopendiagnostics}>Diagnostics</button>
      <label>
        <span>Theme</span>
        <select value={theme} onchange={(e) => onthemechange(e.currentTarget.value as WorkTheme)}>
          {#each THEMES as option (option.value)}<option value={option.value}>{option.label}</option>{/each}
        </select>
      </label>
    </div>
  {/if}
</AuthLayout>

<style>
  header {
    display: grid;
    justify-items: start;
  }
  header p + p {
    margin-top: var(--space-2);
    color: var(--ink-2);
    line-height: var(--leading-snug);
    text-wrap: pretty;
  }
  header .time {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .return { display: flex; flex-wrap: wrap; gap: var(--space-2); }
  .submit {
    display: grid;
  }
  /* What few people need, under the one thing to press. */
  .aside {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0 var(--space-4);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .aside button,
  .aside select {
    min-height: var(--control-height);
    padding: 0;
    border: 0;
    border-radius: var(--radius-xs);
    background: none;
    color: var(--ink-2);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .aside select option {
    background: var(--panel-raised);
    color: var(--ink);
  }
  .aside button:hover,
  .aside select:hover {
    color: var(--ink);
  }
  .aside label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
  }
  /* The same calm wait as an invited guest's: one dot and a ring that opens around it. */
  .beacon {
    position: relative;
    width: 12px;
    height: 12px;
    margin: var(--space-3) var(--space-3) var(--space-5);
    border-radius: 50%;
    background: var(--accent-text);
  }
  .beacon.returning { margin-inline-start: 0; }
  .beacon::after {
    content: '';
    position: absolute;
    inset: -12px;
    border: 1.5px solid var(--accent-text);
    border-radius: 50%;
    opacity: 0.5;
    animation: ring calc(var(--pulse-duration) * 1.5) var(--ease-standard) infinite;
  }
  @keyframes ring {
    from {
      opacity: 0.7;
      transform: scale(0.4);
    }
    to {
      opacity: 0;
      transform: scale(1.4);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .beacon.returning { margin-inline-start: 0; }
  .beacon::after {
      animation: none;
    }
  }
</style>
