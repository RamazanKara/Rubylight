<script lang="ts">
  import FailureText from '../FailureText.svelte';
  import { linuxHost } from '../../lib/platform';
  import { api, type App } from '../../lib/api';
  import { WORKSTATION_GAME_LIMITS } from '../../lib/background-start';
  import { errorMessage } from '../../lib/errors';
  import { textWidth } from '../../lib/format';
  import Badge from '../Badge.svelte';
  import { keepRowFocus } from '../../lib/design/focus';
  import Banner from '../Banner.svelte';
  import Button from '../Button.svelte';
  import Choices from '../Choices.svelte';
  import Dialog from '../Dialog.svelte';
  import Icon from '../Icon.svelte';
  import PathPicker from '../PathPicker.svelte';
  import Select from '../Select.svelte';
  import Switch from '../settings/Switch.svelte';
  import Toggle from '../Toggle.svelte';
  import StoreApps from './StoreApps.svelte';
  import WorkCheck from './WorkCheck.svelte';
  import {
    MATCH_DEVICE,
    WORK_HEIGHTS,
    WORK_RATES,
    putBackNote,
    workPicture,
    DEFAULT_HOST_PORT_RESERVATIONS,
    DEFAULT_WORKSTATION_CAPABILITIES,
    DEFAULT_WORK_PORT,
    MAX_WORKSTATION_APPLICATIONS,
    MAX_WORKSTATION_SHARED_FOLDERS,
    STORE_APP_REASONS,
    allocateProvisioningId,
    cloneProvisioning,
    executableKey,
    extractLibraryExecutable,
    formatHostPortConflict,
    formatReservedPortsHint,
    inferExeDisplayName,
    inferFolderDisplayName,
    isHostReservedPort,
    isLaterCheck,
    observeProvisioningIds,
    orderChecks,
    parseServerSetupErrors,
    parseStrictPort,
    provisioningEqual,
    storePackage,
    summarizeChecks,
    toAsciiLowerCase,
    validateProvisioning,
    validateWorkPath,
    type HostPortReservations,
    type StoreAppReason,
    type WorkstationApprovedApp,
    type WorkstationCapabilities,
    type WorkstationCheck,
    type WindowsSwitch,
    type WorkstationObstacle,
    type WorkstationProvisioning,
    type WorkstationRepairAction,
    type WorkstationSetupState,
    type WorkstationStatus,
    type WorkstationSharedFolder,
  } from '../../lib/workstations';

  let {
    saved,
    draft = $bindable(),
    checks,
    capabilities = DEFAULT_WORKSTATION_CAPABILITIES,
    provisionable,
    portReservations = DEFAULT_HOST_PORT_RESERVATIONS,
    setupState,
    setupMessage,
    leftOut = {},
    repair = null,
    obstacles,
    changedInWindows = [],
    activeSessionRunning = false,
    endingSession = false,
    open = $bindable(true),
    composerDirty = $bindable(false),
    portDirty = $bindable(false),
    resetSignal = 0,
    saving = false,
    repairing = false,
    disabled = false,
    stale = false,
    serverError = '',
    onrepair,
    onendsession,
    onsave,
    onreset,
  }: {
    saved: WorkstationProvisioning;
    draft: WorkstationProvisioning;
    checks: WorkstationCheck[];
    capabilities?: WorkstationCapabilities;
    provisionable?: WorkstationStatus['provisionable'];
    portReservations?: HostPortReservations;
    setupState?: WorkstationSetupState;
    setupMessage?: string;
    leftOut?: Record<number, StoreAppReason>;
    repair?: WorkstationRepairAction | null;
    /** The list above this setup, whose buttons are not repeated here. */
    obstacles?: WorkstationObstacle[];
    /** What Rubylight changed in Windows, and puts back when Work is turned off. */
    changedInWindows?: WindowsSwitch[];
    activeSessionRunning?: boolean;
    endingSession?: boolean;
    open?: boolean;
    composerDirty?: boolean;
    portDirty?: boolean;
    resetSignal?: number;
    saving?: boolean;
    repairing?: boolean;
    disabled?: boolean;
    stale?: boolean;
    serverError?: string;
    onrepair?: (action: WorkstationRepairAction) => void;
    onendsession?: () => Promise<void> | void;
    onsave: (next: WorkstationProvisioning, options?: { basedOnSaved?: boolean }) => Promise<void> | void;
    onreset: () => void;
  } = $props();

  const uid = $props.id();
  const executableLabel = linuxHost ? 'Executable path' : 'Executable path (.exe)';
  const executableExample = linuxHost ? '/usr/bin/xclock' : 'C:\\Program Files\\App\\app.exe';
  const desktopSupported = $derived(provisionable?.desktop_presentation ?? capabilities.desktop_presentation);
  const playbackSupported = $derived(!linuxHost || provisionable?.playback === true);
  const microphoneSupported = $derived(provisionable?.microphone ?? capabilities.microphone);

  let newAppName = $state('');
  let newAppPath = $state('');
  let newAppError = $state('');

  let newFolderName = $state('');
  let newFolderPath = $state('');
  let newFolderReadOnly = $state(true);
  let newFolderError = $state('');

  let portText = $state('');
  let syncedPortValue = $state<number | null>(null);
  let lastResetSignal = 0;

  let storeOpen = $state(false);
  /** Entries whose path somebody types or browses for: their field stays a field. */
  let typedPaths = $state<Record<number, boolean>>({});
  let libraryOpen = $state(false);
  let libraryLoading = $state(false);
  let libraryError = $state('');
  let libraryApps = $state<App[] | null>(null);

  let turnOffDialogOpen = $state(false);

  function clearComposers() {
    newAppName = '';
    newAppPath = '';
    newAppError = '';
    newFolderName = '';
    newFolderPath = '';
    newFolderReadOnly = true;
    newFolderError = '';
  }

  // H12: Observe all seen app/folder IDs into the module-level high-water map so
  // remounting SetupPanel never reuses removed IDs.
  $effect(() => {
    observeProvisioningIds('applications', [...saved.applications, ...draft.applications]);
    observeProvisioningIds('shared_folders', [...saved.shared_folders, ...draft.shared_folders]);
  });

  $effect(() => {
    if (draft.port !== syncedPortValue) {
      syncedPortValue = draft.port;
      portText = String(draft.port);
    }
  });

  $effect(() => {
    if (resetSignal !== lastResetSignal) {
      lastResetSignal = resetSignal;
      clearComposers();
      syncedPortValue = draft.port;
      portText = String(draft.port);
    }
  });

  const hasUnsafeIds = $derived(
    saved.has_unsafe_ids === true ||
      draft.has_unsafe_ids === true ||
      draft.applications.some((app) => Boolean(app.unsafe_id)) ||
      draft.shared_folders.some((folder) => Boolean(folder.unsafe_id)),
  );
  const hasComposerDraft = $derived(
    Boolean(newAppName.trim() || newAppPath.trim() || newFolderName.trim() || newFolderPath.trim()),
  );
  // M3: Any divergence of raw portText from saved.port (including invalid strings like "abc" or "99999")
  // marks the form dirty AND propagates to Workstations.svelte's navigation/beforeunload guard.
  const portTextDirty = $derived(syncedPortValue !== null && portText.trim() !== String(saved.port));
  $effect(() => {
    composerDirty = hasComposerDraft;
  });
  $effect(() => {
    portDirty = portTextDirty;
  });

  const locked = $derived(saving || disabled || stale || hasUnsafeIds);
  const dirty = $derived(!provisioningEqual(saved, draft) || portTextDirty);
  const hasAnyEdits = $derived(dirty || hasComposerDraft);
  const checkSummary = $derived(summarizeChecks(checks));
  const orderedChecks = $derived(orderChecks(checks, { setupState, capabilities }));
  /** The checks that can have passed by now. The others wait for a start and hold up nothing here. */
  const dueChecks = $derived(checks.filter((check) => !isLaterCheck(check, { setupState, capabilities })).length);

  const effectivePortText = $derived(syncedPortValue === null ? String(draft.port) : portText);
  const enableValidation = $derived(
    validateProvisioning(draft, {
      desktopPresentationVerified: desktopSupported,
      microphoneSupported,
      portReservations,
      portText: effectivePortText,
      targetEnabled: true,
    }),
  );
  const draftValidation = $derived(
    validateProvisioning(draft, {
      desktopPresentationVerified: desktopSupported,
      microphoneSupported,
      portReservations,
      portText: effectivePortText,
      targetEnabled: false,
    }),
  );
  const serverFieldErrors = $derived(serverError ? parseServerSetupErrors(serverError, draft) : {});

  const portError = $derived(
    (saved.enabled || draft.enabled || portTextDirty ? enableValidation.port : draftValidation.port) ??
      serverFieldErrors.port ??
      '',
  );
  const microphoneError = $derived(enableValidation.microphone ?? '');
  const policySizeError = $derived(enableValidation.policySize ?? '');
  const unsafeIdsError = $derived(enableValidation.unsafeIds ?? '');
  const presentationError = $derived(enableValidation.presentation ?? serverFieldErrors.presentation ?? '');
  const applicationsBanner = $derived(
    (saved.enabled || dirty ? enableValidation.applicationsBanner : undefined) ??
      serverFieldErrors.applicationsBanner ??
      '',
  );
  const sharedFoldersBanner = $derived(
    enableValidation.sharedFoldersBanner ?? serverFieldErrors.sharedFoldersBanner ?? '',
  );

  const canRetryBlockedVerification = $derived(
    saved.enabled && !dirty && setupState === 'blocked',
  );
  const canEnableOrSave = $derived(
    !locked &&
      (playbackSupported || !draft.playback) &&
      enableValidation.valid &&
      (saved.enabled ? dirty || setupState === 'blocked' : true),
  );
  const canSaveDraft = $derived(!locked && !saved.enabled && dirty && draftValidation.valid);

  const appsFull = $derived(locked || draft.applications.length >= MAX_WORKSTATION_APPLICATIONS);
  const foldersFull = $derived(locked || draft.shared_folders.length >= MAX_WORKSTATION_SHARED_FOLDERS);

  const pathKey = (path: string) => linuxHost ? path : executableKey(path);
  const configuredPaths = $derived(
    new Set(draft.applications.map((app) => pathKey(app.path.trim()))),
  );

  const importableLibraryApps = $derived.by(() => {
    if (!libraryApps) return [];
    const entries: { uuid: string; name: string; path: string; added: boolean }[] = [];
    for (const app of libraryApps) {
      const exe = extractLibraryExecutable(app.cmd);
      if (!exe) continue;
      entries.push({
        uuid: app.uuid ?? `${entries.length}-${exe}`,
        name: app.name?.trim() || inferExeDisplayName(exe),
        path: exe,
        added: configuredPaths.has(pathKey(exe)),
      });
    }
    return entries;
  });

  const setupStatusBanner = $derived.by(() => {
    if (setupState === 'checking') {
      return {
        tone: 'info' as const,
        title: 'Checking isolation…',
        body:
          setupMessage ||
          'Rubylight is verifying session, display, input, audio and clipboard isolation before opening the listener.',
      };
    }
    if (setupState === 'starting') {
      return {
        tone: 'info' as const,
        title: 'Starting second desktop…',
        body:
          setupMessage ||
          'Rubylight is starting the second desktop listener and confirming readiness.',
      };
    }
    if (setupState === 'repairing') {
      return {
        tone: 'info' as const,
        title: 'Applying repair…',
        body:
          setupMessage ||
          'Rubylight is applying the repair and re-checking the second desktop readiness.',
      };
    }
    if (setupState === 'needs_restart') {
      return {
        tone: 'warn' as const,
        title: 'Windows restart required',
        body:
          setupMessage ||
          'Restart this PC to finish applying changes to the second desktop, then return here to verify.',
      };
    }
    return null;
  });

  /** The checks' own repairs for what the list above changes in one go. */
  const CHANGED_BY: Partial<Record<WindowsSwitch, string>> = {
    child_sessions: 'enable_child_sessions',
    clipboard_history: 'disable_clipboard_sync',
    clipboard_sync: 'disable_clipboard_sync',
  };
  const offeredAbove = $derived(
    new Set(
      obstacles?.length
        ? obstacles.flatMap(({ action }) => [action.repair?.id, ...(action.repair?.changes ?? []).map((one) => CHANGED_BY[one])])
        : [repair?.id],
    ),
  );
  /** A repair is offered: that is the next step, not the setup. */
  const repairFirst = $derived(
    Boolean(repair) ||
      Boolean(obstacles?.some((one) => one.blocks && one.action.repair)) ||
      checks.some((check) => check.state === 'blocked' && check.repair),
  );
  const checksDone = $derived(dueChecks > 0 && dueChecks === checkSummary.pass);

  const picture = $derived(workPicture(draft));

  const summaryLine = $derived(
    [
      `${draft.applications.length} ${draft.applications.length === 1 ? 'app' : 'apps'}`,
      `${draft.shared_folders.length} shared ${draft.shared_folders.length === 1 ? 'folder' : 'folders'}`,
      ...(playbackSupported || draft.playback ? [draft.playback ? 'Playback on' : 'Playback off'] : []),
      ...(microphoneSupported || draft.microphone ? [draft.microphone ? 'Mic on' : 'Mic off'] : []),
      ...(!linuxHost && draft.background_games && draft.playback ? ['Background games on'] : []),
    ].join(' · '),
  );

  function appErrorFor(id: number): { name?: string; path?: string } {
    return {
      name: enableValidation.applicationErrors[id]?.name ?? serverFieldErrors.applicationErrors?.[id]?.name,
      path: enableValidation.applicationErrors[id]?.path ?? serverFieldErrors.applicationErrors?.[id]?.path,
    };
  }

  function folderErrorFor(id: number): { name?: string; path?: string } {
    return {
      name: enableValidation.sharedFolderErrors[id]?.name ?? serverFieldErrors.sharedFolderErrors?.[id]?.name,
      path: enableValidation.sharedFolderErrors[id]?.path ?? serverFieldErrors.sharedFolderErrors?.[id]?.path,
    };
  }

  function handleAddApp() {
    if (locked) return;
    newAppError = '';
    if (draft.applications.length >= MAX_WORKSTATION_APPLICATIONS) {
      newAppError = `At most ${MAX_WORKSTATION_APPLICATIONS} approved applications are allowed.`;
      return;
    }
    const path = newAppPath.trim();
    const check = validateWorkPath(path, true);
    if (!check.ok) {
      newAppError = check.reason;
      return;
    }
    if (configuredPaths.has(pathKey(path))) {
      newAppError = 'That executable is already in your approved applications list.';
      return;
    }
    const name = newAppName.trim() || inferExeDisplayName(path);
    const nextId = allocateProvisioningId('applications', draft.applications);
    const nextApp: WorkstationApprovedApp = {
      id: nextId,
      name,
      path,
    };
    draft = { ...draft, applications: [...draft.applications, nextApp] };
    newAppName = '';
    newAppPath = '';
  }

  /** Why the last start went on without this app, as long as the entry is still the one it tried. */
  function leftOutReason(app: WorkstationApprovedApp): string {
    const reason = leftOut[app.id];
    const tried = saved.applications.find((entry) => entry.id === app.id);
    return reason && tried?.path === app.path ? STORE_APP_REASONS[reason] : '';
  }

  function updateApp(id: number, patch: Partial<WorkstationApprovedApp>) {
    draft = {
      ...draft,
      applications: draft.applications.map((app) => (app.id === id ? { ...app, ...patch } : app)),
    };
  }

  function moveApp(index: number, delta: -1 | 1) {
    const target = index + delta;
    if (target < 0 || target >= draft.applications.length) return;
    const copy = [...draft.applications];
    const [moved] = copy.splice(index, 1);
    if (!moved) return;
    copy.splice(target, 0, moved);
    draft = { ...draft, applications: copy };
  }

  function removeApp(id: number) {
    delete typedPaths[id];
    draft = { ...draft, applications: draft.applications.filter((app) => app.id !== id) };
  }

  async function toggleLibraryImport() {
    libraryOpen = !libraryOpen;
    if (!libraryOpen || libraryApps !== null || libraryLoading) return;
    await loadLibraryApps();
  }

  async function loadLibraryApps() {
    libraryLoading = true;
    libraryError = '';
    try {
      const doc = await api.apps.list();
      libraryApps = Array.isArray(doc?.apps) ? doc.apps : [];
    } catch (error) {
      libraryError = errorMessage(error);
    } finally {
      libraryLoading = false;
    }
  }

  function approveApp(entry: { name: string; path: string }) {
    if (locked || draft.applications.length >= MAX_WORKSTATION_APPLICATIONS) return;
    if (configuredPaths.has(pathKey(entry.path))) return;
    const nextId = allocateProvisioningId('applications', draft.applications);
    const nextApp: WorkstationApprovedApp = {
      id: nextId,
      name: entry.name,
      path: entry.path,
    };
    draft = { ...draft, applications: [...draft.applications, nextApp] };
  }

  function handleAddFolder() {
    if (locked) return;
    newFolderError = '';
    if (draft.shared_folders.length >= MAX_WORKSTATION_SHARED_FOLDERS) {
      newFolderError = `At most ${MAX_WORKSTATION_SHARED_FOLDERS} shared folders are allowed.`;
      return;
    }
    const path = newFolderPath.trim();
    const check = validateWorkPath(path, false);
    if (!check.ok) {
      newFolderError = check.reason;
      return;
    }
    const name = newFolderName.trim() || inferFolderDisplayName(path);
    if (!name || /[\/\\:]/.test(name) || name === '.' || name === '..') {
      newFolderError = 'Enter a folder label without slashes or colons.';
      return;
    }
    if (draft.shared_folders.some((folder) => toAsciiLowerCase(folder.name.trim()) === toAsciiLowerCase(name))) {
      newFolderError = `A shared folder named "${name}" is already listed.`;
      return;
    }
    const nextId = allocateProvisioningId('shared_folders', draft.shared_folders);
    const nextFolder: WorkstationSharedFolder = {
      id: nextId,
      name,
      path,
      read_only: newFolderReadOnly,
    };
    draft = { ...draft, shared_folders: [...draft.shared_folders, nextFolder] };
    newFolderName = '';
    newFolderPath = '';
    newFolderReadOnly = true;
  }

  function updateFolder(id: number, patch: Partial<WorkstationSharedFolder>) {
    draft = {
      ...draft,
      shared_folders: draft.shared_folders.map((folder) =>
        folder.id === id ? { ...folder, ...patch } : folder,
      ),
    };
  }

  function removeFolder(id: number) {
    draft = { ...draft, shared_folders: draft.shared_folders.filter((folder) => folder.id !== id) };
  }

  function handlePortInput(raw: string) {
    portText = raw;
    const parsed = parseStrictPort(raw);
    if (parsed !== null) {
      syncedPortValue = parsed;
      draft = { ...draft, port: parsed };
    }
  }

  function handleUseDefaultPort() {
    syncedPortValue = DEFAULT_WORK_PORT;
    portText = String(DEFAULT_WORK_PORT);
    draft = { ...draft, port: DEFAULT_WORK_PORT };
  }

  function handleDiscardEdits() {
    clearComposers();
    syncedPortValue = saved.port;
    portText = String(saved.port);
    onreset();
  }

  function handleEnableOrSave() {
    if (!canEnableOrSave) return;
    void onsave({ ...draft, enabled: true });
  }

  function handleSaveDraft() {
    if (!canSaveDraft) return;
    void onsave({ ...draft, enabled: false });
  }

  function handleRequestTurnOff() {
    if (locked || !saved.enabled) return;
    if (activeSessionRunning || hasAnyEdits) {
      turnOffDialogOpen = true;
      return;
    }
    // H11: Turn off always submits the saved policy (never unrelated dirty edits).
    void onsave({ ...cloneProvisioning(saved), enabled: false }, { basedOnSaved: true });
  }

  function confirmTurnOff() {
    if (activeSessionRunning || locked) return;
    turnOffDialogOpen = false;
    clearComposers();
    void onsave({ ...cloneProvisioning(saved), enabled: false }, { basedOnSaved: true });
  }
