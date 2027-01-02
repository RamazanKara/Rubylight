<script lang="ts">
  import { linuxHost } from '../../lib/platform';
  import Button from '../Button.svelte';
  import StatusPill from '../StatusPill.svelte';
  import ObstacleList from './ObstacleList.svelte';
  import WorkCheck from './WorkCheck.svelte';
  import {
    isOptionalWorkstationCheck,
    isTransitionalSetupState,
    orderChecks,
    repairNeeds,
    setupStateLabel,
    setupStatePill,
    summarizeChecks,
    type WorkstationAsking,
    type WorkstationCapabilities,
    type WorkstationCheck,
    type WorkstationObstacle,
    type WorkstationRepairAction,
    type WorkstationSetupState,
  } from '../../lib/workstations';

  let {
    checks,
    capabilities,
    enabled = false,
    setupState,
    setupMessage,
    asking,
    stale = false,
    repair = null,
    repairing = false,
    disabled = false,
    listed = true,
    obstacles,
    onePress,
    onrepair,
    onsetup,
  }: {
    checks: WorkstationCheck[];
    capabilities?: WorkstationCapabilities;
    enabled?: boolean;
    setupState?: WorkstationSetupState;
    setupMessage?: string;
    /** Where the question for the Windows password stands. */
    asking?: WorkstationAsking;
    stale?: boolean;
    repair?: WorkstationRepairAction | null;
    repairing?: boolean;
    disabled?: boolean;
    /** List the checks here; the open setup lists them itself. */
    listed?: boolean;
    /** Everything in the way at once. An earlier host sends none and has only its checks. */
    obstacles?: WorkstationObstacle[];
    /** One yes to everything in that list that Rubylight changes by itself. */
    onePress?: WorkstationRepairAction;
    onrepair?: (action: WorkstationRepairAction) => void;
    onsetup?: () => void;
  } = $props();

  const inTheWay = $derived(obstacles?.filter((one) => one.blocks).length ?? 0);
  // Nothing is broken then: Windows only wants to hear the password.
  const onlyPassword = $derived(
    setupState === 'blocked' && inTheWay === 1 && Boolean(obstacles?.some((one) => one.id === 'password')),
  );

  // Keep the host's explanation intact. Platform and sign-in restrictions
  // come first, then a failed encoder with a direct route to its settings.
  // Optional capability notes (e.g. unsupported microphone input) stay in the
  // check list without downgrading an already-ready Workstation host.
  const blocked = $derived(checks.filter((check) => check.state === 'blocked'));
  const isOptionalCheck = (check: WorkstationCheck) =>
    setupState !== undefined && isOptionalWorkstationCheck(check, { capabilities });
  const ordered = $derived(orderChecks(checks, { setupState, capabilities }));
  // What only waits for a start of Work is no finding. A start that was refused has its reason
  // above and, where there is one, on a blocked check.
  const waits = (check: WorkstationCheck) =>
    check.state === 'pending' && setupState !== undefined && (setupState !== 'ready' || isOptionalCheck(check));
  const first = $derived(
    stale || obstacles
      ? undefined
      : blocked.find((check) => check.id === 'windows' || check.id === 'console') ??
          blocked.find((check) => check.id === 'encoder') ??
          ordered.find((check) => check.state !== 'pass' && !waits(check)),
  );
  const remaining = $derived(ordered.filter((check) => check !== first));
  const summary = $derived(summarizeChecks(remaining));
  // The counts say the same as the rows do.
  const isGameCheck = (check: WorkstationCheck) => check.state === 'pending' && check.id === 'controllers';
  const gameCheckCount = $derived(remaining.filter(isGameCheck).length);
  const optionalPendingCount = $derived(
    remaining.filter((check) => isOptionalCheck(check) && !isGameCheck(check)).length,
  );
  const requiredPendingCount = $derived(Math.max(0, summary.pending - optionalPendingCount - gameCheckCount));
  const pendingCount = $derived.by(() => {
    if (setupState === 'unconfigured') return `${requiredPendingCount} checked when you turn on the second desktop`;
    if (isTransitionalSetupState(setupState)) return `${requiredPendingCount} being checked`;
    return `${requiredPendingCount} not confirmed yet`;
  });
  const counts = $derived(
    [
      summary.blocked && `${summary.blocked} blocked`,
      summary.unknown && `${summary.unknown} unknown`,
      requiredPendingCount && pendingCount,
      gameCheckCount && `${gameCheckCount} checked when a background game starts`,
      optionalPendingCount && `${optionalPendingCount} optional`,
      summary.pass && `${summary.pass} passed`,
    ]
      .filter(Boolean)
      .join(' · '),
  );

  const effectiveSetupState = $derived<WorkstationSetupState>(
    setupState ?? (enabled && !linuxHost ? (first ? 'blocked' : 'ready') : blocked.length > 0 ? 'blocked' : 'unconfigured'),
  );

  const heading = $derived.by(() => {
    if (stale) return 'Second desktop status is out of date';
    if (asking === 'button') return 'Press the button on the PC’s screen';
    if (asking === 'windows') return 'Type your password into the window from Windows';
    if (asking === 'again') return 'Windows did not accept that password';
    if (asking === 'signing_in') return 'Second desktop is opening…';
    if (onlyPassword) return 'Windows needs your password';
    if (setupState === 'checking') return 'Checking second desktop isolation…';
    if (setupState === 'starting') return 'Starting second desktop…';
    if (setupState === 'repairing') return 'Applying second desktop repair…';
    if (setupState === 'needs_restart') return 'Restart Windows to finish setup';
    if (setupState === 'blocked') return 'Second desktop setup needs attention';
    if (setupState === 'ready' || (!linuxHost && enabled)) {
      if (!checks.length || first || inTheWay) return 'Review this PC’s checks';
      return 'Second desktop is ready';
    }
    return 'Set up the second desktop';
  });

  const leadBody = $derived.by(() => {
    if (stale) return 'Check again to confirm this PC’s status and saved permissions.';
    if (asking === 'button') return 'A small Rubylight window is on top there. Press its button, and Windows asks for your password.';
    if (asking === 'windows') return 'If Windows offers to remember your password, you decide. Rubylight does not save it.';
    if (asking === 'again') return 'Its window asks once more. Type the password of your Windows account, not a PIN.';
    if (asking === 'signing_in') return 'Windows is signing in.';
    if (onlyPassword && obstacles?.some((one) => one.id === 'password' && one.action.repair)) {
      return 'A small window opens on the PC’s screen, and from there Windows asks for your password.';
    }
    // The list says it in full.
    if ((setupState === 'blocked' || setupState === 'ready') && inTheWay) {
      return inTheWay === 1 ? 'One thing is in the way.' : 'Go through this list from top to bottom.';
    }
    if (setupMessage) return setupMessage;
    if (setupState === 'checking') {
      return 'Rubylight is verifying session, display, input, audio and clipboard isolation on this PC.';
    }
    if (setupState === 'starting') {
      return 'Rubylight is starting the second desktop listener and preparing isolated sessions on this PC.';
    }
    if (setupState === 'repairing') {
      return 'Rubylight is applying the requested second desktop repair and re-verifying PC readiness.';
    }
    if (setupState === 'needs_restart') {
      return 'Applied second desktop changes require a Windows restart before isolated sessions can start.';
    }
    if (setupState === 'blocked') {
      return 'Resolve the blocked PC checks below, then save your approved apps and enable the second desktop.';
    }
    if (setupState === 'ready' || (!linuxHost && enabled)) {
      if (!checks.length) return 'PC checks will appear when Rubylight finishes starting.';
      if (linuxHost) return first ? 'Review this PC’s checks' : 'Review device access for a private desktop.';
      if (first) return 'Rubylight hasn’t verified all the checks for an isolated Windows desktop yet.';
      return 'Windows apps run in an isolated session beside local games. Choose which paired devices may view or control it.';
    }
    if (linuxHost) return 'Review device access for a private desktop.';
    return 'Check this PC, choose the programs and folders your devices may use, then turn it on. Games on this PC keep running beside it.';
  });
