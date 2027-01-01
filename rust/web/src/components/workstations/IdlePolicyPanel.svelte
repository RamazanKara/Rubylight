<script lang="ts">
  import { returnFocus } from '../../lib/design/focus';
  import Button from '../Button.svelte';
  import Choices from '../Choices.svelte';
  import Switch from '../settings/Switch.svelte';
  import WorkSection from './WorkSection.svelte';
  import {
    DEFAULT_IDLE_POLICY,
    IDLE_MODE_OPTIONS,
    idlePoliciesEqual,
    idlePolicySummary,
    type WorkstationIdleMode,
    type WorkstationIdlePolicy,
  } from '../../lib/workstations';

  let {
    saved = DEFAULT_IDLE_POLICY,
    draft = $bindable({ ...DEFAULT_IDLE_POLICY }),
    saving = false,
    disabled = false,
    onsave,
    onreset,
  }: {
    saved?: WorkstationIdlePolicy;
    draft?: WorkstationIdlePolicy;
    saving?: boolean;
    disabled?: boolean;
    onsave: (policy: WorkstationIdlePolicy) => Promise<void> | void;
    onreset: () => void;
  } = $props();

  const idPrefix = $props.id();
  const timeoutId = `${idPrefix}-timeout`;
  const lockId = `${idPrefix}-lock`;
  const dirty = $derived(!idlePoliciesEqual(saved, draft));

  function setMode(mode: WorkstationIdleMode) {
    draft = {
      ...draft,
      mode,
      timeout_minutes: mode === 'preserve' ? null : (draft.timeout_minutes ?? 30),
    };
  }

  function setTimeoutMinutes(rawValue: string) {
    const parsed = Number(rawValue);
    if (!Number.isFinite(parsed)) return;
    const clamped = Math.min(1440, Math.max(1, Math.round(parsed)));
    draft = { ...draft, timeout_minutes: clamped };
  }

  function handleSubmit(event: SubmitEvent) {
    event.preventDefault();
    if (!dirty || saving || disabled) return;
    void onsave({
      mode: draft.mode,
      timeout_minutes: draft.mode === 'preserve' ? null : (draft.timeout_minutes ?? 30),
      disconnect_on_lock: draft.disconnect_on_lock,
    });
  }
</script>

<WorkSection title="Idle policy" meta={dirty ? 'Unsaved change' : idlePolicySummary(saved)} attention={dirty}>
  <p class="intro">
    Choose what happens after the last device disconnects or stays idle. By default, second desktop applications and layout stay preserved indefinitely.
  </p>

  <form class="idle-form" onsubmit={handleSubmit}>
    <Choices
      legend="Second desktop idle behavior"
      hideLegend
      choices={IDLE_MODE_OPTIONS.map((option) => ({ ...option, tag: option.recommended ? 'Default' : undefined }))}
      value={draft.mode}
      disabled={saving || disabled}
      onchange={setMode}
    />

    {#if draft.mode !== 'preserve'}
      <div class="row">
        <label for={timeoutId}>
          {draft.mode === 'auto_detach' ? 'Detach idle attachments after (minutes)' : 'End detached second desktop after (minutes)'}
        </label>
        <input
          id={timeoutId}
          class="input num timeout-input"
          type="number"
          inputmode="numeric"
          min="1"
          max="1440"
          step="1"
          disabled={saving || disabled}
          value={draft.timeout_minutes ?? 30}
          oninput={(e) => setTimeoutMinutes(e.currentTarget.value)}
        />
      </div>
    {/if}

    <div class="row">
      <div class="lock-copy">
        <label for={lockId}>Disconnect on PC lock</label>
        <p id="{lockId}-hint" class="lock-hint">
          Disconnects devices from the private desktop when someone locks this PC. An automatic lock after
          idle time disconnects nobody.
        </p>
      </div>
      <Switch
        id={lockId}
        checked={draft.disconnect_on_lock}
        describedby="{lockId}-hint"
        disabled={saving || disabled}
        onchange={(next) => (draft = { ...draft, disconnect_on_lock: next })}
      />
    </div>

    {#if dirty}
      <div class="footer">
        <p class="note">New policy: <strong>{idlePolicySummary(draft)}</strong></p>
        <div class="buttons" use:returnFocus>
          <Button size="sm" disabled={saving} onclick={onreset}>Reset</Button>
          <Button size="sm" variant="primary" type="submit" {disabled} busy={saving}>Save idle policy</Button>
        </div>
      </div>
    {/if}
  </form>
</WorkSection>

<style>
  .intro {
    max-width: 70ch;
    color: var(--ink-2);
    font-size: var(--text-sm);
    margin-bottom: var(--space-4);
  }
  .idle-form {
    display: grid;
    gap: var(--space-4);
    min-width: 0;
  }
  .timeout-input {
    width: 7rem;
    text-align: end;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3) var(--space-5);
    font-size: var(--text-sm);
  }
  /* The switch stays beside its text on a phone. */
  .row:has(> .lock-copy) {
    flex-wrap: nowrap;
  }
  .row > label {
    font-weight: var(--weight-semibold);
  }
  .lock-copy {
    display: grid;
    gap: var(--space-1);
    min-width: 0;
  }
  .lock-copy label {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--ink);
  }
  .lock-hint {
    line-height: var(--leading-snug);
    color: var(--muted);
    max-width: 64ch;
  }
  .footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3) var(--space-4);
  }
  .note {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .note strong {
    color: var(--ink);
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
</style>