</script>

{#snippet stepHead(number: number, title: string, hint: string, done: boolean, count = '')}
  <div class="step-head">
    <span class="step-num" class:ok={done} aria-hidden="true">{#if done}<Icon name="check" size={16} />{:else}{number}{/if}</span>
    <div class="step-copy">
      <h3 id="{uid}-step-{number}">{title}</h3>
      <p class="step-hint">{hint}</p>
    </div>
    {#if count}<span class="step-count num">{count}</span>{/if}
  </div>
{/snippet}

{#snippet value(id: string, label: string, text: string, enter: (next: string) => void, error: string, placeholder: string, off: boolean)}
  <div class="field">
    <label for="{uid}-{id}">{label}</label>
    <input
      id="{uid}-{id}"
      class="input"
      type="text"
      disabled={off}
      aria-invalid={Boolean(error)}
      aria-describedby={error ? `${uid}-${id}-err` : undefined}
      value={text}
      {placeholder}
      oninput={(event) => enter(event.currentTarget.value)}
    />
    {#if textWidth(text) > 18}
      <p class="full-value-preview" class:long={textWidth(text) > 28}>{text}</p>
    {/if}
    {#if error}<p id="{uid}-{id}-err" class="field-error" role="alert">{error}</p>{/if}
  </div>
{/snippet}

{#snippet path(id: string, label: string, kind: 'executable' | 'directory', text: string, enter: (next: string) => void, pick: (next: string) => void, error: string, placeholder: string, off: boolean)}
  <div class="field">
    <label for="{uid}-{id}">{label}</label>
    <PathPicker {kind} value={text} onpick={pick}>
      <input
        id="{uid}-{id}"
        class="input mono"
        type="text"
        disabled={off}
        aria-invalid={Boolean(error)}
        aria-describedby={error ? `${uid}-${id}-err` : undefined}
        value={text}
        {placeholder}
        oninput={(event) => enter(event.currentTarget.value)}
      />
    </PathPicker>
    {#if text.trim()}
      <p class="full-path-preview" class:long={textWidth(text) > 38}><code>{text}</code></p>
    {/if}
    {#if error}<p id="{uid}-{id}-err" class="field-error" role="alert">{error}</p>{/if}
  </div>
{/snippet}

<section id="workstation-setup" class="setup" aria-labelledby="{uid}-title">
  <header class="setup-head">
    <div class="head-copy">
      <h2 id="{uid}-title">Setup</h2>
      <p class="head-summary">{summaryLine}</p>
    </div>
    <div class="head-actions">
      {#if hasAnyEdits}<Badge tone="warn">Unsaved changes</Badge>{/if}
      <Button
        size="sm"
        variant={open || saved.enabled || repairFirst ? 'secondary' : 'primary'}
        expanded={open}
        controls="{uid}-steps"
        onclick={() => (open = !open)}
      >
        {open ? 'Close setup' : saved.enabled ? 'Edit setup' : 'Set up'}
      </Button>
    </div>
  </header>

  {#if open}
    <div id="{uid}-steps" class="steps">
      {#if hasUnsafeIds && unsafeIdsError}
        <div class="step">
          <Banner tone="danger" live title="Saved second desktop IDs cannot be edited in browser">
            {unsafeIdsError}
          </Banner>
        </div>
      {/if}

      <section class="step" aria-labelledby="{uid}-step-1">
        {@render stepHead(1, 'PC checks', linuxHost ? 'Choose Leave to keep apps running. When the second desktop or Rubylight closes, only ~/Documents is kept as Work Documents.' : 'What an isolated desktop needs from Windows, the encoder, the sound and the clipboard.', checksDone, dueChecks ? `${checkSummary.pass} of ${dueChecks} passed` : '')}
        <div class="step-body">
          {#if orderedChecks.length === 0}
            <p class="empty-note">PC checks will appear when Rubylight finishes starting.</p>
          {:else}
            <ul class="rows">
              {#each orderedChecks as check (check.id)}
                <li>
                  <WorkCheck
                    {check}
                    {setupState}
                    {capabilities}
                    {stale}
                    primary={check.state === 'blocked'}
                    disabled={locked}
                    {repairing}
                    onrepair={offeredAbove.has(check.repair?.id) ? undefined : onrepair}
                  />
                </li>
              {/each}
            </ul>
          {/if}
        </div>
      </section>

      <section class="step" aria-labelledby="{uid}-step-2">
        {@render stepHead(2, 'Approved applications', linuxHost ? 'Choose native Linux executables by absolute path. Leave out commands and arguments.' : `Choose up to ${MAX_WORKSTATION_APPLICATIONS} Windows programs (.exe) for Apps. Devices allowed to control the whole desktop can start other programs there.`, draft.applications.length > 0 && !applicationsBanner, draft.applications.length ? `${draft.applications.length} of ${MAX_WORKSTATION_APPLICATIONS}` : '')}
        <div class="step-body">
          {#if applicationsBanner}
            <Banner tone="warn" live title="Approved applications required">{applicationsBanner}</Banner>
          {/if}

          {#if draft.applications.length > 0}
            <ol class="item-list rows" aria-label="Approved second desktop applications" {@attach keepRowFocus}>
              {#each draft.applications as app, index (app.id)}
                {@const err = appErrorFor(app.id)}
                <li class="item">
                  {@render value(`app-name-${app.id}`, 'Application name', app.name, (name) => updateApp(app.id, { name }), err.name ?? '', 'Display name', locked)}
                  {#if !linuxHost && storePackage(app.path) && !typedPaths[app.id]}
                    <div class="field">
                      <span class="field-name">Microsoft Store app</span>
                      <p class="store-package mono">{storePackage(app.path)}</p>
                      {#if err.path || leftOutReason(app)}<p class="field-error">{err.path || leftOutReason(app)}</p>{/if}
                    </div>
                  {:else}
                    {@render path(
                      `app-path-${app.id}`, executableLabel, 'executable', app.path,
                      (next) => { typedPaths[app.id] = true; updateApp(app.id, { path: next }); },
                      (picked) => { typedPaths[app.id] = true; updateApp(app.id, { path: picked, name: app.name.trim() ? app.name : inferExeDisplayName(picked) }); },
                      err.path || leftOutReason(app), executableExample, locked,
                    )}
                  {/if}
                  <div class="item-actions">
                    <Button size="sm" variant="ghost" icon="up" title="Move {app.name || 'application'} up" disabled={locked || index === 0} onclick={() => moveApp(index, -1)}>
                      <span class="visually-hidden">Up</span>
                    </Button>
                    <Button size="sm" variant="ghost" icon="down" title="Move {app.name || 'application'} down" disabled={locked || index === draft.applications.length - 1} onclick={() => moveApp(index, 1)}>
                      <span class="visually-hidden">Down</span>
                    </Button>
                    <Button size="sm" variant="ghost" icon="trash" title="Remove {app.name || 'application'}" disabled={locked} onclick={() => removeApp(app.id)}>
                      <span class="visually-hidden">Remove</span>
                    </Button>
                  </div>
                </li>
              {/each}
            </ol>
          {/if}

          <div class="composer item">
            {@render value('new-app-name', 'Display name', newAppName, (next) => (newAppName = next), '', linuxHost ? 'Clock' : 'e.g. Visual Studio Code', appsFull)}
            {@render path(
              'new-app', executableLabel, 'executable', newAppPath,
              (next) => { newAppPath = next; newAppError = ''; },
              (picked) => { newAppPath = picked; newAppError = ''; if (!newAppName.trim()) newAppName = inferExeDisplayName(picked); },
              newAppError, executableExample, appsFull,
            )}
            <div class="item-add">
              <Button size="sm" icon="plus" disabled={appsFull || !newAppPath.trim()} onclick={handleAddApp}>Add application</Button>
            </div>
          </div>

          {#if !linuxHost}
          <div class="import">
            <Button size="sm" variant="ghost" icon="search" expanded={storeOpen} controls="{uid}-store-apps" disabled={locked} onclick={() => (storeOpen = !storeOpen)}>
              {storeOpen ? 'Hide Microsoft Store apps' : 'Choose a Microsoft Store app'}
            </Button>
            <Button size="sm" variant="ghost" icon="library" expanded={libraryOpen} controls="{uid}-library-import" disabled={locked} onclick={() => void toggleLibraryImport()}>
              {libraryOpen ? 'Close Games' : 'Import from Games'}
            </Button>
          </div>
          {#if storeOpen}
            <StoreApps id="{uid}-store-apps" approved={configuredPaths} full={appsFull} onadd={approveApp} />
          {/if}
          {#if libraryOpen}
            <div id="{uid}-library-import" class="import-box">
              <div class="import-head">
                <strong>Programs in Games</strong>
                <Button size="sm" variant="ghost" icon="refresh" busy={libraryLoading} onclick={() => void loadLibraryApps()}>
                  Refresh list
                </Button>
              </div>
              {#if libraryLoading && libraryApps === null}
                <p class="empty-note">Loading your games…</p>
              {:else if libraryError}
                <div class="field-error" role="alert"><FailureText title="Could not load your games." detail={libraryError} /></div>
              {:else if importableLibraryApps.length === 0}
                <p class="empty-note">
                  No library entries point directly to a local Windows <code>.exe</code> path. Use Browse above to choose any installed program.
                </p>
              {:else}
                <ul class="rows import-list">
                  {#each importableLibraryApps as entry (entry.uuid)}
                    <li class="import-row">
                      <div class="import-info">
                        <strong>{entry.name}</strong>
                        <span class="mono import-path">{entry.path}</span>
                      </div>
                      <Button
                        size="sm"
                        icon={entry.added ? 'check' : 'plus'}
                        disabled={appsFull || entry.added}
                        onclick={() => approveApp(entry)}
                      >
                        {entry.added ? 'Added' : 'Import'}
                      </Button>
                    </li>
                  {/each}
                </ul>
              {/if}
            </div>
          {/if}
          {/if}
        </div>
      </section>

      <section class="step" aria-labelledby="{uid}-step-3">
        {@render stepHead(3, 'Shared folders', linuxHost ? 'Optional. Devices with file access can transfer files here. These folders stay outside the private desktop.' : 'Optional. Folders a controlling device can open and exchange files with. Drive roots like C:\\ are blocked for safety.', draft.shared_folders.length > 0 && !sharedFoldersBanner, draft.shared_folders.length ? `${draft.shared_folders.length} of ${MAX_WORKSTATION_SHARED_FOLDERS}` : '')}
        <div class="step-body">
          {#if sharedFoldersBanner}
            <Banner tone="warn" live title="Check shared folders">{sharedFoldersBanner}</Banner>
          {/if}

          {#if draft.shared_folders.length > 0}
            <ul class="item-list rows" aria-label="Approved second desktop shared folders" {@attach keepRowFocus}>
              {#each draft.shared_folders as folder (folder.id)}
                {@const err = folderErrorFor(folder.id)}
                <li class="item">
                  {@render value(`folder-name-${folder.id}`, 'Folder label', folder.name, (name) => updateFolder(folder.id, { name }), err.name ?? '', 'e.g. Projects', locked)}
                  {@render path(
                    `folder-path-${folder.id}`, 'Folder path', 'directory', folder.path,
                    (next) => updateFolder(folder.id, { path: next }),
                    (picked) => updateFolder(folder.id, { path: picked, name: folder.name.trim() ? folder.name : inferFolderDisplayName(picked) }),
                    err.path ?? '', linuxHost ? '/home/alex/Documents/Work' : 'C:\\Users\\Name\\Documents\\Work', locked,
                  )}
                  <div class="item-actions">
                    <Toggle label="Read-only" hint={folder.read_only ? undefined : 'Devices can change and upload files here.'} checked={folder.read_only} disabled={locked} onchange={(next) => updateFolder(folder.id, { read_only: next })} />
                    <Button size="sm" variant="ghost" icon="trash" title="Remove {folder.name || 'folder'}" disabled={locked} onclick={() => removeFolder(folder.id)}>
                      <span class="visually-hidden">Remove</span>
                    </Button>
                  </div>
                </li>
              {/each}
            </ul>
          {/if}

          <div class="composer item">
            {@render value('new-folder-name', 'Folder label', newFolderName, (next) => (newFolderName = next), '', 'e.g. Work Files', foldersFull)}
            {@render path(
              'new-folder', 'Folder path', 'directory', newFolderPath,
              (next) => { newFolderPath = next; newFolderError = ''; },
              (picked) => { newFolderPath = picked; newFolderError = ''; if (!newFolderName.trim()) newFolderName = inferFolderDisplayName(picked); },
              newFolderError, linuxHost ? '/home/alex/Work' : 'C:\\Users\\Name\\Work', foldersFull,
            )}
            <div class="item-add">
              <Button size="sm" icon="plus" disabled={foldersFull || !newFolderPath.trim()} onclick={handleAddFolder}>Add shared folder</Button>
            </div>
            <div class="composer-access">
              <Toggle label="Read-only" hint="Devices can open and download files, but not change them." bind:checked={newFolderReadOnly} disabled={foldersFull} />
            </div>
          </div>
        </div>
      </section>

      <section class="step" aria-labelledby="{uid}-step-4">
        {@render stepHead(4, 'Picture and sound', 'What your devices see and hear.', !portError && !presentationError)}
        <div class="step-body">
          <div class="options">
            <details open={Boolean(portError || enableValidation.port)}>
              <summary>Connection details</summary>
              <div class="option">
                <div class="option-copy">
                  <label for="{uid}-port">Dedicated second desktop TCP port</label>
                  {#if portError}
                    <p id="{uid}-port-hint" class="field-error" role="alert">{portError}</p>
                  {:else if isHostReservedPort(draft.port, portReservations)}
                    <p id="{uid}-port-hint" class="field-error" role="alert">
                      {formatHostPortConflict(draft.port, portReservations)}
                    </p>
                  {:else if draft.port === 0 && !saved.enabled}
                    <p id="{uid}-port-hint">
                      Port 0 keeps the listener disabled until you choose a port (default {DEFAULT_WORK_PORT}) and enable the second desktop.
                    </p>
                  {:else}
                    <p id="{uid}-port-hint">Default is {DEFAULT_WORK_PORT}. {formatReservedPortsHint(portReservations)}</p>
                  {/if}
                </div>
                <div class="port">
                  {#if draft.port !== DEFAULT_WORK_PORT || effectivePortText.trim() !== String(DEFAULT_WORK_PORT)}
                    <Button size="sm" variant="ghost" disabled={locked} onclick={handleUseDefaultPort}>Use {DEFAULT_WORK_PORT}</Button>
                  {/if}
                  <input
                    id="{uid}-port"
                    class="input num"
                    type="text"
                    inputmode="numeric"
                    autocomplete="off"
                    spellcheck="false"
                    disabled={locked}
                    aria-invalid={Boolean(portError)}
                    aria-describedby="{uid}-port-hint"
                    value={effectivePortText}
                    oninput={(e) => handlePortInput(e.currentTarget.value)}
                  />
                </div>
              </div>
            </details>
            <div class="option">
              <div class="option-copy">
                <label for="{uid}-height">Resolution</label>
                <p id="{uid}-height-hint">The size the second desktop opens with, on your device and in a browser. A larger picture needs a faster network and more of this PC’s processor or graphics card.</p>
                <p id="{uid}-height-match">Match device uses the size of the screen you connect from, up to 3840 × 2160, and follows when you change devices. Automatic matching requires Nightjar.</p>
              </div>
              <div class="picture">
                <Select
                  id="{uid}-height"
                  describedby="{uid}-height-hint {uid}-height-match"
                  value={String(picture.height)}
                  disabled={locked}
                  options={WORK_HEIGHTS.map((height) => ({ value: String(height), label: height === MATCH_DEVICE ? 'Match device' : `${(height / 9) * 16} × ${height}` }))}
                  onchange={(next) => (draft = { ...draft, picture: { ...picture, height: Number(next) } })}
                />
              </div>
            </div>
            <div class="option">
              <div class="option-copy">
                <label for="{uid}-rate">Frame rate</label>
                <p id="{uid}-rate-hint">{linuxHost ? 'The most pictures the second desktop sends each second. A window that stands still sends hardly any. If this PC can’t keep up, it sends fewer.' : 'This is a limit. Windows may supply fewer pictures even when the desktop is moving. A still desktop sends very few.'}</p>
              </div>
              <div class="picture">
                <Select
                  id="{uid}-rate"
                  describedby="{uid}-rate-hint"
                  value={String(picture.fps)}
                  disabled={locked}
                  options={WORK_RATES.map((fps) => ({ value: String(fps), label: linuxHost ? `${fps} fps` : `≤ ${fps} fps` }))}
                  onchange={(next) => (draft = { ...draft, picture: { ...picture, fps: Number(next) } })}
                />
              </div>
            </div>
            {#if playbackSupported || draft.playback}
              <div class="option">
                <div class="option-copy">
                  <label for="{uid}-playback">Isolated audio playback</label>
                  <p id="{uid}-playback-hint">
                    {linuxHost
                      ? playbackSupported ? 'Send sound from approved applications to the controlling device.' : 'Unavailable on this host.'
                      : 'Second desktop sound goes to the controlling device through Steam Streaming Speakers, a virtual output that comes with Steam. The PC’s speakers never change.'}
                  </p>
                </div>
                <Switch id="{uid}-playback" describedby="{uid}-playback-hint" checked={draft.playback} disabled={locked} onchange={(next) => (draft = { ...draft, playback: next })} />
              </div>
            {/if}
            {#if !linuxHost || microphoneSupported || draft.microphone}
            <div class="option">
              <div class="option-copy">
                <label for="{uid}-microphone">Isolated microphone</label>
                <p id="{uid}-microphone-hint">
                  {microphoneSupported
                    ? 'Nightjar devices with Microphone permission can send their voice into the private desktop. Browser sessions only play sound.'
                    : draft.microphone
                      ? 'Saved on (unsupported): this host cannot forward an isolated microphone. Turn it off before saving.'
                      : 'Unavailable on this host.'}
                </p>
              </div>
              <Switch
                id="{uid}-microphone"
                describedby="{uid}-microphone-hint"
                checked={draft.microphone}
                disabled={locked || (!microphoneSupported && !draft.microphone)}
                onchange={(next) => {
                  if (microphoneSupported || !next) draft = { ...draft, microphone: next };
                }}
              />
            </div>
            {/if}
            {#if !linuxHost}
            <div class="option">
              <div class="option-copy">
                <label for="{uid}-background-games">Games in the background</label>
                <p id="{uid}-background-games-hint">
                  A device can play a game in a Windows session of its own while you use this PC. It needs Isolated audio playback and Rubylight’s gamepad driver.
                </p>
                <p id="{uid}-background-games-limits">{WORKSTATION_GAME_LIMITS}</p>
              </div>
              <Switch
                id="{uid}-background-games"
                describedby="{uid}-background-games-hint {uid}-background-games-limits"
                checked={draft.background_games === true && draft.playback}
                disabled={locked || !draft.playback}
                onchange={(next) => (draft = { ...draft, background_games: next })}
              />
            </div>
            {/if}
          </div>
          {#if !microphoneSupported && draft.microphone}
            <Banner tone="warn" live title="Saved microphone setting is unsupported on this build">
              {microphoneError}
              {#snippet actions()}
                <Button size="sm" disabled={locked} onclick={() => (draft = { ...draft, microphone: false })}>Turn off microphone</Button>
              {/snippet}
            </Banner>
          {/if}

          <Choices
            legend="Default presentation"
            value={draft.presentation_default}
            disabled={locked}
            onchange={(next) => (draft = { ...draft, presentation_default: next })}
            choices={[
              { id: 'apps', label: 'Approved applications', tag: linuxHost ? undefined : 'Default', hint: linuxHost ? 'View one app at a time. Choose Desktop to use the keyboard and mouse.' : 'Devices see only the windows of the programs above. The rest of the session stays private.' },
              {
                id: 'desktop',
                label: 'Full desktop',
                tag: desktopSupported ? (linuxHost ? 'Default' : undefined) : 'Not verified on this host',
                hint: desktopSupported ? 'Devices see the whole private desktop with all its windows.' : 'Use Approved applications for now.',
                disabled: !desktopSupported,
              },
            ]}
          />
          {#if presentationError}<p class="field-error" role="alert">{presentationError}</p>{/if}
          <p class="empty-note">{linuxHost ? 'The private desktop has one SDR display.' : 'The private desktop has one display. A device can set its resolution, its scale (100–500%) and its rotation.'}</p>
        </div>
      </section>

      <footer class="setup-footer">
        {#if policySizeError}
          <Banner tone="danger" live title="Second desktop policy exceeds 64 KiB limit">{policySizeError}</Banner>
        {/if}
        {#if serverError}
          <Banner tone="danger" live title="Could not save second desktop setup."><FailureText detail={serverError} /></Banner>
        {/if}
        {#if setupStatusBanner}
          <Banner tone={setupStatusBanner.tone} live title={setupStatusBanner.title}>{setupStatusBanner.body}</Banner>
        {/if}

        <div class="cta-row">
          <div class="cta-primary">
            {#if saved.enabled && (hasAnyEdits || canRetryBlockedVerification || saving)}
              <Button
                variant="primary"
                icon={canRetryBlockedVerification ? 'refresh' : undefined}
                disabled={!canEnableOrSave}
                busy={saving}
                onclick={handleEnableOrSave}
              >
                {canRetryBlockedVerification ? 'Retry verification' : 'Save changes'}
              </Button>
            {:else if !saved.enabled}
              <!-- A repair comes first: it is the page's one ruby until then. -->
              <Button variant={repairFirst ? 'secondary' : 'primary'} disabled={!canEnableOrSave} busy={saving} onclick={handleEnableOrSave}>
                Enable &amp; verify second desktop
              </Button>
              {#if dirty}
                <Button disabled={!canSaveDraft} busy={saving} onclick={handleSaveDraft}>Save draft</Button>
              {/if}
            {/if}
            {#if hasAnyEdits}
              <Button variant="ghost" disabled={saving} onclick={handleDiscardEdits}>Discard edits</Button>
            {/if}
          </div>

          {#if saved.enabled}
            <Button variant="danger" disabled={locked} busy={saving} onclick={handleRequestTurnOff}>Turn off second desktop</Button>
          {/if}
        </div>

        {#if !enableValidation.valid && !saved.enabled}
          <p class="empty-note">To enable the second desktop: {enableValidation.summary[0]}</p>
        {/if}
        {#if saved.enabled && changedInWindows.length}
          <p class="empty-note">{putBackNote(changedInWindows)}</p>
        {/if}
      </footer>
    </div>
  {/if}
</section>

<Dialog
  bind:open={turnOffDialogOpen}
  title={activeSessionRunning ? 'End active second desktop session first' : 'Turn off the second desktop?'}
  description={activeSessionRunning
    ? 'A second desktop session is currently running or detached. Rubylight refuses to turn it off until the active session is ended.'
    : 'Turning off the second desktop uses your currently saved configuration and discards unsaved edits in this form.'}
  dismissible={!saving && !endingSession}
>
  {#if activeSessionRunning}
    <p class="dialog-note">
      End the running second desktop session first (this closes apps running inside it), then turn off the second desktop. Your approved applications, shared folders and saved device permissions stay preserved.
    </p>
  {:else}
    <p class="dialog-note">
      Unrelated draft changes will not be saved. Your saved approved applications, shared folders and device permissions stay preserved so you can turn the second desktop back on later.
    </p>
  {/if}
  {#snippet actions()}
    <Button variant="secondary" disabled={saving || endingSession} onclick={() => (turnOffDialogOpen = false)}>
      Cancel
    </Button>
    {#if activeSessionRunning}
      {#if onendsession}
        <Button
          variant="danger"
          busy={endingSession}
          disabled={saving}
          onclick={() => void onendsession()}
        >
          End active second desktop session
        </Button>
      {/if}
    {:else}
      <Button variant="danger" busy={saving} onclick={confirmTurnOff}>
        Discard edits &amp; turn off
      </Button>
    {/if}
  {/snippet}
</Dialog>

<style>
  .setup {
    container-type: inline-size;
    min-width: 0;
    scroll-margin-block-start: var(--space-4);
  }
  .setup-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    margin-inline: var(--inset);
    padding-block: var(--space-4);
    border-top: 1px solid var(--line);
  }
  .head-copy {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .head-copy h2 {
    font-size: var(--text);
    font-weight: var(--weight-semibold);
    letter-spacing: normal;
    line-height: var(--leading-snug);
  }
  .head-summary {
    text-wrap: pretty;
    font-size: var(--text-sm);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .head-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }
  /* A step is its number, its title and its content, one column under the other. */
  .step {
    --step-num: 28px;
    display: grid;
    gap: var(--space-4);
    margin-inline: var(--inset);
    padding-block: var(--space-5);
    border-top: 1px solid var(--line);
    min-width: 0;
  }
  .step-head {
    display: grid;
    grid-template-columns: var(--step-num) minmax(0, 1fr) auto;
    align-items: start;
    gap: var(--space-3);
  }
  .step-num {
    display: grid;
    place-items: center;
    width: var(--step-num);
    height: var(--step-num);
    border-radius: 50%;
    background: var(--control);
    font-size: var(--text-xs);
    font-weight: var(--weight-bold);
  }
  .step-num.ok {
    background: var(--ok-soft);
    color: var(--ok);
  }
  .step-copy {
    display: grid;
    gap: var(--space-1);
    min-width: 0;
  }
  .step-copy h3 {
    font-size: var(--text-md);
    line-height: var(--step-num);
  }
  .step-hint {
    max-width: 64ch;
    font-size: var(--text-sm);
    color: var(--ink-2);
  }
  .step-count {
    color: var(--muted);
    font-size: var(--text-sm);
    line-height: var(--step-num);
  }
  .step-body {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    justify-items: start;
    gap: var(--space-4);
    min-width: 0;
    padding-inline-start: calc(var(--step-num) + var(--space-3));
  }
  .step-body > :global(*) {
    min-width: 0;
    max-width: 100%;
  }
  .rows,
  .composer,
  .import-box,
  .options,
  .step-body > :global(.banner),
  .step-body > :global(.choice-set) {
    width: 100%;
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .rows > li + li {
    border-top: 1px solid var(--line);
  }
  .step-body > .rows > li:first-child > :global(.check) {
    padding-top: 0;
  }
  .item {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 2fr) 184px;
    align-items: start;
    gap: var(--space-3) var(--space-4);
    min-width: 0;
  }
  .item-list > .item {
    padding-block: var(--space-3);
  }
  .item-list > .item:first-child {
    padding-top: 0;
  }
  .composer {
    padding-top: var(--space-4);
    border-top: 1px solid var(--line);
  }
  .step-body > .composer:first-child {
    padding-top: 0;
    border-top: 0;
  }
  .item-actions,
  .item-add {
    /* On the fields' own line, which starts under their labels. */
    --label: calc(var(--text-xs) * 1.4 + var(--space-1-5));
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--space-1);
    min-height: var(--control-height);
    margin-top: var(--label);
  }
  .item-actions > :global(.button) {
    flex: none;
    width: var(--control-height);
    padding-inline: 0;
  }
  .item-actions > :global(.toggle) {
    flex: 1 1 auto;
  }
  .item-add {
    justify-content: stretch;
  }
  .item-add > :global(.button) {
    flex: 1 1 auto;
  }
  .composer-access {
    grid-column: 1 / -1;
  }
  .field {
    display: grid;
    gap: var(--space-1-5);
    min-width: 0;
  }
  .field label,
  .field-name {
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    line-height: var(--leading-snug);
    color: var(--muted);
  }
  /* What a narrow field cuts off, in full; on wide pages only when it is long. */
  .full-path-preview,
  .full-value-preview {
    font-size: var(--text-xs);
    color: var(--muted);
    line-height: var(--leading-snug);
    overflow-wrap: anywhere;
    word-break: break-word;
  }
  @container (min-width: 560px) {
    .full-path-preview:not(.long),
    .full-value-preview:not(.long) {
      display: none;
    }
  }
  .store-package {
    display: flex;
    align-items: center;
    min-height: var(--control-height);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  .field-error {
    font-size: var(--text-xs);
    color: var(--danger);
    font-weight: var(--weight-medium);
    line-height: var(--leading-snug);
  }
  .import-box {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4);
    border-radius: var(--radius);
    background: var(--sunken);
  }
  /* Its icon lines up with the fields above it. */
  .import {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
    margin-inline-start: calc(-1 * var(--space-3) - 2px);
  }
  .import-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    font-size: var(--text-sm);
  }
  .import-list {
    max-height: 260px;
    overflow-y: auto;
  }
  .import-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding-block: var(--space-2);
  }
  .import-info {
    display: grid;
    gap: 2px;
    min-width: 0;
    flex: 1 1 200px;
  }
  .import-info strong {
    font-size: var(--text-sm);
  }
  .import-path {
    font-size: var(--text-xs);
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .option {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3) var(--space-5);
    padding-block: var(--space-3);
  }
  .option:first-child {
    padding-top: 0;
  }
  .option + .option {
    border-top: 1px solid var(--line);
  }
  .option-copy {
    flex: 1 1 auto;
    min-width: 0;
    font-size: var(--text-sm);
    line-height: var(--leading-snug);
  }
  .option-copy label {
    font-weight: var(--weight-semibold);
  }
  .option-copy p {
    max-width: 64ch;
    margin-top: 2px;
  }
  .option-copy p:not(.field-error) {
    color: var(--muted);
  }
  .picture {
    flex: none;
    width: 10rem;
  }
  .port {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--space-2);
  }
  .port input {
    width: 7rem;
    text-align: end;
  }
  .setup-footer {
    display: grid;
    gap: var(--space-3);
    margin-inline: var(--inset);
    padding-block: var(--space-5);
    border-top: 1px solid var(--line);
  }
  .cta-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
  }
  .cta-primary {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  .empty-note,
  .dialog-note {
    max-width: 70ch;
    font-size: var(--text-sm);
    color: var(--muted);
    line-height: var(--leading-snug);
  }
  .dialog-note {
    color: var(--ink-2);
  }
  @container (max-width: 720px) {
    .step-head {
      grid-template-columns: var(--step-num) minmax(0, 1fr);
    }
    .step-count {
      grid-column: 2;
    }
    .step-body {
      padding-inline-start: 0;
    }
    .item {
      grid-template-columns: minmax(0, 1fr);
    }
    .item-actions,
    .item-add {
      margin-top: 0;
    }
    .option:has(.port),
    .option:has(.picture) {
      flex-wrap: wrap;
    }
  }
</style>