</script>

<section class="readiness" aria-labelledby="work-availability">
  <div class="title-row">
    <h2 id="work-availability" aria-live="polite">{heading}</h2>
    <!-- The heading already says that it is ready, not set up or waits for the password. -->
    {#if !stale && !asking && !onlyPassword && effectiveSetupState !== 'ready' && effectiveSetupState !== 'unconfigured'}
      <StatusPill status={setupStatePill(effectiveSetupState)} label={setupStateLabel(effectiveSetupState)} />
    {/if}
  </div>
  <p class="lead">{leadBody}</p>

  {#if first && listed}
    <div class="finding">
      <WorkCheck
        check={first}
        {setupState}
        {capabilities}
        {stale}
        primary={!repair}
        {disabled}
        {repairing}
        onrepair={repair && first.repair?.id === repair.id ? undefined : onrepair}
      />
    </div>
  {/if}

  {#if obstacles?.length && !stale}
    <ObstacleList {obstacles} {onePress} {disabled} {repairing} {onrepair} {onsetup} />
  {:else if repair && !stale && onrepair}
    {@const needs = repairNeeds(repair)}
    <div class="repair">
      <div>
        <h3>{repair.label}</h3>
        {#if repair.summary}<p>{repair.summary}</p>{/if}
        {#if needs}<p class="needs">{needs}</p>{/if}
      </div>
      <Button size="sm" variant="primary" disabled={disabled || repairing} busy={repairing} onclick={() => onrepair(repair)}>
        Review repair
      </Button>
    </div>
  {/if}

  {#if remaining.length && listed}
    <details class="checks">
      <summary>
        <span class="label">{stale ? 'Last known PC checks' : first ? 'Other PC checks' : 'PC checks'}</span>
        <span class="counts">{counts}</span>
      </summary>
      <ul>
        {#each remaining as check (check.id)}
          <li><WorkCheck {check} {setupState} {capabilities} {stale} {disabled} {repairing} {onrepair} /></li>
        {/each}
      </ul>
    </details>
  {/if}
</section>

<style>
  .readiness {
    container-type: inline-size;
    min-width: 0;
    padding: var(--inset) var(--inset) 0;
  }
  .title-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
  }
  h2 { font-size: clamp(var(--text-lg), 3.2cqw, var(--text-xl)); text-wrap: balance; }
  p { max-width: 70ch; color: var(--ink-2); }
  .lead { margin-top: var(--space-2); padding-bottom: var(--space-5); }
  .finding { margin-bottom: var(--space-3); border-top: 1px solid var(--line); }
  .repair {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3) var(--space-4);
    padding-block: var(--space-4);
    border-top: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .repair > div { flex: 1 1 280px; min-width: 0; }
  h3 { font-size: var(--text-sm); font-weight: var(--weight-semibold); letter-spacing: normal; line-height: var(--leading-snug); }
  .needs { color: var(--muted); font-size: var(--text-xs); }
  .checks { border-top: 1px solid var(--line); }
  summary {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--space-1) var(--space-3);
    min-height: var(--bar-height);
    padding-block: var(--space-4);
  }
  .label { font-weight: var(--weight-semibold); }
  .counts { color: var(--muted); font-size: var(--text-sm); font-variant-numeric: tabular-nums; text-align: end; }
  summary::after { margin-inline-end: var(--space-2); }
  ul { list-style: none; margin: 0; padding: 0 0 var(--space-2); }
  li { border-top: 1px solid var(--line); }
  @container (max-width: 560px) {
    summary { grid-template-columns: minmax(0, 1fr) auto; }
    .counts { grid-column: 1; text-align: start; }
    summary::after { grid-column: 2; grid-row: 1 / span 2; }
  }
</style>
