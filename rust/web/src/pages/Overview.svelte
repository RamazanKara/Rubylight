<script lang="ts">
  import FailureText from '../components/FailureText.svelte';
  import { linuxHost, macHost, posixHost } from '../lib/platform';
  import { onMount, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import ArtStage from '../components/ArtStage.svelte';
  import AppCover from '../components/library/AppCover.svelte';
  import CoopCard from '../components/overview/CoopCard.svelte';
  import GuestsCard from '../components/overview/GuestsCard.svelte';
  import InviteCard from '../components/overview/InviteCard.svelte';
  import { coverPath, coverStyle } from '../components/library/app';
  import { launcherOf, LAUNCHER_NAMES } from '../components/library/selection.svelte';
  import { homeLead, notes, problems } from '../lib/host-readiness';
  import { errorMessage as reason } from '../lib/errors';
  import { dismissWarning, fixes } from '../lib/host-fixes.svelte';
  import HostAddress from '../components/HostAddress.svelte';
  import Panel from '../components/Panel.svelte';
  import StatusPill from '../components/StatusPill.svelte';
  import ConnectHelp from '../components/overview/ConnectHelp.svelte';
  import PairingBanner from '../components/PairingBanner.svelte';
  import PairPanel from '../components/devices/PairPanel.svelte';
  import ConnectionList from '../components/overview/ConnectionList.svelte';
  import { extractWorkstationOverview, workBrowserUrl } from '../lib/workstations';
  import { checkLink, gameAccess, gameStep, type GameAccess } from '../components/overview/game-readiness';
  import ReviewFix from '../components/overview/ReviewFix.svelte';
  import HostReadiness from '../components/overview/HostReadiness.svelte';
  import RunningApp from '../components/overview/RunningApp.svelte';
  import LiveCommandStage from '../components/overview/LiveCommandStage.svelte';
  import StreamCard from '../components/overview/StreamCard.svelte';
  import RecentClips from '../components/dvr/RecentClips.svelte';
  import StreamTipCard from '../components/overview/StreamTipCard.svelte';
  import SuspendedGameBanner from '../components/session/SuspendedGameBanner.svelte';
  import { heroGame, pairedCopy, readyCopy } from '../components/overview/now-playing';
  import {
    api, ApiError, PERM, type App, type Client, type CoopSessions, type GuestInvites, type PowerStatus, type PrivacyCurtainStatus, type QuickSuspendStatus, type SessionGuestsStatus, type SessionStatus,
    type StreamSession,
  } from '../lib/api';
  import { shown as guestsShown } from '../lib/session-guests';
  import { isSuspended } from '../lib/quick-suspend';
  import { endedTitle, endedTone, endText, homeSessions, lastEnded, liveCoop } from '../lib/coop-view';
  import Banner from '../components/Banner.svelte';
  import { confirm, failed } from '../lib/feedback.svelte';
  import { ago, marked, poll } from '../lib/format';
  import { checkPowerStatus } from '../lib/power';
  import { link } from '../lib/router.svelte';
  import { fetchSessionStatus, refreshMetadata, session } from '../lib/session.svelte';

  let sessions = $state<StreamSession[] | null>(null);
  let playedHere = $state(false);
  let status = $state<SessionStatus | null>(null);
  /** Quick Suspend's state; null while unknown or when the host did not answer. */
  let quick = $state<QuickSuspendStatus | null>(null);
  /** Live physical monitor privacy curtain state; null while unknown or on older hosts. */
  let curtain = $state<PrivacyCurtainStatus | null>(null);
  let sessionsError = $state<string | null>(null);
  let statusError = $state<string | null>(null);
  let metadataError = $state<string | null>(null);
  let rechecking = $state(false);
  let detailsOpen = $state(false);
  let helpOpen = $state(false);
  let apps = $state<App[] | null>(null);
  let appsError = $state('');
  let access = $state<GameAccess | null>(null);
  let latestGames = 0;
  async function loadGames() {
    const id = ++latestGames;
    try {
      const next = (await api.apps.list()).apps;
      if (!mounted || id !== latestGames) return;
      apps = next;
      appsError = '';
    } catch (error) {
      if (!mounted || id !== latestGames) return;
      appsError = reason(error);
    }
  }
  /** uuid of the device being disconnected. */
  let disconnecting = $state<string | null>(null);
  /** Undefined before pairing, a client on success, null while pairing another. */
  let welcomed = $state<Client | null>();
  const canLaunch = $derived(welcomed?.enabled && (welcomed.perm & PERM.LAUNCH_APPS) !== 0);

  // Whether devices can wake this PC, once one is paired: read on arrival and on Recheck, never polled.
  let power = $state<PowerStatus | null>(null);
  /** Why wake-on-LAN could not be read; without it the wake check silently vanished. */
  let powerError = $state<string | null>(null);
  let powerAsked = false;
  let latestPower = 0;
  async function loadPower() {
    const id = ++latestPower;
    try {
      const next = checkPowerStatus(await api.power.status());
      if (!mounted || id !== latestPower) return;
      power = next;
      powerError = null;
    } catch (error) {
      if (!mounted || id !== latestPower) return;
      power = null;
      powerError = reason(error);
    }
  }

  // Live co-op games: one card each, with the paired devices to invite while one runs.
  let coop = $state<CoopSessions | null>(null);
  let coopAt = $state(0);
  let coopError = $state('');
  let coopClients = $state<Client[] | null>(null);
  let coopClientsError = $state('');
  const coopGames = $derived(homeSessions(coop));
  const coopEnded = $derived(lastEnded(coop));
  /** The ended session whose banner was dismissed. */
  let coopDismissed = $state<number | null>(null);
  let latestCoop = 0;
  async function refreshCoop() {
    const id = ++latestCoop;
    let next: CoopSessions;
    try {
      next = await api.coop.sessions();
      if (!mounted || id !== latestCoop) return;
      coop = next;
      coopAt = Date.now();
      coopError = '';
    } catch (error) {
      if (!mounted || id !== latestCoop) return;
      // A host without co-op answers nothing to show; a card already shown says it is stale.
      coopError = reason(error);
      return;
    }
    if (!liveCoop(next).length) return;
    try {
      // After the status's await, so marked here: the poll's own mark covers only its first request.
      const list = (await marked(() => api.clients.list())).clients;
      if (!mounted || id !== latestCoop) return;
      coopClients = list;
      coopClientsError = '';
    } catch (error) {
      if (!mounted || id !== latestCoop) return;
      coopClientsError = reason(error);
    }
  }

  const metadata = $derived(session.metadata);
  const streams = $derived((sessions ?? []).filter((item) => item.role === 'stream'));
  const others = $derived((sessions ?? []).filter((item) => item.role !== 'stream'));
  const live = $derived(streams.filter((item) => item.state === 'RUNNING').length);
  // Never present a failed poll as a PC with no active sessions.
  const active = $derived(sessionsError ? undefined : sessions?.filter((item) => item.state === 'RUNNING'));
  const unavailable = $derived(Boolean(sessionsError || statusError || metadataError));
  const paired = $derived((metadata?.paired_devices ?? 0) > 0);
  /** One summarized sentence per stale source, for the single banner below. */
  const staleParts = $derived.by<string[]>(() => {
    const parts: string[] = [];
    if (sessionsError) parts.push(sessions ? `showing the last known stream state (${sessionsError})` : `streams could not be loaded (${sessionsError})`);
    if (statusError) parts.push(`the running app could not be refreshed (${statusError})`);
    if (metadataError) parts.push(`this PC's details could not be refreshed (${metadataError})`);
    if (powerError && paired) parts.push(`wake-on-LAN status is unknown (${powerError})`);
    return parts;
  });
  const wakePower = $derived(paired ? power : null);
  // What needs a look, ranked: the hero leads with the first and its button fixes it.
  const found = $derived(metadata ? problems(metadata, wakePower, fixes.dismissed) : []);
  const top = $derived(found[0]);
  const lead = $derived(homeLead({
    unavailable,
    loaded: Boolean(sessions && status && metadata),
    live: live > 0,
    paired,
    probing: metadata?.encoder_status.state === 'checking',
    top,
  }));
  /** Nothing paired yet: pairing is the top of Home, and stays there with the new device's card once one pairs. */
  const firstRun = $derived(Boolean(metadata) && !unavailable && !live && !top?.blocking && (!paired || welcomed !== undefined));
  const pairBelow = $derived(!firstRun && !paired && metadata && !unavailable);
  // A fresh device list is needed only for idle guidance. Keep pairing on
  // PairPanel's own list and never add a client poll to a running session.
  const checkAccess = $derived(!firstRun && !status?.appRunning && !active?.length &&
    (lead === 'ready' || lead === 'problem') && metadata?.encoder_status.state !== 'checking');
  $effect(() => {
    access = null;
    if (!checkAccess || !metadata) return;
    let current = true;
    void marked(() => api.clients.list()).then(({ clients }) => {
      if (!current) return;
      access = gameAccess(clients);
    }).catch(() => {
      if (current) access = 'unknown';
    });
    return () => { current = false; };
  });
  const nextStep = $derived(checkAccess ? gameStep(access, apps) : null);
  const pairedStep = $derived(welcomed && canLaunch ? gameStep(gameAccess([welcomed]), apps) : null);
  const checking = $derived(lead === 'checking' || (lead === 'problem' && metadata?.encoder_status.state === 'checking') ||
    (checkAccess && (!access || (!nextStep && !apps && !appsError))));
  // Optional wake and audio setup must not hide where to start a playable stream.
  const limited = $derived(lead === 'problem' && metadata?.encoder_status.state === 'ready' &&
    found.every((item) => item.id === 'wake' || item.id === 'audio'));
  const heroProblem = $derived(!firstRun && !nextStep && !checking && !limited && (lead === 'blocked' || lead === 'problem') ? top : undefined);
  // Good to know, but not before a device is paired: until then Home has one thing to say.
  const noted = $derived(metadata && (paired || detailsOpen) ? notes(metadata, fixes.dismissed) : []);
  /** The checks list itself: for the problems the hero doesn't name, for what is good to know, or on request. */
  const showChecks = $derived(detailsOpen || found.length > (heroProblem ? 1 : 0) || noted.length > 0);
  // A stream of the desktop shows no last-played game as if it were playing.
  const game = $derived.by(() => {
    const current = paired ? heroGame(apps, status) : null;
    return lead === 'live' && current?.state === 'last' ? null : current;
  });
  const addresses = $derived(
    metadata ? (metadata.pc_addresses ?? []).filter((address) => address !== metadata.pc_address) : [],
  );

  const heading = $derived.by(() => {
    if (firstRun) {
      if (welcomed) return canLaunch && !pairedStep && apps && metadata?.encoder_status.state === 'ready' && !top
        ? 'Ready to play' : 'Device paired';
      return paired ? 'Pair another device' : 'Let’s connect your device';
    }
    if (lead === 'live') return 'Streaming';
    if (lead === 'unavailable') return metadataError ? 'Can’t reach this PC' : 'Session status unavailable';
    if (checking) return 'Checking this PC…';
    if (nextStep) return nextStep.heading;
    if (heroProblem) return heroProblem.headline;
    if (status?.appRunning) return status.paused ? 'Game paused' : 'Game running';
    if (active?.length) return 'Device connected';
    if (appsError) return 'Can’t load your games';
    if (limited && found.some((item) => item.id === 'audio')) return 'Ready without sound';
    return 'Ready to play';
  });
  const copy = $derived.by(() => {
    if (firstRun) {
      if (welcomed && !canLaunch) return 'This device can’t start games with its current permissions. Review its access in Devices.';
      if (welcomed && metadata?.encoder_status.state === 'checking') return 'Rubylight is still checking the video encoder.';
      if (pairedStep) return pairedStep.copy;
      if (welcomed && !apps) return appsError ? 'Check the Games library or retry below.' : 'Loading games…';
      return canLaunch && welcomed ? pairedCopy(welcomed.name, metadata?.host_name) : '';
    }
    if (lead === 'unavailable') return metadataError
      ? 'Check that Rubylight is running on this PC and try again.'
      : 'Rubylight couldn’t confirm what’s running. Retry to get the current session status.';
    if (checking) return checkAccess ? 'Checking games and device permissions…' : 'Checking streaming, displays and audio…';
    if (nextStep) return nextStep.copy;
    if (heroProblem) return heroProblem.help || heroProblem.text;
    if (game && game.state !== 'last') return game.state === 'paused'
      ? `Open Nightjar or Moonlight on a paired device to resume ${game.name}.`
      : `${game.name} is running on this PC.`;
    if (active?.length) return 'Check the connections below to see how this PC is in use.';
    if (appsError) return 'Check the Games library or retry below.';
    if (paired) return readyCopy(metadata?.host_name);
    return '';
  });
  const gameLabel = $derived(!game ? '' : game.state === 'paused' ? 'Paused' : game.state === 'running' ? 'Running' : 'Last played');
  /** A device streams: the live command stage is the top of Home, with every stream's row and Quit game in it. */
  const staged = $derived(lead === 'live' && streams.length > 0);
  // Art belongs to a headline about playing. One about this PC gets the ruby instead.
  const stageGame = $derived(unavailable || checking || nextStep || heroProblem ? null : game);
  const context = $derived.by(() => {
    if (unavailable || checking || !active || !status) return 'Game streaming';
    if (stageGame && stageGame.state !== 'last') return stageGame.state === 'paused' ? `${stageGame.name} is paused` : `${stageGame.name} is running`;
    if (active.length) return 'In use';
    const played = stageGame?.app?.['last-played'];
    return played ? `Idle · Last played ${stageGame.name} ${ago(played)}` : 'Idle';
  });
  const allowPair = $derived(!firstRun && !pairBelow && !unavailable && !checking &&
    nextStep?.href !== '/devices?pair=qr');
  const browseGames = $derived(allowPair && checkAccess && access === 'ready' && apps?.length);
  const pcState = $derived(unavailable ? 'Status unavailable' : !metadata ? 'Checking…' : 'Online');
  const workOverview = $derived(extractWorkstationOverview(metadata, status));
  const workUrl = $derived(
    !unavailable && workOverview && !workOverview.emergency && workOverview.phase !== 'blocked' &&
      (workOverview.readiness === 'ready' || workOverview.phase === 'active' || workOverview.phase === 'detached')
      ? workBrowserUrl(workOverview.port)
      : undefined,
  );
  const workAgent = $derived(
    workOverview?.agent &&
      (workOverview.agent.active || workOverview.agent.paused || workOverview.agent.awaiting_approval)
      ? workOverview.agent
      : null,
  );
  // Home shows Work once this PC has it set up. Before that its page is in the menu: whoever came for games
  // took the card for a step to do.
  const workCard = $derived.by(() => {
    if (!workOverview || macHost) return null;
    const href = workOverview.next_action?.href ?? '/workstations';
    if (workOverview.emergency) {
      return {
        href: '/workstations',
        mode: workOverview.emergency === 'disconnecting' ? 'Disconnecting' : 'Disconnected at PC',
        detail: 'New the second desktop connections need local approval until Rubylight restarts.',
        tone: 'warn' as const,
      };
    }
    if (workOverview.phase === 'active' || workOverview.phase === 'detached' || workOverview.phase === 'blocked') {
      const mode =
        workOverview.phase === 'active'
          ? 'Active session'
          : workOverview.phase === 'detached'
            ? 'Session running'
            : 'Session blocked';
      const parts: string[] = [];
      if (workOverview.controller) parts.push(`In control: ${workOverview.controller}`);
      else if (workOverview.phase === 'detached') parts.push('Nobody connected, apps keep running');
      if (workOverview.viewer_count > 0) {
        const viewerLabel =
          workOverview.viewers.length > 0 && workOverview.viewers.length <= 2
            ? `${workOverview.viewer_count === 1 ? 'Viewer' : 'Viewers'}: ${workOverview.viewers.join(', ')}`
            : `${workOverview.viewer_count} ${workOverview.viewer_count === 1 ? 'viewer' : 'viewers'}`;
        parts.push(viewerLabel);
      }
      if (!parts.length && workOverview.next_action?.label) parts.push(workOverview.next_action.label);
      return {
        href,
        mode,
        detail: parts.join(' · ') || 'Manage the active second desktop session and viewers.',
        tone: (workOverview.phase === 'blocked' ? 'danger' : workOverview.phase === 'active' ? 'ok' : 'warn') as 'ok' | 'warn' | 'danger',
      };
    }
    if (workOverview.readiness === 'ready') {
      return {
        href,
        mode: 'Ready',
        detail: workOverview.next_action?.label
          ? `${workOverview.next_action.label}${workOverview.next_action.detail ? ` — ${workOverview.next_action.detail}` : ''}`
          : linuxHost ? 'Review device access for a private desktop.' : 'Separate Windows desktop is ready. Review device access and resource profiles.',
        tone: 'ok' as const,
      };
    }
    if (workOverview.readiness === 'needs_repair') {
      return {
        href,
        mode: 'Repair needed',
        detail: workOverview.next_action?.label || 'Review the changes the second desktop can restore.',
        tone: 'warn' as const,
      };
    }
    if (workOverview.readiness === 'needs_setup') {
      return {
        href,
        mode: 'Setup needed',
        detail: workOverview.next_action?.label || 'Finish guided checks and device permissions.',
        tone: 'warn' as const,
      };
    }
    if (workOverview.readiness === 'blocked') {
      return {
        href,
        mode: 'Blocked',
        detail: workOverview.next_action?.label || 'Review blocked readiness checks for this PC.',
        tone: 'danger' as const,
      };
    }
    return {
      href,
      mode: 'Unavailable',
      detail: workOverview.next_action?.label || (linuxHost ? 'Review device access for a private desktop.' : 'Review readiness checks and device access for a separate Windows desktop.'),
      tone: 'accent' as const,
    };
  });
  // A session in use matters more than the shelf; otherwise the games come first.
  const workMatters = $derived(Boolean(workAgent || workOverview && ['active', 'detached', 'blocked'].includes(workOverview.phase ?? '')));
  /** Where Workstations stands. It never moves away from under a pointer or the focus: it waits until both have left. */
  let workFirst = $state(false);
  let workElement = $state<HTMLElement>();
  function placeWork() {
    if (workFirst !== workMatters && !workElement?.matches(':hover, :focus-within')) workFirst = workMatters;
  }
  $effect(() => {
    void workMatters;
    untrack(placeWork);
  });
  // Keep the last or running game reachable by name even outside the first six.
  const shelf = $derived.by(() => {
    if (!apps) return [];
    const recent = !staged && game?.app;
    return recent ? [recent, ...apps.filter((app) => app !== recent).slice(0, 5)] : apps.slice(0, 6);
  });

  // Newest wins: a poll still in flight must not overwrite the refresh that follows a disconnect.
  let latestSessions = 0;
  async function refreshSessions() {
    const id = ++latestSessions;
    const [list, current, paused, curtainReply] = await Promise.allSettled([
      api.sessions.streams(),
      fetchSessionStatus(),
      api.sessions.suspendStatus(),
      api.privacyCurtain.status(),
    ]);
    if (id !== latestSessions) return;
    quick = paused.status === 'fulfilled' ? paused.value : null;
    curtain = curtainReply.status === 'fulfilled' ? curtainReply.value : null;
    if (list.status === 'fulfilled') {
      sessions = list.value.sessions ?? [];
      if (live) { welcomed = undefined; playedHere = true; }
      sessionsError = null;
    } else {
      sessionsError = reason(list.reason);
    }
    if (current.status === 'fulfilled') {
      status = current.value;
      statusError = null;
    } else {
      statusError = reason(current.reason);
    }
  }

  let mounted = false;
  let stopMetadata: (() => void) | null = null;
  const metadataNeedsPoll = () =>
    Boolean(metadataError) || !session.metadata || session.metadata.encoder_status.state === 'checking';

  function stopMetadataPoll() {
    stopMetadata?.();
    stopMetadata = null;
  }

  function startMetadataPoll() {
    if (!mounted || stopMetadata) return;
    let stop: (() => void) | null = null;
    let cancelImmediately = false;
    stop = poll(async () => {
      await loadMetadata();
      if (!metadataNeedsPoll()) {
        if (stop) {
          stop();
          if (stopMetadata === stop) stopMetadata = null;
        } else {
          cancelImmediately = true;
        }
      }
    }, 30_000);
    if (cancelImmediately) {
      stop();
    } else {
      stopMetadata = stop;
    }
  }

  function syncMetadataPoll() {
    if (!mounted) return;
    if (metadataNeedsPoll()) startMetadataPoll();
    else stopMetadataPoll();
  }

  async function loadMetadata() {
    try {
      await refreshMetadata();
      metadataError = null;
    } catch (failure) {
      metadataError = reason(failure);
    }
  }

  async function recheck() {
    rechecking = true;
    await Promise.all([loadMetadata(), paired ? loadPower() : undefined, unavailable ? refreshSessions() : undefined]);
    syncMetadataPoll();
    rechecking = false;
  }

  /** A fix finished: a wake fix brings the new wake status; a settings fix refreshed the details itself. */
  function fixed(next: PowerStatus | null) {
    if (next) power = next;
  }

  async function disconnect(target: StreamSession) {
    const name = target.device_name || 'this device';
    const ok = await confirm({
      title: `Leave on ${name}?`,
      message: 'Every connection from this device ends. The running app stays open, and the device can connect again.',
      confirm: 'Leave',
    });
    if (!ok) return;
    disconnecting = target.uuid;
    try {
      await api.clients.disconnect(target.uuid);
      await refreshSessions();
    } catch (failure) {
      failed(`Could not leave on ${name}.`, failure);
    } finally {
      disconnecting = null;
    }
  }

  // Guests from paired devices in the running game, and devices waiting to join it.
  let deviceGuests = $state<SessionGuestsStatus | null>(null);
  // Invites to play over the internet: the links waiting and the devices paired from one.
  let invites = $state<GuestInvites | null>(null);
  let latestGuests = 0;
  let latestInvites = 0;
  function syncDeviceGuests(next: SessionGuestsStatus | null) {
    latestGuests++;
    deviceGuests = next;
    session.guestStatus = next;
  }
  function syncInvites(next: GuestInvites | null) {
    latestInvites++;
    invites = next;
  }
  async function refreshDeviceGuests() {
    const guestId = ++latestGuests;
    try {
      const next = await api.sessionGuests.status();
      if (mounted && guestId === latestGuests) syncDeviceGuests(next);
    } catch {
      // A host without guests answers nothing to show.
      if (mounted && guestId === latestGuests) syncDeviceGuests(null);
    }
    if (!mounted) return;
    const inviteId = ++latestInvites;
    try {
      // Asked after the status's await, past the poll's own mark: unmarked, it would count as someone using the
      // console every two seconds and keep the PC from sleeping while this page is open.
      const nextInvites = await marked(() => api.sessionGuests.invites());
      if (mounted && inviteId === latestInvites) invites = nextInvites;
    } catch (error) {
      // A missed answer keeps the last one: taking the card away would lose a link it shows only once. A refusal
      // (this account may no longer invite, or the host has no invites) has nothing to show.
      if (mounted && inviteId === latestInvites && error instanceof ApiError && error.status >= 400 && error.status < 500) {
        invites = null;
      }
    }
  }

  // Back from "Cannot connect": the details load again instead of keeping the outage's error until the next poll.
  let wasReconnecting = false;
  $effect(() => {
    const reconnecting = session.reconnecting;
    if (wasReconnecting && !reconnecting) void loadMetadata().then(syncMetadataPoll);
    wasReconnecting = reconnecting;
  });

  $effect(() => {
    if (!paired || powerAsked) return;
    powerAsked = true;
    void loadPower();
  });

  onMount(() => {
    mounted = true;
    void loadGames();
    const stopSessions = poll(refreshSessions, 2000);
    // Only poll /api/metadata while encoder probing is pending; once finished, stop polling
    // so Home does not trigger periodic DXGI/WASAPI/VDD enumeration during gaming.
    if (metadataNeedsPoll() || !(session.live?.streams ?? 0)) startMetadataPoll();
    const stopCoop = posixHost ? undefined : poll(refreshCoop, 3000);
    const stopGuests = poll(refreshDeviceGuests, 2000);
    const onVisibility = () => {
      if (document.visibilityState === 'visible' && !live && !stopMetadata) {
        void marked(loadMetadata).then(syncMetadataPoll);
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      mounted = false;
      document.removeEventListener('visibilitychange', onVisibility);
      stopSessions();
      stopMetadataPoll();
      stopCoop?.();
      stopGuests?.();
    };
  });
</script>

<h1 class="visually-hidden">Home</h1>

{#if session.pending.length && !firstRun && !pairBelow}
  <PairingBanner requests={session.pending} />
{/if}

{#snippet connectionHelp()}
  <Button variant="ghost" icon="help" expanded={helpOpen} controls={helpOpen ? 'connection-help' : undefined}
    onclick={() => (helpOpen = !helpOpen)}>Connection help</Button>
{/snippet}

<section class="summary" aria-label="PC status">
  <header>
    <div class="identity">
      <p class="machine"><bdi>{metadata?.host_name || 'This PC'}</bdi></p>
      <div class="state">
        <span class="online"><span class="dot" class:ok={metadata && !unavailable} class:warn={unavailable}></span><span id="pc-state">{pcState}</span></span>
        <button class="details-link" class:open={detailsOpen} onclick={() => (detailsOpen = !detailsOpen)}
          aria-label={detailsOpen ? 'Hide PC details' : 'PC details'} aria-expanded={detailsOpen}
          aria-controls={detailsOpen ? 'pc-details checks' : undefined} aria-describedby="pc-state">
          {detailsOpen ? 'Hide PC details' : 'PC details'}<Icon name="chevron" size={14} />
        </button>
      </div>
    </div>
    {#if allowPair}<Button icon="link" href="/devices?pair=qr">Pair a device</Button>{/if}
  </header>
  {#if detailsOpen}
    <div id="pc-details" class="details">
      {#if metadata}
        <Panel title="This PC">
          <dl class="facts">
            <dt class="host-address">Address</dt>
            <dd class="host-address"><HostAddress address={metadata.pc_address} /></dd>
            {#each addresses as address (address)}
              <dt class="host-address">Other address</dt>
              <dd class="host-address"><HostAddress {address} /></dd>
            {/each}
            <dt class="host-version">Version</dt><dd class="host-version">{metadata.version}</dd>
          </dl>
        </Panel>
      {/if}
      {@render checks()}
    </div>
  {/if}
  {#if firstRun}
    <div class="pair">
      <PairPanel bare onpaired={(client) => (welcomed = client)}>
        {#snippet intro()}
          <div class="lead">
            <h2>{heading}</h2>
            {#if copy}<p role="status">{copy}</p>{/if}
          </div>
        {/snippet}
      </PairPanel>
      <div class="actions">
        {#if welcomed && !canLaunch}<Button href="/devices?view=paired">Review devices</Button>{/if}
        {#if pairedStep && pairedStep.href !== '/devices?pair=qr'}<Button href={pairedStep.href}>{pairedStep.action}</Button>{/if}
        {@render connectionHelp()}
      </div>
    </div>
  {:else if !staged}
    <ArtStage game={stageGame} dim={unavailable || Boolean(heroProblem?.blocking)}>
      <p class="context">{context}</p>
      <div class="lead">
        <h2>{heading}</h2>
        <p role="status">{copy}</p>
        <!-- The checks below leave this problem out, so the PC's own words stand here. -->
        {#if heroProblem?.detail && heroProblem.detail !== copy}<p class="reason">{heroProblem.detail}</p>{/if}
      </div>
      <div class="actions">
        {#if unavailable || nextStep && access === 'unknown'}
          <Button variant="primary" icon="refresh" busy={rechecking} onclick={recheck}>Retry</Button>
        {/if}
        {#if nextStep}
          <Button variant={access === 'unknown' ? 'secondary' : 'primary'} href={nextStep.href}>{nextStep.action}</Button>
        {:else if heroProblem?.fix}
          <ReviewFix check={heroProblem} primary onfixed={fixed} onrecheck={recheck} />
        {:else if heroProblem?.href}
          <Button variant="primary" href={checkLink(heroProblem)}>{heroProblem.settings}</Button>
        {:else if heroProblem?.warning}
          <Button href="/help" variant="primary">Get help</Button>
          <Button variant="ghost" busy={fixes.running === heroProblem.id} disabled={Boolean(fixes.running)}
            onclick={() => heroProblem && dismissWarning(heroProblem, recheck)}>Dismiss</Button>
        {:else if browseGames}
          <Button icon="gamepad" variant="primary" href="/library">Browse games</Button>
        {/if}
        {#if heroProblem && !showChecks}
          <Button variant="ghost" icon="refresh" busy={rechecking} onclick={recheck}>Recheck</Button>
        {/if}
        {#if !checking}{@render connectionHelp()}{/if}
      </div>
    </ArtStage>
  {/if}
  {#if helpOpen && !staged}
    <div class="details" id="connection-help">
      <Panel title="Connect from your device"><ConnectHelp metadata={metadataError ? null : metadata} /></Panel>
    </div>
  {/if}
</section>

{#snippet checks()}
  <div id="checks" class="anchor">
    <HostReadiness {metadata} power={wakePower} error={metadataError} checking={rechecking} onrecheck={recheck}
      compact={!detailsOpen} {noted}
      onfixed={fixed} skip={detailsOpen ? undefined : heroProblem?.id} />
  </div>
{/snippet}

{#if staged}
  <LiveCommandStage label="Live stream" {streams} {game} {status} stale={Boolean(sessionsError)} browserReady={Boolean(metadata?.webrtc?.running && !unavailable)} {quick} {curtain} {disconnecting} ondisconnect={disconnect} onchange={refreshSessions} />
{/if}
{#if quick && isSuspended(quick)}<SuspendedGameBanner {quick} onchange={refreshSessions} />{/if}
{#if sessions && !sessionsError && !streams.length && !firstRun}
  <RecentClips {apps} justFinished={playedHere} />
  <StreamTipCard />
{/if}
{#if staleParts.length}
  <div class="notice danger" role="alert">
    <FailureText title="Some of this page is out of date." detail={staleParts.join('\n')} />
    {#if staged}<Button size="sm" busy={rechecking} onclick={recheck}>Retry</Button>{/if}
  </div>
{/if}

{#if showChecks && !detailsOpen && !unavailable}{@render checks()}{/if}
{#if pairBelow}<PairPanel />{/if}
{#if streams.length && !staged}
  <Panel title="Connected streams" flush>
    {#each streams as stream}<StreamCard {stream} busy={disconnecting === stream.uuid} ondisconnect={disconnect} />{/each}
  </Panel>
{/if}
{#if others.length}<ConnectionList sessions={others} busy={disconnecting} ondisconnect={disconnect} />{/if}
{#if status?.appRunning && !staged}<RunningApp {status} {quick} error={statusError} onchange={refreshSessions} />{/if}

{#if coopError && coopGames.length}
  <div class="notice danger" role="alert">
    <FailureText title="Showing the last known co-op state." detail={coopError} />
    <Button size="sm" onclick={refreshCoop}>Retry</Button>
  </div>
{/if}
{#if coopEnded?.end && coopEnded.id !== coopDismissed}
  <Banner tone={endedTone(coopEnded.end)} title={endedTitle(coopEnded)} live ondismiss={() => (coopDismissed = coopEnded.id)}>
    {endText(coopEnded.end, coopEnded.started_on_pc)}
  </Banner>
{/if}
{#each coopGames as coopGame (coopGame.id)}
  <CoopCard session={coopGame} clients={coopClients} clientsError={coopClientsError} at={coopAt} onchange={refreshCoop} />
{/each}
{#if deviceGuests && guestsShown(deviceGuests)}
  <GuestsCard status={deviceGuests} onchange={syncDeviceGuests} />
{/if}

<!-- Opening Workstations checks the host. Home reads only additive summary fields from metadata/status. -->
{#snippet workstations(card: NonNullable<typeof workCard>)}
  <nav class="work" aria-label="Work" bind:this={workElement} onpointerleave={placeWork} onfocusout={() => setTimeout(placeWork)}>
    <a class="work-link" href={card.href} use:link>
      <span class="work-icon"><Icon name="monitor" size={22} /></span>
      <span class="work-copy">
        <strong>Second desktop</strong>
        <span>{card.detail}</span>
      </span>
      <span class="mode {card.tone}">{card.mode}</span>
      <Icon name="chevron" size={17} />
    </a>
    {#if workUrl || workAgent}
      <div class="work-actions">
        {#if workAgent}
          <span class="agent-pill" class:paused={workAgent.paused || workAgent.awaiting_approval} role="status">
            {workAgent.awaiting_approval ? 'AI Agent Awaiting Approval' : workAgent.paused ? 'AI Agent Paused' : 'AI Agent Active'}
          </span>
          <Button size="sm" href={workAgent.awaiting_approval ? '/settings/assistant' : '/workstations'}>{workAgent.awaiting_approval ? 'Approve / Deny' : 'Pause / Take over'}</Button>
        {/if}
        {#if workUrl}
          <!-- Work is a page of its own, outside the console's router. -->
          <a class="open-work" href={workUrl}><Icon name="external" size={16} /> Open Second desktop</a>
        {/if}
      </div>
    {/if}
  </nav>
{/snippet}

{#if workFirst && workCard}{@render workstations(workCard)}{/if}

<section class="games" aria-label="Games">
  <div class="games-heading">
    <h2>Games</h2>
    <a class="section-link" href="/library" use:link>Open library <Icon name="chevron" size={15} /></a>
  </div>
  {#if appsError}
    <div class="notice danger games-error" role="alert"><FailureText title="Could not load games." detail={appsError} /><Button size="sm" onclick={loadGames}>Retry</Button></div>
  {:else if !apps}
    <p class="empty muted">Loading games…</p>
  {:else if !apps.length}
    <p class="empty">Games from Steam and your other launchers appear here automatically.</p>
  {:else}
    <div class="shelf">
      {#each shelf as app (app.uuid ?? app.name)}
        {@const source = launcherOf(app)}
        {@const plays = game?.app === app && game.state === 'running'}
        <a class="game" class:plays href={app.uuid ? `/library/${encodeURIComponent(app.uuid)}` : '/library'} use:link>
          <span class="thumbnail"><AppCover name={app.name} uuid={app.uuid} path={coverPath(app)} style={coverStyle(app)} /></span>
          <strong>{app.name}</strong>
          {#if app['not-installed']}
            <small>Not installed</small>
          {:else if plays}
            <StatusPill status="streaming" label={gameLabel} wrap />
          {:else if game?.app === app}
            <small>{gameLabel}</small>
          {:else if source}
            <small>{LAUNCHER_NAMES[source]}</small>
          {/if}
        </a>
      {/each}
    </div>
  {/if}
</section>
{#if invites && paired}
  <InviteCard {invites} onchange={syncInvites} />
{/if}
{#if !workFirst && workCard}{@render workstations(workCard)}{/if}

<style>
  .anchor {
    display: grid;
    gap: inherit;
    scroll-margin-top: var(--space-4);
  }
  .summary {
    display: grid;
    /* The page's own gap: the stage below sits as far from the header as the hero in here. */
    gap: inherit;
    min-width: 0;
  }
  /* PageHeader's shape: the button on the name's line, the state and PC details under them.
     A name too long for that keeps its line and the button goes below, so no name breaks mid-word. */
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0 var(--space-4);
  }
  .identity { display: contents; }
  .machine {
    display: grid;
    align-content: center;
    min-width: 0;
    min-height: var(--control-height);
    overflow-wrap: break-word;
    font-family: var(--font-display);
    font-size: var(--text-2xl);
    font-weight: var(--weight-bold);
    letter-spacing: var(--tracking-display);
    line-height: var(--leading-tight);
  }
  .state {
    order: 1;
    flex: 1 0 100%;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    column-gap: var(--space-5);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .state > * {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--control-height);
  }
  .online { color: var(--ink); font-weight: var(--weight-medium); }
  .details-link {
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    cursor: pointer;
  }
  .details-link:hover { color: var(--ink); }
  .details-link :global(svg) { transform: rotate(90deg); transition: transform var(--duration-base) var(--ease-standard); }
  .details-link.open :global(svg) { transform: rotate(-90deg); }
  .dot {
    flex: none;
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--muted);
  }
  .dot.ok { background: var(--ok); }
  .dot.warn { background: var(--warn); }
  .details { animation: console-enter var(--duration-base) var(--ease-enter); display: grid; gap: var(--space-5); }
  .facts { align-items: center; }
  .context { color: var(--ink-2); font-weight: var(--weight-medium); }
  .lead { display: grid; gap: var(--space-3); }
  .lead h2 {
    font-size: clamp(var(--text-2xl), 5cqw, var(--text-hero));
    letter-spacing: var(--tracking-display);
    text-wrap: balance;
  }
  .lead p {
    max-width: 46ch;
    color: var(--ink-2);
    font-size: var(--text-md);
    text-wrap: pretty;
  }
  .lead .reason {
    max-width: 62ch;
    color: var(--muted);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
    margin-block-start: var(--space-3);
  }
  .pair {
    display: grid;
    gap: var(--space-4);
    min-width: 0;
    padding: var(--space-6) var(--space-7);
    border-radius: var(--radius-xl);
    background: var(--panel);
    box-shadow: var(--edge), var(--shadow);
  }
  .pair h2 { font-size: var(--text-2xl); }
  @media (max-width: 860px) {
    .pair { padding: var(--space-5) var(--space-4); }
  }
  .pair .actions { margin: 0; }
  /* A quiet button lines its words up with the text above. */
  .pair .actions > :global(.button.ghost:first-child) { margin-inline-start: calc(-1 * var(--space-4)); }
  .games { display: grid; gap: var(--space-3); min-width: 0; }
  .games-heading {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0 var(--space-5);
  }
  .shelf {
    display: grid;
    grid-template-columns: repeat(6, minmax(0, 1fr));
    gap: var(--space-5) var(--space-4);
  }
  .game {
    display: grid;
    /* The cover is as wide as its column, whatever stands under it. */
    grid-template-columns: minmax(0, 1fr);
    /* A note stays under its own name when a neighbour's wraps. */
    grid-template-rows: auto auto 1fr;
    gap: 2px;
    min-width: 0;
    border-radius: var(--radius);
    text-decoration: none;
  }
  .thumbnail {
    margin-block-end: var(--space-2);
    border-radius: var(--radius);
    transition: translate var(--duration-settle) var(--ease-settle), box-shadow var(--duration-base) var(--ease-standard);
  }
  @media (prefers-reduced-motion: no-preference) {
    .game:hover .thumbnail { translate: 0 -3px; }
  }
  .game:hover .thumbnail { box-shadow: var(--shadow-raised); }
  .game.plays .thumbnail { box-shadow: var(--ring-live); }
  .game strong {
    overflow-wrap: anywhere;
    hyphens: auto;
    font-weight: var(--weight-semibold);
    line-height: var(--leading-snug);
  }
  small { color: var(--muted); font-size: var(--text-xs); }
  .games-error { align-items: center; justify-content: space-between; flex-wrap: wrap; }
  .empty { color: var(--ink-2); }
  .work {
    overflow: hidden;
    border-radius: var(--radius-lg);
    background: var(--panel);
    box-shadow: var(--edge), var(--shadow);
  }
  .work-link {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto auto;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-4) var(--inset);
    text-decoration: none;
  }
  .work-link:hover { background: var(--sunken); }
  .work-link:focus-visible { outline-offset: calc(var(--focus-width) * -1); border-radius: var(--radius-lg); }
  .work-icon { display: grid; color: var(--ink-2); }
  .work-link > :global(svg) { color: var(--muted); }
  .work-copy { display: grid; color: var(--muted); }
  .work-copy strong { color: var(--ink); font-weight: var(--weight-semibold); }
  .mode { color: var(--ink-2); font-size: var(--text-xs); font-weight: var(--weight-semibold); }
  .mode.ok { color: var(--ok); }
  .mode.warn { color: var(--warn); }
  .mode.danger { color: var(--danger); }
  .work-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
    padding: 0 var(--inset) var(--space-4);
  }
  .agent-pill {
    display: inline-flex;
    align-items: center;
    padding: 2px var(--space-3);
    border: 1px solid var(--agent-active-rim);
    border-radius: var(--radius-pill);
    background: var(--agent-active-fill);
    color: var(--agent-active-ink);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
  }
  .agent-pill.paused {
    border-color: var(--agent-paused-rim);
    background: var(--agent-paused-fill);
    color: var(--agent-paused-ink);
  }
  .open-work {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--control-height);
    padding: 0 calc(var(--space-3) + 2px);
    border-radius: var(--radius);
    background: var(--control);
    font-weight: var(--weight-semibold);
    text-decoration: none;
  }
  .open-work:hover { background: var(--control-hover); }
  /* Beside the rail on a small window: five covers a name still fits under. */
  @media (min-width: 861px) and (max-width: 1100px) {
    .shelf { grid-template-columns: repeat(5, minmax(0, 1fr)); }
    .game:nth-child(6) { display: none; }
  }
  @media (max-width: 860px) {
    .shelf { grid-template-columns: repeat(3, minmax(0, 1fr)); gap: var(--space-4) var(--space-3); }
    .state { column-gap: var(--space-4); }
  }
  /* The smallest phones: two covers, so a long word under one stays whole. */
  @media (max-width: 340px) {
    .shelf { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  }
  @media (max-width: 520px) {
    /* A name on two lines still stands clear of the button under it. */
    .machine { padding-block: var(--space-1-5); font-size: var(--text-xl); }
    .state { justify-content: space-between; column-gap: var(--space-2); font-size: var(--text-xs); }
    .state > * { gap: var(--space-1-5); }
    .lead p { font-size: var(--text); }
    .work-link { grid-template-columns: auto minmax(0, 1fr) auto; gap: var(--space-3); }
    .work-icon { align-self: start; }
    .work-link .mode { grid-column: 2; grid-row: 2; }
    .work-link > :global(svg) { grid-column: 3; grid-row: 1 / span 2; }
  }
</style>
