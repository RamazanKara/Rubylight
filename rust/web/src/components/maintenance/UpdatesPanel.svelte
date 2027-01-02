<script lang="ts">
  import FailureText from '../FailureText.svelte';
  import { onDestroy, onMount, untrack, type Snippet } from 'svelte';
  import Button from '../Button.svelte';
  import Disclosure from '../Disclosure.svelte';
  import Icon from '../Icon.svelte';
  import Panel from '../Panel.svelte';
  import StatusPill from '../StatusPill.svelte';
  import LoadState from '../LoadState.svelte';
  import ReviewFix from '../overview/ReviewFix.svelte';
  import { api, type UpdatesState } from '../../lib/api';
  import { confirm, failed } from '../../lib/feedback.svelte';
  import { ago, marked, when } from '../../lib/format';
  import { link } from '../../lib/router.svelte';
  import { posixHost } from '../../lib/platform';
  import { refreshMetadata, session } from '../../lib/session.svelte';
  import { driverRepairChecks, driverWarningSummary, isPlaying, updateButtonsMode } from './updates';
  import { localTime, reason } from './util';

  /** `settings`: update settings shown above the status. `betas`: Beta releases as saved, which changes the status. */
  let { title = 'Updates', id, settings, betas }: { title?: string; id?: string; settings?: Snippet; betas?: unknown } = $props();

  let updates = $state<UpdatesState | null>(null);
  let loadError = $state('');
  type Action = 'check' | 'install' | 'installNow' | 'installIdle' | 'cancel';
  /** The request in flight, so only its own button spins. */
  let acting = $state<Action | null>(null);
  let reconnecting = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let alive = true;
  let requestId = 0;
  onDestroy(() => { alive = false; clearTimeout(timer); });
  const installed = $derived(session.metadata?.version ?? '');
  const latest = $derived(updates?.releases.find((release) => release.tag_name === updates?.latest_version) ?? updates?.releases[0] ?? null);
  const notes = $derived(latest?.body?.trim() ?? '');
  const available = $derived(updates?.update_available ?? false);
  const queued = $derived(['waiting', 'downloading', 'ready', 'installing'].includes(updates?.phase ?? ''));
  const playing = $derived(isPlaying(updates, session.live));
  const buttonsMode = $derived(updateButtonsMode(updates, session.live));
  /** The last install's outcome, unless the failure notice above already says it. */
  const lastInstall = $derived(queued || (updates?.phase === 'failed' && updates.last_install?.error === updates.error) ? null : updates?.last_install ?? null);
  const driversFailed = $derived(Boolean(lastInstall?.drivers_failed));
  const driverRepairs = $derived(driverRepairChecks(lastInstall));
  const progress = $derived(Math.min(100, Math.floor(100 * (updates?.downloaded_bytes ?? 0) / (updates?.download_size || 1))));

  async function load() {
    clearTimeout(timer);
    const id = ++requestId;
    if (!alive || document.hidden) return;
    try {
      const previous = updates?.phase;
      const next = await api.updates.state();
      if (!alive || id !== requestId) return;
      updates = next;
      loadError = '';
      reconnecting = false;
      // Back from an install: the sidebar should show the new version. A failure here is not an update error.
      if (previous === 'installing' && updates.phase !== 'installing') refreshMetadata().catch(() => {});
    } catch (error) {
      if (!alive || id !== requestId) return;
      if (updates?.phase === 'installing') reconnecting = true;
      else loadError = reason(error);
    } finally {
      if (alive && id === requestId && !document.hidden) {
        clearTimeout(timer);
        const active = updates?.checking || queued || updates?.last_install?.phase === 'installing';
        // A poll, not someone at the console (sleep after idle).
        timer = setTimeout(() => marked(load), active ? 2000 : 30000);
      }
    }
  }
  async function act(action: Action) {
    if (acting) return;
    if (action === 'installNow' && !(await confirm({
      title: 'Update now and end the game?',
      message: 'Streams end and games started from a device close, so save your game first. Rubylight restarts after installing.',
      confirm: 'Update now and end the game',
      danger: true,
    }))) return;
    acting = action;
    try {
      if (action === 'installIdle') await api.updates.installNow({ ifIdle: true });
      else if (action === 'installNow') await api.updates.installNow();
      else await api.updates[action]();
      await load();
    } catch (error) {
      failed('Update request failed', error);
      await load();
    } finally {
      acting = null;
    }
  }
  let shown = untrack(() => betas);
  $effect(() => {
    if (betas === shown) return;
    shown = betas;
    untrack(() => void load());
  });
  onMount(() => {
    const visibility = () => {
      clearTimeout(timer);
      if (document.hidden) requestId++;
      else void load();
    };
    document.addEventListener('visibilitychange', visibility);
    void load();
    return () => document.removeEventListener('visibilitychange', visibility);
  });
