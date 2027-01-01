<script lang="ts">
  import FailureText from '../FailureText.svelte';
  // The game page's co-op: choose Nucleus Co-op's folder, get the game's handler, then play together.
  // States come from lib/coop-view.ts.
  import { onMount, untrack } from 'svelte';
  import Banner from '../Banner.svelte';
  import Button from '../Button.svelte';
  import LoadState from '../LoadState.svelte';
  import Panel from '../Panel.svelte';
  import BackgroundGameHint from '../BackgroundGameHint.svelte';
  import Toggle from '../Toggle.svelte';
  import { api, type App, type CoopStatus } from '../../lib/api';
  import { AWAY_FROM_PC, COOP_LIMITS, OPEN_ON_PC, SPLIT_SCREEN_FIRST_RUN, helperForBackground, playTogether, pollsView, splitScreenApp } from '../../lib/coop-view';
  import { navigate } from '../../lib/router.svelte';
  import { failed } from '../../lib/feedback.svelte';
  import { poll } from '../../lib/format';
  import { statusLoader } from '../maintenance/status-loader';
  import { reason } from '../maintenance/util';
  import NucleusFolder from './NucleusFolder.svelte';
  import type { AppDraft } from './draft.svelte';

  let {
    uuid,
    draft,
    onsplit,
    initial = null,
  }: {
    /** The saved app's uuid. */
    uuid: string;
    /** The app form: the library entry switch saves with it. */
    draft: AppDraft;
    onsplit: (app: App) => void;
    /** A status to show before the first load (the tests render with one). */
    initial?: CoopStatus | null;
  } = $props();

  let status = $state<CoopStatus | null>(untrack(() => initial));
  let loadError = $state('');
  let startError = $state('');
  let mounted = false;
  let busy = $state('');

  const view = $derived(status ? playTogether(status, uuid) : null);

  const split = $derived(status && splitScreenApp(status, uuid));

  const loader = statusLoader(
    () => api.coop.status(),
    (value) => {
      status = value;
      loadError = '';
    },
    (error) => {
      loadError = reason(error);
    },
  );
  const load = loader.load;

  async function start() {
    busy = 'start';
    startError = '';
    const game = uuid;
    try {
      const { session } = await api.coop.start(game);
      if (mounted && uuid === game) navigate(`/#coop-${session}`);
    } catch (error) {
      if (uuid === game) startError = reason(error);
    } finally {
      busy = '';
    }
  }

  async function open() {
    busy = 'open';
    try {
      await api.coop.open();
    } catch (error) {
      failed('Opening the co-op helper failed', error);
    } finally {
      busy = '';
    }
    await load();
  }

  async function close() {
    busy = 'close';
    try {
      await api.coop.close();
    } catch (error) {
      failed('Closing the co-op helper failed', error);
    } finally {
      busy = '';
    }
    await load();
  }

  onMount(() => {
    mounted = true;
    if (!status) load();
    // Marked as a poll and paused while the tab is hidden, so a page left open lets the PC sleep.
    const stop = poll(() => {
      if (view && pollsView(view, status?.opened) && !busy) return loader.tick();
    }, 3000);
    return () => {
      mounted = false;
      stop();
    };
  });
</script>

{#snippet closeAction()}
  <Button busy={busy === 'close'} disabled={busy !== '' && busy !== 'close'} onclick={close}>Close the co-op helper</Button>
{/snippet}

{#snippet splitScreenAction()}
  {#if split}
    <div class="split">
      {#if view?.kind !== 'launcher'}<p class="lead">Playing on one TV?</p>{/if}
      <p class="muted note">Add a separate game that opens the co-op helper as administrator with Xbox One controllers. Choose the players and layout there.</p>
      <p class="muted note">{SPLIT_SCREEN_FIRST_RUN}</p>
      <Button icon="plus" disabled={draft.changed || busy !== ''} onclick={() => split && onsplit(split)}>Set up split screen</Button>
      {#if draft.changed && (view?.kind !== 'ready' || !draft.flag('coop-entry'))}<p class="muted note">Save or discard this game’s changes first.</p>{/if}
    </div>
  {/if}
{/snippet}

{#if loadError && !status}
  <Panel title="Play together">
    <LoadState error={loadError} what="the co-op status" onretry={load} />
  </Panel>
{:else if view && view.kind !== 'hidden'}
  <Panel title="Play together">
    <div class="play">
      {#if status?.install.notice && ['handler', 'ready', 'checking', 'broken'].includes(view.kind)}
        <!-- The folder kept isn't the pinned release, so the earlier install runs: say so, and let another be chosen. -->
        <NucleusFolder {status} onchosen={load} />
      {/if}
      {#if view.kind === 'unavailable'}
        <Banner tone="warn" title="Co-op can’t run on this PC">{view.reason}</Banner>
      {:else if view.kind === 'launcher'}
        <p class="muted">{view.text}</p>
        {@render splitScreenAction()}
      {:else if view.kind === 'setup' && status}
        <p class="lead">{view.text}</p>
        {#if !helperForBackground(status)}<BackgroundGameHint />{/if}
        <NucleusFolder {status} onchosen={load} />
      {:else if view.kind === 'failed' && status}
        <Banner tone="danger" title={view.title} live><FailureText detail={view.error} /></Banner>
        <NucleusFolder {status} onchosen={load} />
      {:else if view.kind === 'broken'}
        <Banner tone="danger" title="The co-op handlers didn’t load">
          <FailureText detail={view.error} />
          {#snippet actions()}<Button size="sm" icon="refresh" onclick={load}>Try again</Button>{/snippet}
        </Banner>
        {#if status && !status.install.notice}<NucleusFolder {status} onchosen={load} />{/if}
      {:else if view.kind === 'taken'}
        <Banner tone="warn" title="Co-op isn’t in the library">{view.reason}</Banner>
      {:else if view.kind === 'anti_cheat'}
        <Banner tone="warn" title={helperForBackground(status) ? 'No co-op or background streams for this game' : 'Co-op unavailable for this game'}>{view.reason}</Banner>
      {:else if view.kind === 'checking'}
        <p class="muted" role="status">Checking the co-op handlers…</p>
      {:else if view.kind === 'handler'}
        <p class="lead">{view.text}</p>
        {#if view.runs}<p class="muted note">{view.runs}</p>{/if}
        {#if view.openRefusal}
          <Banner tone="warn" title="The co-op helper can’t open on this account">{view.openRefusal}</Banner>
        {/if}
        <div class="action">
          <Button variant="primary" busy={busy === 'open'} disabled={status?.opened === true || view.openRefusal !== null} onclick={open}>Open the co-op helper on this PC</Button>
          {#if status?.opened}{@render closeAction()}{/if}
        </div>
        <p class="muted note">{view.steps}</p>
        <details class="away">
          <summary>Using this console away from the PC?</summary>
          <p class="muted note">{AWAY_FROM_PC}</p>
        </details>
      {:else if view.kind === 'ready'}
        {#if view.refusal}
          <Banner tone="warn" title={helperForBackground(status) ? 'No co-op or background streams on this account' : 'Co-op unavailable on this account'}>{view.refusal}</Banner>
        {:else}
          <p class="lead"><strong>{view.players}</strong> {view.start}</p>
          <div class="action">
            <Button variant="primary" icon="play" busy={busy === 'start'} disabled={draft.changed || busy !== ''} onclick={start}>
              {busy === 'start' ? 'Starting…' : 'Start co-op'}
            </Button>
            <p class="muted note">Once ready, the game closes after 2 minutes if nobody joins.</p>
          </div>
          {#if draft.changed}<p class="muted note">Save or discard this game’s changes first.</p>{/if}
          {#if startError}
            <Banner tone="warn" title="Can’t start co-op" live>{startError}</Banner>
          {/if}
        {/if}
        <Toggle
          label="Show “{view.entry}” in the library"
          hint="Saves with the app."
          bind:checked={() => draft.flag('coop-entry'), (value) => draft.setFlag('coop-entry', value)}
        />
        {#if !draft.flag('coop-entry')}<p class="muted note">Only Nightjar can join while this is hidden.</p>{/if}
        <p class="muted note">{COOP_LIMITS}</p>
        {#if view.runs}<p class="muted note">{view.runs}</p>{/if}
        {#if split && !view.refusal}
          {@render splitScreenAction()}
        {/if}
        {#if status?.opened}
          <div class="action">
            <span class="muted note">{OPEN_ON_PC}</span>
            {@render closeAction()}
          </div>
        {/if}
      {/if}
    </div>
  </Panel>
{/if}

<style>
  .play {
    display: grid;
    gap: var(--space-4);
    max-width: 68ch;
  }
  .split {
    display: grid;
    justify-items: start;
    gap: var(--space-2);
  }
  .lead {
    margin: 0;
    line-height: var(--leading);
  }
  .note {
    margin: 0;
    font-size: var(--text-xs);
    line-height: var(--leading-snug);
  }
  .action {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-4);
  }
  .away summary {
    cursor: pointer;
    font-weight: var(--weight-medium);
    font-size: var(--text-sm);
    padding-block: var(--space-2);
  }
  .away p {
    margin-top: var(--space-1);
  }
</style>