</script>

<Panel {title} {id} level={3}>
  {#snippet actions()}
    {#if available}<StatusPill status="warning" label="Update available" />
    {:else if latest && !updates?.check_failed}<StatusPill status="ready" label="Up to date" />{/if}
  {/snippet}
  {#if settings}<div class="settings">{@render settings()}</div>{/if}
  {#if updates}
    <div class="stack">
      <!-- The versions and Check now stay in view; schedule, notes and links fold below. -->
      <dl class="facts">
        <dt class="host-version">Installed</dt><dd class="num host-version">{installed || '…'}</dd>
        <dt>Latest release</dt>
        <dd>
          {#if latest}<span class="num">{latest.tag_name}</span>
            {#if latest.prerelease}<span class="muted"> · Beta</span>{/if}
            {#if latest.published_at}<span class="muted"> · {localTime(latest.published_at)}</span>{/if}
          {:else}<span class="muted">{updates.checked_at ? 'No releases found for your update settings' : updates.previous_check_at ? 'Not checked since Rubylight started' : 'Not checked yet'}</span>{/if}
        </dd>
      </dl>
      {#if updates.check_failed}<p class="notice warn" role="alert">The last check failed. Check that this PC can reach GitHub.{updates.check_error ? ` (${updates.check_error})` : ''}{updates.next_check_at != null ? ' Rubylight tries again automatically.' : ''}</p>{/if}
      {#if loadError}<div class="notice warn" role="alert"><FailureText title="Could not refresh update status." detail={loadError} /></div>{/if}
      {#if (updates.phase === 'waiting' || updates.phase === 'ready') && updates.now && updates.waiting_for}
        <p class="notice" role="status">{updates.queued_version} installs when that stream ends: {updates.waiting_for} Update now and end the game doesn’t wait.</p>
      {:else if (updates.phase === 'waiting' || updates.phase === 'ready') && updates.now}
        <p class="notice" role="status">Installing {updates.queued_version} now…</p>
      {:else if updates.phase === 'waiting' || updates.phase === 'ready'}
        <p class="notice" role="status">{updates.queued_version} is queued. Waiting until nobody is playing, or choose Update now and end the game.</p>
      {:else if updates.phase === 'downloading'}
        <p class="notice" role="status">Downloading {updates.queued_version}: {progress}%</p>
        <progress max="100" value={progress} aria-label="Update download">{progress}%</progress>
      {:else if updates.phase === 'installing'}
        <p class="notice" role="status">{reconnecting ? 'Rubylight is restarting. Reconnecting…' : 'Installing the update. Rubylight will restart shortly…'}</p>
      {:else if updates.phase === 'failed'}
        <div class="notice warn" role="alert"><FailureText title="The update failed." detail={updates.error ?? undefined} /></div>
      {/if}
      {#if lastInstall}
        <div class:warn={lastInstall.phase !== 'installed' || driversFailed} class="notice driver-notice" role="status">
          {#if lastInstall.phase === 'installed' && driversFailed}
            <p>{driverWarningSummary(lastInstall)}</p>
            {#if driverRepairs.length}
              <div class="row">
                {#each driverRepairs as repairCheck (repairCheck.id)}
                  <ReviewFix check={repairCheck} primary onfixed={() => void load()} onrecheck={() => void load()} />
                {/each}
              </div>
            {/if}
          {:else if lastInstall.phase === 'installed'}Installed {lastInstall.version} successfully.
          {:else if lastInstall.error}<FailureText title="The update failed." detail={lastInstall.error} />
          {:else}The last update did not report that it finished. If Installed above still shows the old version, install it again.{/if}
        </div>
      {/if}
      {#if updates.restart}<p class="notice warn" role="status">{updates.restart}</p>{/if}
      {#if updates.phase === 'failed' || lastInstall?.error}
        <p class="muted">If it keeps failing, <a href="/help" use:link>get the support bundle from Help</a> and attach it to a bug report.</p>
      {/if}
      {#if updates.installed_by}
        <p class="muted">Installed with {updates.installed_by.name}. {updates.install_supported ? 'You can update here or with this command:' : 'Update it with this command:'} <code>{updates.installed_by.command}</code></p>
      {:else if available && !updates.install_supported}
        <p class="notice">This copy of Rubylight can’t update itself. Download the new version from the release page.</p>
      {/if}
      <div class="actions-block">
        <div class="row">
          {#if buttonsMode === 'queued' && updates.phase !== 'installing'}
            {#if !updates.now || updates.waiting_for}
              <Button variant={playing ? 'secondary' : 'primary'} busy={acting === 'installNow' || acting === 'installIdle'} disabled={acting !== null} onclick={() => act(playing ? 'installNow' : 'installIdle')}>
                {playing ? 'Update now and end the game' : 'Update now'}
              </Button>
            {/if}
            <Button busy={acting === 'cancel'} disabled={acting !== null} onclick={() => act('cancel')}>Cancel update</Button>
          {:else if buttonsMode === 'idle'}
            <Button variant="primary" busy={acting === 'installIdle'} disabled={acting !== null} onclick={() => act('installIdle')}>Update now</Button>
          {:else if buttonsMode === 'playing'}
            <Button variant="primary" busy={acting === 'install'} disabled={acting !== null} onclick={() => act('install')}>Update when nobody plays</Button>
            <Button busy={acting === 'installNow'} disabled={acting !== null} onclick={() => act('installNow')}>Update now and end the game</Button>
          {/if}
          <Button icon="refresh" busy={acting === 'check' || updates.checking} disabled={queued || acting !== null} onclick={() => act('check')}>Check now</Button>
          {#if latest}<a class="release" href={latest.html_url} target="_blank" rel="noreferrer">Release page<Icon name="external" size={14} /></a>{/if}
        </div>
        {#if buttonsMode === 'idle'}
          <p class="idle-note">Nobody is playing. Takes about 15 seconds.</p>
        {/if}
      </div>
      <Disclosure variant="inline" title="Schedule and release notes">
        <div class="links">
        <dl class="facts">
          <dt>Last checked</dt><dd>{updates.checked_at ? `${ago(updates.checked_at)}${updates.check_failed ? ' (failed)' : ''}` : updates.previous_check_at ? ago(updates.previous_check_at) : 'Never'}</dd>
          {#if updates.next_check_at != null}
            <dt>Next check</dt><dd>{updates.deferred ? 'After the stream' : updates.next_check_at * 1000 <= Date.now() ? 'Shortly' : when(updates.next_check_at)}</dd>
          {/if}
          <dt>Automatic installation</dt><dd>{!updates.install_supported ? posixHost ? 'Unavailable — requires a release package' : 'Unavailable — requires the Windows service' : updates.update_check_interval <= 0 ? 'Off — automatic update checks are disabled' : updates.auto_update ? 'On — installs when idle' : 'Off — notify me first'}</dd>
        </dl>
        <Disclosure variant="inline" title="How installing works">
          <p class="about"><strong>Update when nobody plays</strong> waits for streams, pending connections and running apps to stop, then installs after one minute of idle time. <strong>Update now</strong> installs right away and restarts Rubylight. Settings and paired devices stay in place.</p>
        </Disclosure>
        {#if latest && notes}<Disclosure variant="inline" title="Release notes for {latest.name || latest.tag_name}"><pre class="notes">{notes}</pre></Disclosure>{/if}
        </div>
      </Disclosure>
    </div>
  {:else}<LoadState error={loadError} what="the update status" onretry={load} />{/if}
</Panel>

<style>
  /* Setting rows reach the panel's edges, above the status. */
  .settings {
    margin: calc(-1 * var(--inset)) calc(-1 * var(--inset)) var(--inset);
    border-bottom: 1px solid var(--line);
  }
  .actions-block {
    display: grid;
    gap: var(--space-2);
  }
  .idle-note {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-xs);
  }
  .driver-notice {
    display: grid;
    gap: var(--space-3);
  }
  .driver-notice p {
    margin: 0;
  }
  .links {
    display: grid;
    gap: var(--space-3);
    margin-top: var(--space-2);
  }
  .about {
    color: var(--ink-2);
    font-size: var(--text-sm);
  }
  .notes {
    margin: 0;
    padding: var(--space-3);
    border-radius: var(--radius);
    background: var(--sunken);
    max-height: 320px;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-size: var(--text-xs);
    line-height: 1.55;
  }
  .release {
    display: inline-flex;
    align-items: center;
    min-height: var(--control-height);
    gap: var(--space-1);
  }
</style>
