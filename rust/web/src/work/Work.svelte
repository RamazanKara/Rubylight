<script lang="ts">
  // Standalone Browser Workstation (/work/): isolated from the admin console, /play/ and /guest/.
  // Uses explicit expiring authorization via /work/auth and signalling via /work/signal.
  import { linuxHost } from '../lib/platform';
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import Dialog from '../components/Dialog.svelte';
  import WorkAudiencePanel from './WorkAudiencePanel.svelte';
  import WorkAuthCard from './WorkAuthCard.svelte';
  import WorkButton from './WorkButton.svelte';
  import WorkClipboardPanel from './WorkClipboardPanel.svelte';
  import WorkDiagnosticsCard from './WorkDiagnosticsCard.svelte';
  import WorkDisplayPanel from './WorkDisplayPanel.svelte';
  import WorkFilesPanel, { type WorkTransferRecord } from './WorkFilesPanel.svelte';
  import WorkToolbar from './WorkToolbar.svelte';
  import { neutral } from '../lib/neutral';
  import { CursorController, overlayPosition } from '../lib/webrtc/cursor';
  import { CachedRect, exitPointerLock } from '../lib/webrtc/input';
  import { readStats, type Look, type StreamStats } from '../lib/webrtc/stats';
  import { createSurfaceInput } from '../lib/webrtc/surface-input';
  import { SignallingError } from '../lib/webrtc/signalling';
  import {
    INPUT_RELEASE_SHORTCUT_LABEL,
    authorizeWorkSession,
    buildWorkDiagnostics,
    checkWorkGrantExpiry,
    describeWorkEnding,
    detectBrowserCapabilities,
    effectiveWorkCapabilities,
    isInputReleaseShortcut,
    offersWorkControl,
    remainingApprovalSeconds,
    remainingGrantSeconds,
    resolveWorkUploadDestination,
    workSignalUrl,
    WorkStream,
    type WorkAudienceMember,
    type WorkAuthGrant,
    type WorkAuthRequest,
    type WorkBrowserCapabilities,
    type WorkClipboardImage,
    type WorkDisplayConfig,
    type WorkEnding,
    type WorkFileDownloaded,
    type WorkFileOffer,
    type WorkFileTransferUpdate,
    type WorkFolderEntry,
    type WorkFolderListing,
    type WorkIndicators,
    type WorkPhase,
    type WorkRole,
    type WorkSharedFolder,
    type WorkTheme,
  } from '../lib/webrtc/work';

  const BAR_HIDE_MS = 4000;
  const NOTICE_MS = 8000;
  const WAKE_BAND_PX = 64;
  const STATS_INTERVAL_MS = 1000;
  const MAX_TRANSFER_HISTORY = 24;
  const MAX_FOLDER_ENTRIES = 5000;
  const THEME_KEY = 'rubylight.work.theme';

  type WorkDrawer = 'display' | 'clipboard' | 'files' | 'audience' | 'diagnostics' | null;

  let phase = $state<WorkPhase>('auth');
  let code = $state('');
  let deviceName = $state(defaultBrowserDeviceName());
  // A Linux viewer invitation must stay usable if local control is added
  // to the form while someone is entering their one-time code.
  let requestedRole = $state<WorkRole>(linuxHost ? 'viewer' : 'controller');
  let offerControl = $state(!linuxHost);
  let authError = $state('');
  let authBusy = $state(false);
  let theme = $state<WorkTheme>(loadTheme());

  let grant = $state.raw<WorkAuthGrant | null>(null);
  let ending = $state.raw<WorkEnding | null>(null);
  let connectionState = $state('disconnected');
  let now = $state(Date.now());
  let notice = $state('');
  /** It says that something failed or waits for an answer, so it does not leave by itself. */
  let noticeStays = $state(false);
  /** The panel that shows the same: opening it answers the notice. */
  let noticeDrawer = $state<WorkDrawer | null>(null);
  /** What an open panel already shows: spoken for screen readers, not drawn a second time. */
  let spoken = $state('');
  let drawerHeight = $state(0);

  // Per-attachment immutable generation token + AbortController (B2, H6).
  let activeAttachmentId = $state(0);
  let attachmentController: AbortController | null = null;
  let activeAttachmentSignal = $state.raw<AbortSignal | null>(null);

  // Retained WebRTC streams bound reactively once <video>/<audio> mount (B1).
  let activeVideoStream = $state.raw<MediaStream | null>(null);
  let activeAudioStream = $state.raw<MediaStream | null>(null);
  let hasDedicatedAudioTrack = $state(false);
  let audioBlocked = $state(false);
  let controlReady = $state(false);
  let transportSuspended = $state(false);

  let muted = $state(false);
  let volume = $state(1);
  let fullscreen = $state(false);
  let barVisible = $state(true);
  let barPinned = $state(false);
  let toolbarHeight = $state(0);
  let barHeld = false;
  let barTimer: ReturnType<typeof setTimeout> | undefined;
  let activeDrawer = $state<WorkDrawer>(null);
  let paused = $state(false);

  // Display / presentation confirmation state (H7, H8).
  let applyingDisplay = $state(false);
  let displayError = $state('');
  let switchingPresentation = $state(false);

  // Clipboard drawer state (explicit gesture only; cleared on disconnect/revocation/expiry).
  let receivedClipboardText = $state('');
  let receivedClipboardImage = $state.raw<WorkClipboardImage | null>(null);
  let clipboardStatus = $state('');
  let clipboardUnread = $state(false);

  // Files drawer state (cleared + Blob URLs revoked on disconnect/revocation/expiry).
  let sharedFolders = $state<WorkSharedFolder[]>([]);
  let activeShareId = $state<number | null>(null);
  let folderListing = $state.raw<WorkFolderListing | null>(null);
  let loadingFolder = $state(false);
  let loadingMoreFolder = $state(false);
  let folderError = $state('');
  let activePolicyRevision: number | undefined = undefined;
  let folderRequestSeq = 0;
  let fileOffers = $state<WorkFileOffer[]>([]);
  let transfers = $state<WorkTransferRecord[]>([]);
  const uploadControllers = new Map<string, AbortController>();
  const requestedDownloadIds = new Set<string>();
  const objectUrls = new Set<string>();
  let localTransferSeq = 0;

  let confirmDialog = $state<'restart' | 'end' | 'share-desktop' | null>(null);
  let confirmAttachmentId = 0;
  let pendingPresentationId = $state<string | null>(null);

  let indicators = $state<WorkIndicators>({
    microphoneActive: false,
    recordingActive: false,
    sharingDesktop: false,
    viewerCount: 0,
    inputCaptured: false,
  });

  let browserCaps = $state<WorkBrowserCapabilities>(detectBrowserCapabilities());
  let stats = $state.raw<StreamStats | null>(null);
  let statsLook: Look | null = null;
  let statsTimer: ReturnType<typeof setTimeout> | undefined;
  let clockTimer: ReturnType<typeof setInterval> | undefined;
  let expiryTimer: ReturnType<typeof setTimeout> | undefined;

  let video = $state<HTMLVideoElement>();
  let audioEl = $state<HTMLAudioElement>();
  let surface = $state<HTMLDivElement>();
  let stage = $state<HTMLElement>();
  let fileInput = $state<HTMLInputElement>();

  let stream: WorkStream | null = null;
  let connectController: AbortController | null = null;
  let surfaceFocused = $state(false);
  let pointerLocked = $state(false);
  let pointerLockPref = $state(false);
  let cursorCss = $state('');
  let overlayCursor = $state.raw<{ url: string; width: number; height: number; x: number; y: number } | null>(null);

  const videoRect = new CachedRect();
  const surfaceRect = new CachedRect();
  const stageRect = new CachedRect();

  const effectiveCaps = $derived(
    grant ? effectiveWorkCapabilities(grant.role, grant.permissions, browserCaps) : null,
  );
  // Linux app windows are view-only. A controller can still choose the private desktop.
  const appView = $derived(linuxHost && grant?.activePresentationId !== 'desktop');
  const canControl = $derived(Boolean(effectiveCaps?.control) && !appView && !(linuxHost && switchingPresentation));
  const remainingGrantSec = $derived(grant ? remainingGrantSeconds(grant, now) : 0);
  const approvalRemainingSec = $derived(grant ? remainingApprovalSeconds(grant, now) : null);
  const activeDisplay = $derived(
    grant?.displays.find((d) => d.id === grant?.activeDisplayId) ?? grant?.displays[0] ?? null,
  );
  const activeDisplayTarget = $derived(
    activeDisplay ? { width: activeDisplay.width, height: activeDisplay.height } : null,
  );
  const viewerMembers = $derived(grant ? grant.audience.filter((m) => m.role === 'viewer') : []);
  const viewerCount = $derived(viewerMembers.length);
  const activePresentationIsDesktop = $derived.by(() => {
    if (!grant?.activePresentationId) return false;
    if (grant.activePresentationId === 'desktop') return true;
    const match = grant.presentations.find((p) => p.id === grant?.activePresentationId);
    return match?.kind === 'desktop';
  });
  const activeTransferCount = $derived(
    transfers.filter(
      (item) =>
        item.state === 'offered' ||
        item.state === 'accepted' ||
        item.state === 'in_progress' ||
        item.state === 'verifying',
    ).length,
  );
  const inputCaptured = $derived(
    phase === 'streaming' &&
      !transportSuspended &&
      canControl &&
      confirmDialog === null &&
      activeDrawer === null &&
      (surfaceFocused || pointerLocked),
  );
  const effectiveIndicators = $derived<WorkIndicators>({
    ...indicators,
    sharingDesktop: indicators.sharingDesktop || activePresentationIsDesktop,
    viewerCount,
    inputCaptured,
  });
  /** Where the bar ends, so panels and hints stand under it. */
  const barSpace = $derived(barVisible || barPinned ? toolbarHeight + 8 : 0);
  const soundBlocked = $derived(audioBlocked && Boolean(effectiveCaps?.playback) && !muted && volume > 0);
  const diagnosticItems = $derived(
    activeDrawer === 'diagnostics'
      ? buildWorkDiagnostics(grant, browserCaps, effectiveCaps, connectionState, now)
      : [],
  );

  const surfaceInput = createSurfaceInput({
    isActive: () => inputCaptured,
    getSurface: () => surface,
    getVideo: () => video,
    getStream: () => stream,
    getVideoRect: () => videoRect,
    getTargetSize: () => activeDisplayTarget,
    getPointerLockPref: () => pointerLockPref,
    setPointerLockPref: (v) => (pointerLockPref = v),
    getPointerLocked: () => pointerLocked,
    setPointerLocked: (v) => {
      pointerLocked = v;
    },
    canLock: () => canControl && browserCaps.pointerLock,
    onUnlocked: () => wakeToolbar(),
    onEscape: () => releaseLocalInput(),
  });

  function say(message: string, stays = false, drawer: WorkDrawer | null = null) {
    notice = message;
    noticeStays = stays;
    noticeDrawer = drawer;
  }

  /** Says what a panel's own action did: in the panel while it is open, as a notice otherwise. */
  function tell(drawer: WorkDrawer, message: string, stays = false) {
    if (activeDrawer === drawer) {
      notice = '';
      spoken = message;
    } else {
      say(message, stays, drawer);
    }
  }

  // Passing news leaves by itself; the desktop's own corner is underneath.
  $effect(() => {
    if (!notice) return;
    if (noticeDrawer !== null && activeDrawer === noticeDrawer) {
      notice = '';
      return;
    }
    if (noticeStays) return;
    const timer = setTimeout(() => (notice = ''), NOTICE_MS);
    return () => clearTimeout(timer);
  });

  function beginAttachment(): { id: number; signal: AbortSignal } {
    invalidateAttachment('superseded');
    activeAttachmentId += 1;
    const ctrl = new AbortController();
    attachmentController = ctrl;
    activeAttachmentSignal = ctrl.signal;
    return { id: activeAttachmentId, signal: ctrl.signal };
  }

  function invalidateAttachment(reason = 'attachment-closed') {
    activeAttachmentId += 1;
    const prev = attachmentController;
    attachmentController = null;
    activeAttachmentSignal = null;
    if (prev && !prev.signal.aborted) {
      prev.abort(reason);
    }
  }

  function isAttachmentCurrent(id: number, signal?: AbortSignal | null): boolean {
    return (
      id > 0 &&
      id === activeAttachmentId &&
      !signal?.aborted &&
      grant !== null &&
      Date.now() < grant.expiresAtMs
    );
  }

  $effect(() => {
    videoRect.setElement(video);
    return () => videoRect.destroy();
  });
  $effect(() => {
    surfaceRect.setElement(surface);
    return () => surfaceRect.destroy();
  });
  $effect(() => {
    stageRect.setElement(stage);
    return () => stageRect.destroy();
  });

  // B1: Bind retained video stream reactively as soon as <video> mounts (even when ontrack fired pre-mount).
  $effect(() => {
    const el = video;
    const media = activeVideoStream;
    if (!el) return;
    if (el.srcObject !== media) {
      el.srcObject = media;
    }
    if (media && phase === 'streaming') {
      untrack(() => syncAudioElements());
      const attempt = el.play();
      if (attempt && typeof attempt.then === 'function') {
        void attempt.then(
          () => {
            if (video === el && activeVideoStream === media) paused = false;
          },
          () => {
            if (video === el && activeVideoStream === media) paused = true;
          },
        );
      }
    }
  });

  // B1: Bind retained work-audio stream reactively as soon as <audio> mounts and surface autoplay failure.
  $effect(() => {
    const el = audioEl;
    const media = activeAudioStream;
    if (!el) return;
    if (el.srcObject !== media) {
      el.srcObject = media;
    }
    if (media && phase === 'streaming') {
      const allowPlayback = untrack(() => {
        syncAudioElements();
        return Boolean(effectiveCaps?.playback) && !muted && volume > 0;
      });
      if (allowPlayback) {
        const attempt = el.play();
        if (attempt && typeof attempt.then === 'function') {
          void attempt.then(
            () => {
              if (audioEl === el && activeAudioStream === media) audioBlocked = false;
            },
            () => {
              if (audioEl === el && activeAudioStream === media) audioBlocked = true;
            },
          );
        }
      } else {
        audioBlocked = false;
      }
    }
  });

  // Re-sync mute/volume routing if host playback capability or dedicated audio track availability changes.
  $effect(() => {
    void effectiveCaps?.playback;
    void hasDedicatedAudioTrack;
    untrack(() => syncAudioElements());
  });

  function syncAudioElements() {
    const allowPlayback = Boolean(effectiveCaps?.playback);
    const clampedVolume = Math.max(0, Math.min(1, volume));
    const effectiveMuted = muted || !allowPlayback || clampedVolume === 0;
    stream?.setPlaybackEnabled(!effectiveMuted);
    if (audioEl && hasDedicatedAudioTrack) {
      audioEl.muted = effectiveMuted;
      audioEl.volume = clampedVolume;
      if (video) video.muted = true;
    } else if (video) {
      if (audioEl) audioEl.muted = true;
      video.muted = effectiveMuted;
      video.volume = clampedVolume;
    }
    if (effectiveMuted) {
      audioBlocked = false;
    }
  }

  function tryResumeAudioPlayback() {
    const allowPlayback = Boolean(effectiveCaps?.playback) && !muted && volume > 0;
    if (!allowPlayback) {
      audioBlocked = false;
      return;
    }
    const target = hasDedicatedAudioTrack ? audioEl : video;
    if (!target) return;
    syncAudioElements();
    const attempt = target.play();
    if (attempt && typeof attempt.then === 'function') {
      void attempt.then(
        () => {
          audioBlocked = false;
        },
        () => {
          audioBlocked = true;
        },
      );
    }
  }

  function handleResumeAudio() {
    if (!effectiveCaps?.playback) return;
    if (muted) muted = false;
    if (volume === 0) volume = 1;
    tryResumeAudioPlayback();
  }

  function syncCursor(event?: Event) {
    if (event) {
      videoRect.invalidate();
      surfaceRect.invalidate();
      stageRect.invalidate();
    }
    cursorCss = cursor.css;
    const ov = cursor.overlay;
    if (!ov || !video || !surface) {
      overlayCursor = null;
      return;
    }
    const vRect = videoRect.read();
    const sRect = surfaceRect.read();
    if (!vRect || !sRect) {
      overlayCursor = null;
      return;
    }
    const size = { width: video.videoWidth, height: video.videoHeight };
    const pos = overlayPosition(
      ov.xNorm,
      ov.yNorm,
      { left: vRect.left - sRect.left, top: vRect.top - sRect.top, width: vRect.width, height: vRect.height },
      size,
      size,
    );
    overlayCursor = pos
      ? { url: ov.url, width: ov.width, height: ov.height, x: pos.x - ov.hotspotX, y: pos.y - ov.hotspotY }
      : null;
  }
  const cursor = new CursorController(syncCursor);

  function defaultBrowserDeviceName(): string {
    if (typeof navigator === 'undefined') return 'Browser Workstation';
    const ua = navigator.userAgent;
    const browser = /Edg\//.test(ua)
      ? 'Edge'
      : /Firefox\//.test(ua)
        ? 'Firefox'
        : /Chrome\//.test(ua)
          ? 'Chrome'
          : /Safari\//.test(ua)
            ? 'Safari'
            : 'Browser';
    const os = /Windows/.test(ua)
      ? 'Windows'
      : /Mac OS X/.test(ua)
        ? 'macOS'
        : /Linux/.test(ua)
          ? 'Linux'
          : '';
    return os ? `${browser} on ${os}` : `${browser} Workstation`;
  }

  function loadTheme(): WorkTheme {
    try {
      const saved = localStorage.getItem(THEME_KEY);
      if (saved === 'light' || saved === 'dark' || saved === 'system') return saved;
    } catch {
      // Site storage unavailable.
    }
    return 'system';
  }

  function applyTheme(next: WorkTheme) {
    theme = next;
    if (typeof document !== 'undefined') {
      document.documentElement.dataset.theme = next;
    }
    try {
      localStorage.setItem(THEME_KEY, next);
    } catch {
      // Ignore storage failures.
    }
  }

  function wakeToolbar() {
    barVisible = true;
    clearTimeout(barTimer);
    if (!barPinned) {
      barTimer = setTimeout(() => {
        if (!barHeld && !barPinned && activeDrawer === null) {
          barVisible = false;
        }
      }, BAR_HIDE_MS);
    }
  }

  function holdToolbar(held: boolean) {
    barHeld = held;
    if (held) {
      barVisible = true;
      clearTimeout(barTimer);
    } else {
      wakeToolbar();
    }
  }

  function releaseHeldInputOnly() {
    stream?.releaseAll();
    surfaceInput.resetButtons();
  }

  function releaseLocalInput(silent = false) {
    releaseHeldInputOnly();
    exitPointerLock();
    pointerLocked = false;
    pointerLockPref = false;
    surfaceFocused = false;
    surface?.blur();
    wakeToolbar();
    if (!silent) {
      say('Your keyboard and mouse are yours again.');
    }
  }

  function revokeObjectUrl(url: string | undefined) {
    if (!url) return;
    objectUrls.delete(url);
    try {
      URL.revokeObjectURL(url);
    } catch {
      // Ignore cleanup failures.
    }
  }

  function clearDrawerData() {
    receivedClipboardText = '';
    receivedClipboardImage = null;
    clipboardStatus = '';
    clipboardUnread = false;
    sharedFolders = [];
    activeShareId = null;
    folderListing = null;
    loadingFolder = false;
    loadingMoreFolder = false;
    folderError = '';
    activePolicyRevision = undefined;
    folderRequestSeq += 1;
    fileOffers = [];
    requestedDownloadIds.clear();
    for (const ctrl of uploadControllers.values()) ctrl.abort('session-closed');
    uploadControllers.clear();
    for (const url of objectUrls) {
      try {
        URL.revokeObjectURL(url);
      } catch {
        // Ignore cleanup failures.
      }
    }
    objectUrls.clear();
    transfers = [];
  }

  function openConfirmDialog(kind: 'restart' | 'end' | 'share-desktop', presentationId: string | null = null) {
    releaseLocalInput(true);
    confirmAttachmentId = activeAttachmentId;
    pendingPresentationId = presentationId;
    confirmDialog = kind;
  }

  function closeConfirmDialog() {
    confirmDialog = null;
    confirmAttachmentId = 0;
    pendingPresentationId = null;
  }

  function teardownSession(options?: { clearNotice?: boolean; invalidateToken?: boolean }) {
    if (options?.invalidateToken !== false) {
      invalidateAttachment('teardown');
    }
    clearTimeout(expiryTimer);
    expiryTimer = undefined;
    clearTimeout(statsTimer);
    statsTimer = undefined;
    clearTimeout(barTimer);
    barTimer = undefined;
    statsLook = null;
    stats = null;
    closeConfirmDialog();
    applyingDisplay = false;
    displayError = '';
    switchingPresentation = false;
    controlReady = false;
    transportSuspended = false;
    audioBlocked = false;
    if (options?.clearNotice !== false) {
      notice = '';
      spoken = '';
    }
    cursor.reset();
    surfaceInput.reset();
    exitPointerLock();
    pointerLocked = false;
    pointerLockPref = false;
    surfaceFocused = false;
    hasDedicatedAudioTrack = false;
    activeVideoStream = null;
    activeAudioStream = null;
    activeDrawer = null;
    clearDrawerData();
    indicators = {
      microphoneActive: false,
      recordingActive: false,
      sharingDesktop: false,
      viewerCount: 0,
      inputCaptured: false,
    };
    if (video) video.srcObject = null;
    if (audioEl) audioEl.srcObject = null;
    paused = false;
    if (typeof document !== 'undefined' && document.fullscreenElement) {
      void document.exitFullscreen?.().catch(() => {});
    }
  }

  async function loadSharesAndInitialListing(myId: number, mySignal: AbortSignal | null) {
    const activeStream = stream;
    if (!activeStream || !isAttachmentCurrent(myId, mySignal)) return;
    const canRead = Boolean(effectiveCaps?.filesRead);
    const canWrite = Boolean(effectiveCaps?.filesWrite);
    if (!canRead && !canWrite) return;

    folderError = '';
    try {
      const result = await activeStream.listSharedFolders({ signal: mySignal ?? undefined });
      if (!isAttachmentCurrent(myId, mySignal) || stream !== activeStream) return;
      sharedFolders = result.folders;
      if (result.policyRevision !== undefined) {
        activePolicyRevision = result.policyRevision;
      }
      if (activeShareId === null || !result.folders.some((f) => f.id === activeShareId)) {
        activeShareId = result.folders[0]?.id ?? null;
      }
      if (canRead && activeShareId !== null) {
        await fetchFolderPage(myId, mySignal, activeShareId, '');
      } else {
        folderListing = null;
        loadingFolder = false;
        loadingMoreFolder = false;
      }
    } catch (error) {
      if (!isAttachmentCurrent(myId, mySignal)) return;
      loadingFolder = false;
      loadingMoreFolder = false;
      const msg = error instanceof Error ? error.message : String(error);
      folderError = neutral(msg);
    }
  }

  async function fetchFolderPage(
    myId: number,
    mySignal: AbortSignal | null,
    shareId: number,
    path: string,
    cursorToken?: string,
  ) {
    const activeStream = stream;
    if (!activeStream || !effectiveCaps?.filesRead || !isAttachmentCurrent(myId, mySignal)) return;
    const reqSeq = ++folderRequestSeq;
    const reqPolicyRev = activePolicyRevision;
    folderError = '';
    if (cursorToken) {
      loadingMoreFolder = true;
    } else {
      loadingFolder = true;
    }
    try {
      const page = await activeStream.browseSharedFolder(shareId, path, cursorToken, {
        signal: mySignal ?? undefined,
        policyRevision: reqPolicyRev,
      });
      if (
        !isAttachmentCurrent(myId, mySignal) ||
        stream !== activeStream ||
        reqSeq !== folderRequestSeq ||
        activePolicyRevision !== reqPolicyRev ||
        page.shareId !== shareId ||
        page.path !== path
      ) {
        return;
      }
      if (cursorToken && folderListing && folderListing.shareId === shareId && folderListing.path === path) {
        const seen = new Set(folderListing.entries.map((entry) => entry.path));
        const merged = [...folderListing.entries];
        for (const entry of page.entries) {
          if (merged.length >= MAX_FOLDER_ENTRIES) break;
          if (!seen.has(entry.path)) {
            seen.add(entry.path);
            merged.push(entry);
          }
        }
        folderListing = {
          shareId: page.shareId,
          path: page.path,
          entries: merged,
          nextCursor: merged.length >= MAX_FOLDER_ENTRIES ? undefined : page.nextCursor,
        };
      } else {
        folderListing = page;
      }
    } catch (error) {
      if (!isAttachmentCurrent(myId, mySignal) || reqSeq !== folderRequestSeq) return;
      const isPolicyChanged = error instanceof SignallingError && error.code === 'policy-changed';
      const msg = error instanceof Error ? error.message : String(error);
      folderError = neutral(msg);
      if (isPolicyChanged) {
        folderListing = null;
        void loadSharesAndInitialListing(myId, mySignal);
      }
    } finally {
      if (isAttachmentCurrent(myId, mySignal) && reqSeq === folderRequestSeq) {
        loadingFolder = false;
        loadingMoreFolder = false;
      }
    }
  }

  function toggleDrawer(target: Exclude<WorkDrawer, null>) {
    if (activeDrawer === target) {
      activeDrawer = null;
      wakeToolbar();
      return;
    }
    releaseLocalInput(true);
    activeDrawer = target;
    if (target === 'display') {
      displayError = '';
    } else if (target === 'clipboard') {
      clipboardUnread = false;
    } else if (target === 'files' && stream) {
      if (controlReady) {
        void loadSharesAndInitialListing(activeAttachmentId, activeAttachmentSignal);
      } else {
        folderError = 'Not ready yet. Give it a moment.';
      }
    }
    wakeToolbar();
  }

  function startStatsPolling(myId: number, mySignal: AbortSignal) {
    clearTimeout(statsTimer);
    statsLook = null;
    const sample = () => {
      if (!stream || phase !== 'streaming' || !isAttachmentCurrent(myId, mySignal)) return;
      if (typeof document !== 'undefined' && document.hidden) {
        statsLook = null;
        statsTimer = setTimeout(sample, STATS_INTERVAL_MS);
        return;
      }
      const active = stream;
      void active.getStats().then((report) => {
        if (stream !== active || phase !== 'streaming' || !isAttachmentCurrent(myId, mySignal)) return;
        if (report) {
          const result = readStats(report, statsLook, performance.now());
          statsLook = result.look;
          stats = result.stats;
        }
        statsTimer = setTimeout(sample, STATS_INTERVAL_MS);
      });
    };
    statsTimer = setTimeout(sample, STATS_INTERVAL_MS);
  }

  // The host advertises its setup here and checks the physical keyboard at consent.
  $effect(() => {
    if (!linuxHost || phase !== 'auth') return;
    let current = true;
    offerControl = false;
    void offersWorkControl().then((allowed) => { if (current) offerControl = allowed; });
    return () => { current = false; };
  });

  async function handleAuthorize(request: WorkAuthRequest) {
    authError = '';
    authBusy = true;
    ending = null;
    notice = '';
    let issued: WorkAuthGrant;
    try {
      if (linuxHost && request.requestedRole === 'controller' && !offerControl) {
        throw new Error('Control is unavailable. You can still watch.');
      }
      issued = await authorizeWorkSession(request);
    } catch (error) {
      authError = error instanceof Error ? error.message : String(error);
      phase = 'auth';
      authBusy = false;
      return;
    }
    authBusy = false;
    grant = issued;
    sharedFolders = issued.sharedFolders ?? [];
    activeShareId = sharedFolders[0]?.id ?? null;
    code = '';
    await attachWorkstation(issued);
  }

  function handleClipboardTextReceived(myId: number, mySignal: AbortSignal, text: string) {
    if (!isAttachmentCurrent(myId, mySignal) || !effectiveCaps?.clipboardRead) return;
    receivedClipboardText = text;
    clipboardStatus = '';
    if (activeDrawer !== 'clipboard') clipboardUnread = true;
    tell('clipboard', 'Text from the workstation is in Clipboard.');
  }

  function handleClipboardImageReceived(myId: number, mySignal: AbortSignal, image: WorkClipboardImage) {
    if (!isAttachmentCurrent(myId, mySignal) || !effectiveCaps?.clipboardRead || !effectiveCaps.clipboardImage) return;
    receivedClipboardImage = image;
    clipboardStatus = '';
    if (activeDrawer !== 'clipboard') clipboardUnread = true;
    tell('clipboard', 'A picture from the workstation is in Clipboard.');
  }

  function upsertTransfer(record: WorkTransferRecord) {
    const index = transfers.findIndex((item) => item.transferId === record.transferId);
    if (index >= 0) {
      const prev = transfers[index]!;
      const nextRecord = { ...prev, ...record };
      if (prev.downloadUrl && nextRecord.downloadUrl && prev.downloadUrl !== nextRecord.downloadUrl) {
        revokeObjectUrl(prev.downloadUrl);
      }
      transfers[index] = nextRecord;
    } else {
      const combined = [record, ...transfers];
      if (combined.length > MAX_TRANSFER_HISTORY) {
        for (const evicted of combined.slice(MAX_TRANSFER_HISTORY)) {
          revokeObjectUrl(evicted.downloadUrl);
        }
      }
      transfers = combined.slice(0, MAX_TRANSFER_HISTORY);
    }
  }

  function handleHostFileOffer(myId: number, mySignal: AbortSignal, offer: WorkFileOffer) {
    if (!isAttachmentCurrent(myId, mySignal) || !effectiveCaps?.filesRead || !effectiveCaps?.clipboardRead) return;
    if (fileOffers.some((existing) => existing.transferId === offer.transferId)) {
      return;
    }
    fileOffers = [offer, ...fileOffers].slice(0, 16);
    const first = offer.files[0];
    const summary = offer.files.length === 1 && first ? `"${first.name}"` : `${offer.files.length} files`;
    tell('files', `The PC offers ${summary}. Open Files to take it.`, true);
  }

  function handleFileTransferUpdate(myId: number, mySignal: AbortSignal, update: WorkFileTransferUpdate) {
    if (!isAttachmentCurrent(myId, mySignal)) return;
    if (!effectiveCaps?.filesRead && !effectiveCaps?.filesWrite) return;
    const existing = transfers.find((item) => item.transferId === update.transferId);
    const isRequestedDownload = requestedDownloadIds.has(update.transferId);
    if (!existing && !isRequestedDownload) {
      return;
    }
    // H1: Terminal transfer states (failed/cancelled/rejected/completed) are sticky —
    // late or generic updates can never revive a timed-out or failed upload to completed.
    if (
      existing &&
      (existing.state === 'failed' ||
        existing.state === 'cancelled' ||
        existing.state === 'rejected' ||
        existing.state === 'completed')
    ) {
      return;
    }
    const direction = existing?.direction ?? (update.transferId.startsWith('wf-') ? 'upload' : 'download');
    if (update.state === 'completed') {
      if (direction === 'upload') {
        if (!uploadControllers.has(update.transferId) || existing?.state !== 'verifying') {
          return;
        }
      } else if (!isRequestedDownload || existing?.state !== 'verifying') {
        return;
      }
    }
    if (update.state === 'failed' || update.state === 'cancelled' || update.state === 'rejected') {
      requestedDownloadIds.delete(update.transferId);
    }
    const name = update.name ?? existing?.name ?? 'file';
    upsertTransfer({
      transferId: update.transferId,
      direction,
      name,
      state: update.state,
      bytesTransferred: update.bytesTransferred ?? existing?.bytesTransferred ?? 0,
      totalBytes: update.totalBytes ?? existing?.totalBytes ?? 0,
      message: update.message,
      downloadUrl: existing?.downloadUrl,
    });
    const label = `"${name}"`;
    switch (update.state) {
      case 'completed':
        tell('files', `${label} is done.`);
        break;
      case 'verifying':
        tell('files', update.message || `Checking ${label}…`);
        break;
      case 'rejected':
        tell('files', update.message || `The PC refused ${label}.`, true);
        break;
      case 'failed':
        tell('files', update.message || `${label} could not be moved.`, true);
        break;
      case 'cancelled':
        tell('files', update.message || `${label} was cancelled.`);
        break;
      case 'accepted':
      case 'in_progress':
        if (update.bytesTransferred !== undefined && update.totalBytes && update.totalBytes > 0) {
          const pct = Math.min(100, Math.round((update.bytesTransferred / update.totalBytes) * 100));
          tell('files', `Moving ${label}: ${pct}%`);
        } else if (update.message) {
          tell('files', update.message);
        }
        break;
      case 'offered':
        if (update.message) tell('files', update.message);
        break;
    }
  }

  function handleFileDownloaded(myId: number, mySignal: AbortSignal, file: WorkFileDownloaded) {
    if (!isAttachmentCurrent(myId, mySignal) || !effectiveCaps?.filesRead) return;
    // B3 defense-in-depth: never publish or save an unrequested download.
    if (!requestedDownloadIds.has(file.transferId)) return;
    requestedDownloadIds.delete(file.transferId);

    let downloadUrl: string | undefined;
    if (typeof Blob !== 'undefined' && typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function') {
      const blob = new Blob([file.bytes], { type: file.mime });
      downloadUrl = URL.createObjectURL(blob);
      objectUrls.add(downloadUrl);
      if (typeof document !== 'undefined') {
        const anchor = document.createElement('a');
        anchor.href = downloadUrl;
        anchor.download = file.name;
        anchor.click();
      }
    }
    upsertTransfer({
      transferId: file.transferId,
      direction: 'download',
      name: file.name,
      state: 'completed',
      bytesTransferred: file.totalBytes,
      totalBytes: file.totalBytes,
      downloadUrl,
    });
    tell('files', `Downloaded "${file.name}".`);
  }

  async function attachWorkstation(issued: WorkAuthGrant) {
    connectController?.abort('cancelled');
    stream?.teardown();
    stream = null;
    teardownSession({ clearNotice: true, invalidateToken: true });
    grant = issued;
    sharedFolders = issued.sharedFolders ?? [];
    activeShareId = sharedFolders[0]?.id ?? null;

    const { id: myId, signal: mySignal } = beginAttachment();
    const controller = new AbortController();
    connectController = controller;
    const onAttachmentAbort = () => controller.abort('attachment-closed');
    mySignal.addEventListener('abort', onAttachmentAbort, { once: true });

    const waitingApproval = issued.approvalPending;
    phase = waitingApproval ? 'approving' : 'connecting';
    connectionState = waitingApproval ? 'approving' : 'connecting';
    try {
      const live = await WorkStream.connect(
        issued,
        {
          onMedia: (media) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            activeVideoStream = media;
            if (video && video.srcObject !== media) {
              video.srcObject = media;
            }
          },
          onAudioStream: (audioMedia) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            hasDedicatedAudioTrack = true;
            activeAudioStream = audioMedia;
            if (audioEl && audioEl.srcObject !== audioMedia) {
              audioEl.srcObject = audioMedia;
            }
          },
          onStateChange: (state) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            connectionState = state;
          },
          onControlReady: (ready) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            controlReady = ready;
            if (ready && activeDrawer === 'files') {
              void loadSharesAndInitialListing(myId, mySignal);
            }
          },
          onTransportSuspended: (suspended) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            transportSuspended = suspended;
            if (suspended) {
              exitPointerLock();
              pointerLocked = false;
              surfaceInput.resetButtons();
              surfaceFocused = false;
              surface?.blur();
              notice = '';
            } else {
              // H4: Reconcile DOM focus on transport recovery so indicator and forwarding always agree.
              surfaceFocused = Boolean(surface && document.activeElement === surface);
              say('You’re connected again.');
            }
          },
          onApproved: (patch) => {
            if (connectController !== controller || !isAttachmentCurrent(myId, mySignal)) return;
            if (grant) grant = { ...grant, ...patch };
            if (phase === 'approving') {
              phase = 'connecting';
              connectionState = 'connecting';
            }
          },
          onGrantUpdated: (patch) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            if (grant) grant = { ...grant, ...patch };
          },
          onAudienceUpdated: (audience: WorkAudienceMember[]) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            if (grant) grant = { ...grant, audience };
          },
          onIndicatorsUpdated: (patch) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            indicators = { ...indicators, ...patch };
          },
          onCursor: (data) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            cursor.apply(data);
          },
          onClipboardText: (text) => handleClipboardTextReceived(myId, mySignal, text),
          onClipboardImage: (image) => handleClipboardImageReceived(myId, mySignal, image),
          onSharedFoldersUpdated: (folders, policyRevision) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            const revChanged = policyRevision !== undefined && activePolicyRevision !== undefined && policyRevision !== activePolicyRevision;
            if (policyRevision !== undefined) activePolicyRevision = policyRevision;
            sharedFolders = folders;
            if (activeShareId === null || !folders.some((f) => f.id === activeShareId)) {
              activeShareId = folders[0]?.id ?? null;
              folderListing = null;
            } else if (revChanged) {
              folderListing = null;
            }
          },
          onFileOffer: (offer) => handleHostFileOffer(myId, mySignal, offer),
          onFileTransferUpdate: (update) => handleFileTransferUpdate(myId, mySignal, update),
          onFileDownloaded: (file) => handleFileDownloaded(myId, mySignal, file),
          onWorkError: ({ message, policyChanged }) => {
            if (!isAttachmentCurrent(myId, mySignal)) return;
            if (policyChanged) {
              fileOffers = [];
              folderListing = null;
              loadingFolder = false;
              loadingMoreFolder = false;
              folderError = message;
              if (activeDrawer === 'files') {
                void loadSharesAndInitialListing(myId, mySignal);
              }
            }
            say(message, true);
          },
          onEnded: (why) => {
            if (myId !== activeAttachmentId) return;
            stream = null;
            teardownSession({ clearNotice: true, invalidateToken: true });
            grant = null;
            ending = why;
            connectionState = 'disconnected';
            phase = why.workstationPreserved ? 'disconnected' : 'ended';
          },
        },
        workSignalUrl(location),
        { signal: controller.signal },
      );
      if (connectController !== controller || !isAttachmentCurrent(myId, mySignal)) {
        live.teardown();
        return;
      }
      connectController = null;
      stream = live;
      // B1: Ensure streams captured synchronously before connect resolved are preserved for mount binding.
      if (!activeVideoStream) activeVideoStream = live.getVideoStream();
      if (live.hasAudioTrack()) {
        hasDedicatedAudioTrack = true;
        if (!activeAudioStream) activeAudioStream = live.getAudioStream();
      }
      controlReady = live.isControlReady();
      connectionState = 'connected';
      phase = 'streaming';
      syncAudioElements();
      wakeToolbar();
      startStatsPolling(myId, mySignal);
      await tick();
      if (!isAttachmentCurrent(myId, mySignal)) return;
      if (canControl) surface?.focus();
    } catch (error) {
      if (connectController === controller) {
        connectController = null;
      }
      if (controller.signal.aborted || myId !== activeAttachmentId) {
        return;
      }
      const wasApproving = phase === 'approving';
      teardownSession({ clearNotice: true, invalidateToken: true });
      stream = null;
      const errCode = error instanceof SignallingError ? error.code : 'connection-lost';
      const errMsg = error instanceof Error ? error.message : String(error);
      const resolvedEnding = describeWorkEnding(errCode, errMsg);
      grant = null;
      if (wasApproving && (errCode === 'approval-expired' || errCode === 'expired-grant')) {
        ending = null;
        authError = `${resolvedEnding.message} ${resolvedEnding.recoveryStep}`;
        connectionState = 'disconnected';
        phase = 'auth';
      } else {
        ending = resolvedEnding;
        connectionState = 'failed';
        phase = resolvedEnding.workstationPreserved ? 'disconnected' : 'ended';
      }
    } finally {
      mySignal.removeEventListener('abort', onAttachmentAbort);
    }
  }

  function handleCancelConnect() {
    invalidateAttachment('cancelled');
    connectController?.abort('cancelled');
    connectController = null;
    stream?.teardown();
    stream = null;
    teardownSession({ clearNotice: true, invalidateToken: false });
    grant = null;
    ending = null;
    authError = '';
    phase = 'auth';
    connectionState = 'disconnected';
  }

  function handleDisconnect() {
    invalidateAttachment('disconnected');
    const activeStream = stream;
    stream = null;
    activeStream?.disconnect();
    teardownSession({ clearNotice: true, invalidateToken: false });
    grant = null;
    connectionState = 'disconnected';
    ending = describeWorkEnding('disconnected');
    phase = 'disconnected';
  }

  function handleRetryStream() {
    // Work WebRTC uses a single-use grant token: when the WebSocket is live, request a fresh
    // keyframe and refresh video playback softly instead of tearing down and replaying the grant.
    if (stream?.isSignallingLive()) {
      const requested = stream.requestKeyframe();
      if (video && activeVideoStream) {
        if (video.srcObject !== activeVideoStream) {
          video.srcObject = activeVideoStream;
        }
        const attempt = video.play();
        if (attempt && typeof attempt.then === 'function') {
          void attempt.then(
            () => {
              paused = false;
            },
            () => {
              paused = true;
            },
          );
        }
      }
      say(requested
        ? 'Asked the PC for a fresh picture.'
        : 'Still reconnecting. If the picture does not come back, use a new code.');
      return;
    }
    // Re-authorize: a used code never opens a second connection.
    invalidateAttachment('reauthorize-required');
    stream?.teardown();
    stream = null;
    teardownSession({ clearNotice: true, invalidateToken: false });
    grant = null;
    connectionState = 'disconnected';
    ending = describeWorkEnding('connection-lost');
    phase = 'disconnected';
  }

  function handleResetDisplay() {
    if (!activeDisplay || grant?.role !== 'controller') return;
    void handleConfigureDisplay({
      displayId: activeDisplay.id,
      width: activeDisplay.width,
      height: activeDisplay.height,
      scalePercent: activeDisplay.scalePercent ?? 100,
      orientation: activeDisplay.orientation ?? 0,
    });
  }

  async function handleConfirmRestart() {
    if (!isAttachmentCurrent(confirmAttachmentId, activeAttachmentSignal)) {
      closeConfirmDialog();
      return;
    }
    const activeStream = stream;
    invalidateAttachment('restart-requested');
    stream = null;
    teardownSession({ clearNotice: true, invalidateToken: false });
    grant = null;
    connectionState = 'disconnected';
    ending = describeWorkEnding('restart-unconfirmed');
    phase = 'disconnected';
    if (!activeStream) return;
    const result = await activeStream.restartWorkstation();
    if (phase !== 'disconnected') return;
    if (result.confirmed) {
      ending = describeWorkEnding('workstation-restarting');
      phase = 'ended';
    } else if (result.rejected) {
      ending = describeWorkEnding(
        'disconnected',
        result.message || 'The PC refused the restart. This browser is disconnected.',
      );
      phase = 'disconnected';
    } else {
      ending = describeWorkEnding('restart-unconfirmed');
      phase = 'disconnected';
    }
  }

  async function handleConfirmEnd() {
    if (!isAttachmentCurrent(confirmAttachmentId, activeAttachmentSignal)) {
      closeConfirmDialog();
      return;
    }
    const activeStream = stream;
    invalidateAttachment('end-requested');
    stream = null;
    teardownSession({ clearNotice: true, invalidateToken: false });
    grant = null;
    connectionState = 'disconnected';
    ending = describeWorkEnding('end-unconfirmed');
    phase = 'disconnected';
    if (!activeStream) return;
    const result = await activeStream.endWorkstation();
    if (phase !== 'disconnected') return;
    if (result.confirmed) {
      ending = describeWorkEnding('workstation-ended');
      phase = 'ended';
    } else if (result.rejected) {
      ending = describeWorkEnding(
        'disconnected',
        result.message || 'The PC refused to end the workstation. This browser is disconnected.',
      );
      phase = 'disconnected';
    } else {
      ending = describeWorkEnding('end-unconfirmed');
      phase = 'disconnected';
    }
  }

  async function handleSwitchDisplay(displayId: string) {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    const activeStream = stream;
    if (!activeStream || !isAttachmentCurrent(myId, mySignal)) return;
    try {
      const confirmed = await activeStream.switchDisplay(displayId);
      if (!isAttachmentCurrent(myId, mySignal)) return;
      if (grant) {
        grant = { ...grant, activeDisplayId: confirmed.displayId, displays: confirmed.displays };
      }
      const label = confirmed.displays.find((d) => d.id === confirmed.displayId)?.label ?? confirmed.displayId;
      say(`Now showing ${label}.`);
    } catch (error) {
      if (!isAttachmentCurrent(myId, mySignal)) return;
      say(error instanceof Error ? error.message : String(error), true);
    }
  }

  async function handleConfigureDisplay(config: WorkDisplayConfig) {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    const activeStream = stream;
    if (!activeStream || !isAttachmentCurrent(myId, mySignal)) return;
    applyingDisplay = true;
    displayError = '';
    try {
      const confirmed = await activeStream.configureDisplay(config);
      if (!isAttachmentCurrent(myId, mySignal)) return;
      if (grant) {
        grant = {
          ...grant,
          activeDisplayId: confirmed.displayId,
          displays: confirmed.displays,
        };
      }
      const updated = confirmed.displays.find((d) => d.id === confirmed.displayId);
      activeDrawer = null;
      say(updated
        ? `The display is now ${updated.width}×${updated.height} at ${updated.scalePercent ?? config.scalePercent}%.`
        : `The display is now ${config.width}×${config.height} at ${config.scalePercent}%.`);
    } catch (error) {
      if (!isAttachmentCurrent(myId, mySignal)) return;
      displayError = error instanceof Error ? error.message : String(error);
      // The panel shows it; without the panel (Reset display) it is a notice.
      tell('display', displayError, true);
    } finally {
      if (isAttachmentCurrent(myId, mySignal)) {
        applyingDisplay = false;
      }
    }
  }

  function handleSwitchPresentation(presentationId: string) {
    if (!grant || switchingPresentation) return;
    if (presentationId === grant.activePresentationId) return;
    const target = grant.presentations.find((p) => p.id === presentationId);
    const isDesktop = presentationId === 'desktop' || target?.kind === 'desktop';
    if (isDesktop && !activePresentationIsDesktop) {
      openConfirmDialog('share-desktop', presentationId);
      return;
    }
    void commitPresentation(presentationId, {});
  }

  /** The answer to "Show the whole desktop?", for the visit that asked it. */
  function confirmDesktop(options: { disconnectViewers?: boolean; reauthorizeViewers?: string[] }) {
    if (!isAttachmentCurrent(confirmAttachmentId, activeAttachmentSignal)) {
      closeConfirmDialog();
      return;
    }
    const nextId = pendingPresentationId;
    closeConfirmDialog();
    if (nextId) void commitPresentation(nextId, options);
  }

  async function commitPresentation(
    presentationId: string,
    options: { disconnectViewers?: boolean; reauthorizeViewers?: string[] },
  ) {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    const activeStream = stream;
    if (!activeStream || !isAttachmentCurrent(myId, mySignal)) return;
    if (linuxHost) releaseLocalInput(true);
    switchingPresentation = true;
    try {
      const confirmedId = await activeStream.switchPresentation(presentationId, options);
      if (!isAttachmentCurrent(myId, mySignal)) return;
      if (grant) {
        grant = { ...grant, activePresentationId: confirmedId };
      }
      const label = grant?.presentations.find((p) => p.id === confirmedId)?.label ?? confirmedId;
      say(`Now showing ${label}.`);
    } catch (error) {
      if (!isAttachmentCurrent(myId, mySignal)) return;
      say(error instanceof Error ? error.message : String(error), true);
    } finally {
      if (isAttachmentCurrent(myId, mySignal)) {
        switchingPresentation = false;
      }
    }
  }

  function handleToggleMute() {
    if (!effectiveCaps?.playback) return;
    muted = !muted;
    syncAudioElements();
    if (!muted && volume > 0) {
      tryResumeAudioPlayback();
    }
  }

  function handleVolumeChange(nextVolume: number) {
    if (!effectiveCaps?.playback) return;
    const clamped = Math.max(0, Math.min(1, nextVolume));
    volume = clamped;
    if (clamped > 0 && muted) muted = false;
    else if (clamped === 0) muted = true;
    syncAudioElements();
    if (clamped > 0 && !muted) {
      tryResumeAudioPlayback();
    }
  }

  function handleToggleMic() {
    if (!effectiveCaps?.microphone) return;
    const next = !indicators.microphoneActive;
    stream?.setMicrophoneEnabled(next);
  }

  async function handleSendClipboardText(text: string): Promise<void> {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    const activeStream = stream;
    if (!effectiveCaps?.clipboardWrite || !activeStream || !isAttachmentCurrent(myId, mySignal)) {
      throw new SignallingError('Clipboard writes are not available in this workstation session.', 'clipboard-write-denied');
    }
    await activeStream.sendClipboardText(text, { signal: mySignal ?? undefined });
    if (!isAttachmentCurrent(myId, mySignal)) return;
    clipboardStatus = '';
    tell('clipboard', 'Sent the text to the workstation.');
  }

  async function handleSendClipboardImage(mime: string, bytes: Uint8Array): Promise<void> {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    const activeStream = stream;
    if (!effectiveCaps?.clipboardWrite || !effectiveCaps.clipboardImage || !activeStream || !isAttachmentCurrent(myId, mySignal)) {
      throw new SignallingError('Clipboard image writes are not available in this workstation session.', 'clipboard-write-denied');
    }
    await activeStream.sendClipboardImage(mime, bytes, { signal: mySignal ?? undefined });
    if (!isAttachmentCurrent(myId, mySignal)) return;
    clipboardStatus = '';
    tell('clipboard', 'Sent the picture to the workstation.');
  }

  async function handleRequestClipboardText(): Promise<void> {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    const activeStream = stream;
    if (!effectiveCaps?.clipboardRead || !activeStream || !isAttachmentCurrent(myId, mySignal)) {
      throw new SignallingError('Clipboard reads are not available in this workstation session.', 'clipboard-read-denied');
    }
    clipboardStatus = 'Asking for the text…';
    await activeStream.requestClipboardText({ signal: mySignal ?? undefined });
  }

  async function handleRequestClipboardImage(): Promise<void> {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    const activeStream = stream;
    if (!effectiveCaps?.clipboardRead || !effectiveCaps.clipboardImage || !activeStream || !isAttachmentCurrent(myId, mySignal)) {
      throw new SignallingError('Clipboard image reads are not available in this workstation session.', 'clipboard-read-denied');
    }
    clipboardStatus = 'Asking for the picture…';
    await activeStream.requestClipboardImage({ signal: mySignal ?? undefined });
  }

  function handleSelectShare(shareId: number) {
    activeShareId = shareId;
    folderListing = null;
    folderError = '';
    if (stream && effectiveCaps?.filesRead) {
      void fetchFolderPage(activeAttachmentId, activeAttachmentSignal, shareId, '');
    }
  }

  function handleBrowseFolder(shareId: number, path: string) {
    activeShareId = shareId;
    if (stream && effectiveCaps?.filesRead) {
      void fetchFolderPage(activeAttachmentId, activeAttachmentSignal, shareId, path);
    }
  }

  function handleLoadMoreFolder(shareId: number, path: string, cursorToken: string) {
    if (!stream || !effectiveCaps?.filesRead || loadingMoreFolder) return;
    void fetchFolderPage(activeAttachmentId, activeAttachmentSignal, shareId, path, cursorToken);
  }

  function handleRefreshFiles() {
    if (!stream) return;
    void loadSharesAndInitialListing(activeAttachmentId, activeAttachmentSignal);
  }

  function handleDownloadEntry(shareId: number, entry: WorkFolderEntry) {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    if (!effectiveCaps?.filesRead || !stream || !isAttachmentCurrent(myId, mySignal)) return;
    try {
      const transferId = stream.requestFileDownload(shareId, entry.path, entry.name);
      requestedDownloadIds.add(transferId);
      upsertTransfer({
        transferId,
        direction: 'download',
        name: entry.name,
        state: 'in_progress',
        bytesTransferred: 0,
        totalBytes: entry.size,
      });
      tell('files', `Downloading "${entry.name}"…`);
    } catch (error) {
      say(error instanceof Error ? error.message : String(error), true);
    }
  }

  function handleAcceptOffer(offer: WorkFileOffer) {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    if (
      !effectiveCaps?.filesRead ||
      !effectiveCaps?.clipboardRead ||
      !stream ||
      !isAttachmentCurrent(myId, mySignal)
    ) {
      return;
    }
    requestedDownloadIds.add(offer.transferId);
    const label = offer.files.length === 1 && offer.files[0] ? offer.files[0].name : `${offer.files.length} files`;
    try {
      stream.acceptFileOffer(offer.transferId);
    } catch (error) {
      requestedDownloadIds.delete(offer.transferId);
      say(error instanceof Error ? error.message : String(error), true);
      return;
    }
    fileOffers = fileOffers.filter((item) => item.transferId !== offer.transferId);
    upsertTransfer({
      transferId: offer.transferId,
      direction: 'download',
      name: label,
      state: 'accepted',
      bytesTransferred: 0,
      totalBytes: offer.totalBytes,
    });
  }

  function handleDeclineOffer(offer: WorkFileOffer) {
    stream?.declineFileOffer(offer.transferId);
    fileOffers = fileOffers.filter((item) => item.transferId !== offer.transferId);
  }

  function handleCancelTransfer(transferId: string) {
    uploadControllers.get(transferId)?.abort('transfer-cancelled');
    uploadControllers.delete(transferId);
    requestedDownloadIds.delete(transferId);
    stream?.cancelFileTransfer(transferId);
    const existing = transfers.find((item) => item.transferId === transferId);
    if (existing) {
      upsertTransfer({ ...existing, state: 'cancelled', message: undefined });
    }
  }

  async function uploadSingleFile(
    myId: number,
    mySignal: AbortSignal | null,
    activeStream: WorkStream,
    file: File,
    shareId: number | null,
    path: string,
    batch: string,
  ): Promise<boolean> {
    if (!isAttachmentCurrent(myId, mySignal) || stream !== activeStream || !effectiveCaps?.filesWrite || !grant) {
      return false;
    }
    const displayName = neutral(file.name);
    const transferId = `wf-${grant.generation}-${++localTransferSeq}`;
    const controller = new AbortController();
    const onAttachmentAbort = () => controller.abort('attachment-closed');
    mySignal?.addEventListener('abort', onAttachmentAbort, { once: true });
    uploadControllers.set(transferId, controller);
    upsertTransfer({
      transferId,
      direction: 'upload',
      name: displayName,
      state: 'in_progress',
      bytesTransferred: 0,
      totalBytes: file.size,
    });
    tell('files', `Uploading "${displayName}"…`);
    try {
      const result = await activeStream.sendFile(
        file,
        (progress) => {
          if (!isAttachmentCurrent(myId, mySignal) || stream !== activeStream) return;
          upsertTransfer({
            transferId,
            direction: 'upload',
            name: displayName,
            state: progress.state,
            bytesTransferred: progress.bytesTransferred ?? 0,
            totalBytes: progress.totalBytes ?? file.size,
            message: progress.message,
          });
          if (progress.state === 'verifying') {
            tell('files', `Checking "${displayName}"…`);
          } else if (progress.totalBytes && progress.totalBytes > 0) {
            const pct = Math.min(100, Math.round(((progress.bytesTransferred ?? 0) / progress.totalBytes) * 100));
            tell('files', `Uploading "${displayName}": ${pct}%`);
          }
        },
        undefined,
        {
          transferId,
          signal: controller.signal,
          ...(shareId !== null ? { shareId, path } : { batch }),
        },
      );
      if (!isAttachmentCurrent(myId, mySignal) || stream !== activeStream) return false;
      upsertTransfer({
        transferId,
        direction: 'upload',
        name: neutral(result.name),
        state: 'completed',
        bytesTransferred: result.totalBytes,
        totalBytes: result.totalBytes,
        message:
          result.clipboard === false && result.folder
            ? `The workstation’s clipboard did not take it. Find it there in ${result.folder}.`
            : undefined,
      });
      tell(
        'files',
        result.clipboard
          ? `"${neutral(result.name)}" is on the workstation’s clipboard.`
          : `"${neutral(result.name)}" is saved on the workstation.`,
      );
      return true;
    } catch (error) {
      if (!isAttachmentCurrent(myId, mySignal) || stream !== activeStream) return false;
      const cancelled = error instanceof SignallingError && error.code === 'transfer-cancelled';
      const msg = error instanceof Error ? error.message : String(error);
      upsertTransfer({
        transferId,
        direction: 'upload',
        name: displayName,
        state: cancelled ? 'cancelled' : 'failed',
        bytesTransferred: transfers.find((t) => t.transferId === transferId)?.bytesTransferred ?? 0,
        totalBytes: file.size,
        message: neutral(msg),
      });
      tell('files', cancelled ? `"${displayName}" was cancelled.` : `Could not upload "${displayName}": ${neutral(msg)}`, !cancelled);
      return true;
    } finally {
      mySignal?.removeEventListener('abort', onAttachmentAbort);
      uploadControllers.delete(transferId);
    }
  }

  async function handleUploadFiles(files: File[], shareId: number | null, path: string) {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    const activeStream = stream;
    const targetShare = shareId !== null ? (sharedFolders.find((f) => f.id === shareId) ?? null) : null;
    const destination = resolveWorkUploadDestination({
      filesWrite: Boolean(effectiveCaps?.filesWrite),
      clipboardWrite: Boolean(effectiveCaps?.clipboardWrite && grant?.permissions.clipboardWrite),
      activeShare: targetShare,
      path,
      hasWritableShare: sharedFolders.some((f) => !f.readOnly),
    });
    if (!activeStream || !destination.allowed || !isAttachmentCurrent(myId, mySignal)) {
      say(destination.allowed ? 'You may not upload files here.' : destination.reason, true);
      return;
    }
    const batch = `drop-${localTransferSeq + 1}`;
    for (const file of files) {
      if (!isAttachmentCurrent(myId, mySignal) || stream !== activeStream || phase !== 'streaming') {
        break;
      }
      const keepGoing = await uploadSingleFile(
        myId,
        mySignal,
        activeStream,
        file,
        destination.shareId,
        destination.path,
        batch,
      );
      if (!keepGoing) break;
    }
  }

  async function handleFileSelected(event: Event & { currentTarget: HTMLInputElement }) {
    const input = event.currentTarget;
    const files = input.files ? Array.from(input.files) : [];
    input.value = '';
    if (!files.length) return;
    await handleUploadFiles(files, activeShareId, folderListing?.path ?? '');
  }

  async function handleHandoff() {
    const myId = activeAttachmentId;
    const mySignal = activeAttachmentSignal;
    const activeStream = stream;
    if (!effectiveCaps?.handoff || !activeStream || !grant || !isAttachmentCurrent(myId, mySignal)) return;
    const role = grant.role;
    if (role === 'controller') {
      invalidateAttachment('handoff-requested');
      stream = null;
      teardownSession({ clearNotice: true, invalidateToken: false });
      grant = null;
      connectionState = 'disconnected';
      ending = describeWorkEnding('handoff-unconfirmed');
      phase = 'disconnected';
      const result = await activeStream.requestHandoff();
      if (phase !== 'disconnected') return;
      if (result.confirmed) {
        ending = describeWorkEnding(
          'disconnected',
          'Another device can continue now.',
        );
      } else if (result.rejected) {
        ending = describeWorkEnding(
          'disconnected',
          result.message || 'The PC refused to hand off control. This browser is disconnected.',
        );
      } else {
        ending = describeWorkEnding('handoff-unconfirmed');
      }
      return;
    }
    say('Asking for control…', true);
    const result = await activeStream.requestHandoff();
    if (!isAttachmentCurrent(myId, mySignal)) return;
    if (result.confirmed) {
      say('You’re in control.');
    } else if (result.rejected) {
      say(result.message || 'The PC refused to give you control.', true);
    } else {
      say('Asked for control. The PC has not answered yet.', true);
    }
  }

  function handleToggleFullscreen() {
    if (!browserCaps.fullscreen) return;
    if (document.fullscreenElement) {
      void document.exitFullscreen?.().catch(() => {});
    } else {
      void stage?.requestFullscreen?.().catch(() => {});
    }
  }

  function onGlobalKeyDown(event: KeyboardEvent) {
    if (phase !== 'streaming') return;
    if (isInputReleaseShortcut(event)) {
      event.preventDefault();
      event.stopPropagation();
      releaseLocalInput();
    }
  }

  function onSurfaceKey(event: KeyboardEvent, down: boolean) {
    if (down && isInputReleaseShortcut(event)) {
      event.preventDefault();
      releaseLocalInput();
      return;
    }
    if (!inputCaptured) return;
    surfaceInput.key(event, down);
  }

  function onSurfacePointerDown(event: PointerEvent) {
    if (
      phase !== 'streaming' ||
      transportSuspended ||
      !canControl ||
      confirmDialog !== null ||
      activeDrawer !== null
    ) {
      return;
    }
    if (surface && document.activeElement !== surface) {
      surface.focus();
    }
    surfaceFocused = Boolean(surface && document.activeElement === surface);
    if (inputCaptured) {
      surfaceInput.pointer(event);
    }
  }

  function onSurfaceFocus() {
    if (transportSuspended) {
      surfaceFocused = false;
      surface?.blur();
      return;
    }
    surfaceFocused = Boolean(surface && document.activeElement === surface);
  }

  function onSurfaceBlur() {
    surfaceFocused = false;
    releaseHeldInputOnly();
  }

  function onStagePointerMove(event: PointerEvent) {
    if (phase !== 'streaming') return;
    const top = stageRect.read()?.top ?? 0;
    if (event.clientY - top <= WAKE_BAND_PX) {
      wakeToolbar();
    }
  }

  function enforceGrantExpiry(currentTime = Date.now()) {
    const expiryCode = checkWorkGrantExpiry(phase, grant, currentTime);
    if (!expiryCode) return;
    const wasApproving = phase === 'approving';
    invalidateAttachment(expiryCode);
    connectController?.abort(expiryCode);
    connectController = null;
    if (stream) {
      stream.disconnect();
      stream = null;
    }
    teardownSession({ clearNotice: true, invalidateToken: false });
    grant = null;
    connectionState = 'disconnected';
    const expiryEnding = describeWorkEnding(expiryCode);
    if (wasApproving) {
      ending = null;
      authError = `${expiryEnding.message} ${expiryEnding.recoveryStep}`;
      phase = 'auth';
    } else {
      ending = expiryEnding;
      phase = 'disconnected';
    }
  }

  // H6: Schedule exact timeout at the authorization/approval deadline (no 1s polling lag).
  $effect(() => {
    clearTimeout(expiryTimer);
    expiryTimer = undefined;
    if (!grant || (phase !== 'approving' && phase !== 'connecting' && phase !== 'streaming')) {
      return;
    }
    const deadline =
      phase === 'approving' && grant.approvalExpiresAtMs !== null
        ? Math.min(grant.expiresAtMs, grant.approvalExpiresAtMs)
        : grant.expiresAtMs;
    const delay = deadline - Date.now();
    if (delay <= 0) {
      enforceGrantExpiry(Date.now());
      return;
    }
    expiryTimer = setTimeout(() => {
      const current = Date.now();
      now = current;
      enforceGrantExpiry(current);
    }, Math.min(delay, 2_147_483_647));
    return () => {
      clearTimeout(expiryTimer);
      expiryTimer = undefined;
    };
  });

  $effect(() => {
    enforceGrantExpiry(now);
  });

  onMount(() => {
    applyTheme(theme);
    browserCaps = detectBrowserCapabilities();
    const onFsChange = () => {
      fullscreen = Boolean(document.fullscreenElement);
    };
    const onPointerLockChange = () => surfaceInput.syncPointerLock();
    const onResize = () => syncCursor(new Event('resize'));
    const onWindowBlur = () => {
      if (phase !== 'streaming') return;
      surfaceFocused = false;
      surface?.blur();
      exitPointerLock();
      pointerLocked = false;
      releaseHeldInputOnly();
    };
    const onVisibilityChange = () => {
      if (document.hidden && phase === 'streaming') {
        surfaceFocused = false;
        surface?.blur();
        exitPointerLock();
        pointerLocked = false;
        releaseHeldInputOnly();
      }
    };
    document.addEventListener('fullscreenchange', onFsChange);
    document.addEventListener('pointerlockchange', onPointerLockChange);
    document.addEventListener('visibilitychange', onVisibilityChange);
    window.addEventListener('keydown', onGlobalKeyDown, true);
    window.addEventListener('blur', onWindowBlur);
    window.addEventListener('resize', onResize);

    clockTimer = setInterval(() => (now = Date.now()), 1000);

    return () => {
      document.removeEventListener('fullscreenchange', onFsChange);
      document.removeEventListener('pointerlockchange', onPointerLockChange);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      window.removeEventListener('keydown', onGlobalKeyDown, true);
      window.removeEventListener('blur', onWindowBlur);
      window.removeEventListener('resize', onResize);
      clearInterval(clockTimer);
    };
  });

  onDestroy(() => {
    invalidateAttachment('unmount');
    clearTimeout(barTimer);
    clearTimeout(statsTimer);
    clearTimeout(expiryTimer);
    clearInterval(clockTimer);
    clearDrawerData();
    connectController?.abort('cancelled');
    connectController = null;
    stream?.teardown();
    stream = null;
  });
</script>

<main class="work-root" class:streaming={phase === 'streaming'}>
  {#if phase !== 'streaming'}
    <div class="entry">
      <WorkAuthCard
        {phase}
        bind:code
        bind:deviceName
        bind:requestedRole
        {offerControl}
        {theme}
        error={authError}
        {ending}
        {approvalRemainingSec}
        hostName={grant?.hostName ?? ''}
        busy={authBusy}
        onsubmit={handleAuthorize}
        oncancel={handleCancelConnect}
        onretry={() => {
          ending = null;
          authError = '';
          phase = 'auth';
        }}
        onthemechange={applyTheme}
        onopendiagnostics={() => (activeDrawer = activeDrawer === 'diagnostics' ? null : 'diagnostics')}
      />

      {#if activeDrawer === 'diagnostics'}
        <!-- Over the stone, so the words it is about stay in sight. -->
        <div class="drawer start">
          <WorkDiagnosticsCard items={diagnosticItems} {stats} onclose={() => (activeDrawer = null)} />
        </div>
      {/if}
    </div>
  {:else if grant && effectiveCaps}
    <section
      class="stream-stage"
      bind:this={stage}
      aria-label="Workstation"
      style:--work-bar-space={`${barSpace}px`}
      style:--work-drawer-h={`${activeDrawer ? drawerHeight : 0}px`}
      onpointermove={onStagePointerMove}
    >
      <WorkToolbar
        visible={barVisible}
        pinned={barPinned}
        hostName={grant.hostName}
        role={grant.role}
        generation={grant.generation}
        {remainingGrantSec}
        capabilities={effectiveCaps}
        indicators={effectiveIndicators}
        displays={grant.displays}
        activeDisplayId={grant.activeDisplayId}
        presentations={grant.presentations}
        activePresentationId={grant.activePresentationId}
        {switchingPresentation}
        {muted}
        {audioBlocked}
        {volume}
        {fullscreen}
        canFullscreen={browserCaps.fullscreen}
        {theme}
        clipboardOpen={activeDrawer === 'clipboard'}
        {clipboardUnread}
        filesOpen={activeDrawer === 'files'}
        {activeTransferCount}
        displayOpen={activeDrawer === 'display'}
        audienceOpen={activeDrawer === 'audience'}
        diagnosticsOpen={activeDrawer === 'diagnostics'}
        bind:height={toolbarHeight}
        onhold={holdToolbar}
        onreleaseinput={() => releaseLocalInput()}
        onswitchdisplay={(id) => void handleSwitchDisplay(id)}
        ontoggledisplay={linuxHost ? undefined : () => toggleDrawer('display')}
        onswitchpresentation={handleSwitchPresentation}
        ontogglemute={handleToggleMute}
        onresumeaudio={handleResumeAudio}
        onvolumechange={handleVolumeChange}
        ontogglemic={handleToggleMic}
        ontoggleclipboard={() => toggleDrawer('clipboard')}
        ontogglefiles={() => toggleDrawer('files')}
        onhandoff={() => void handleHandoff()}
        ontoggleaudience={() => toggleDrawer('audience')}
        ontogglediagnostics={() => toggleDrawer('diagnostics')}
        ontogglefullscreen={handleToggleFullscreen}
        ontogglepin={() => {
          barPinned = !barPinned;
          wakeToolbar();
        }}
        onthemechange={applyTheme}
        ondisconnect={handleDisconnect}
        onrestart={() => openConfirmDialog('restart')}
        onend={() => openConfirmDialog('end')}
      />

      {#if !barVisible && !barPinned}
        <button type="button" class="handle" aria-label="Show controls" onclick={wakeToolbar}><span aria-hidden="true"></span></button>
      {:else if appView && effectiveCaps.control && grant.presentations.some((p) => p.id === 'desktop')}
        <p class="escape-hint">Choose Desktop to use the keyboard and mouse.</p>
      {:else if inputCaptured}
        <p class="escape-hint">{INPUT_RELEASE_SHORTCUT_LABEL} gives the keyboard back to this page</p>
      {/if}

      {#if notice}
        <div class="live-notice" role={noticeStays ? 'alert' : 'status'}>
          <span>{notice}</span>
          <WorkButton variant="ghost" icon="x" label="Dismiss" onclick={() => (notice = '')} />
        </div>
      {/if}
      <div class="visually-hidden" role="status">{spoken}</div>

      <!-- Dedicated audio element for the WebRTC work-audio track (volume & mute synced). -->
      <audio bind:this={audioEl} autoplay class="visually-hidden"></audio>

      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <div
        class="video-surface"
        bind:this={surface}
        role="application"
        aria-label={canControl
          ? `Workstation. ${INPUT_RELEASE_SHORTCUT_LABEL} gives the keyboard back to this page`
          : 'Workstation, view only'}
        tabindex="0"
        style:cursor={cursorCss || undefined}
        onfocus={onSurfaceFocus}
        onblur={onSurfaceBlur}
        onkeydown={(e) => onSurfaceKey(e, true)}
        onkeyup={(e) => onSurfaceKey(e, false)}
        onpointerdown={onSurfacePointerDown}
        onpointermove={(e) => {
          if (inputCaptured) surfaceInput.pointer(e);
        }}
        onpointerup={(e) => {
          if (inputCaptured) surfaceInput.pointer(e);
        }}
        onpointercancel={surfaceInput.cancelled}
        onlostpointercapture={surfaceInput.cancelled}
        onwheel={(e) => {
          if (inputCaptured) surfaceInput.wheel(e);
        }}
        oncontextmenu={(e) => {
          if (canControl) e.preventDefault();
        }}
      >
        <!-- svelte-ignore a11y_media_has_caption -->
        <video bind:this={video} autoplay playsinline></video>
        {#if overlayCursor}
          <img
            class="cursor-overlay"
            src={overlayCursor.url}
            alt=""
            width={overlayCursor.width}
            height={overlayCursor.height}
            style:transform={`translate(${overlayCursor.x}px, ${overlayCursor.y}px)`}
          />
        {/if}
        {#if transportSuspended}
          <div class="over" role="status">
            <span class="spinner" aria-hidden="true"></span>
            <strong>Reconnecting…</strong>
            <span>Your apps keep running.</span>
          </div>
        {:else if paused || soundBlocked}
          <div class="over">
            {#if paused}
              <WorkButton
                variant="primary"
                icon="play"
                onclick={() => {
                  paused = false;
                  void video?.play().catch(() => {
                    paused = true;
                  });
                }}
              >
                Show the picture
              </WorkButton>
            {/if}
            {#if soundBlocked}<WorkButton icon="sound" onclick={handleResumeAudio}>Turn on sound</WorkButton>{/if}
          </div>
        {/if}
      </div>

      {#if activeDrawer}
        <div class="drawer" bind:clientHeight={drawerHeight}>
          {#if !linuxHost && activeDrawer === 'display' && activeDisplay && grant.role === 'controller'}
            <WorkDisplayPanel
              display={activeDisplay}
              applying={applyingDisplay}
              errorMessage={displayError}
              onapply={handleConfigureDisplay}
              onclose={() => {
                displayError = '';
                activeDrawer = null;
              }}
            />
          {:else if activeDrawer === 'clipboard' && (effectiveCaps.clipboardRead || effectiveCaps.clipboardWrite)}
            <WorkClipboardPanel
              capabilities={effectiveCaps}
              {browserCaps}
              attachmentToken={activeAttachmentId}
              attachmentSignal={activeAttachmentSignal}
              receivedText={receivedClipboardText}
              receivedImage={receivedClipboardImage}
              statusMessage={clipboardStatus}
              onsendtext={handleSendClipboardText}
              onsendimage={handleSendClipboardImage}
              onrequesttext={handleRequestClipboardText}
              onrequestimage={handleRequestClipboardImage}
              onclose={() => (activeDrawer = null)}
            />
          {:else if activeDrawer === 'files' && (effectiveCaps.filesRead || effectiveCaps.filesWrite)}
            <WorkFilesPanel
              capabilities={effectiveCaps}
              {sharedFolders}
              {activeShareId}
              listing={folderListing}
              {loadingFolder}
              loadingMore={loadingMoreFolder}
              {folderError}
              offers={fileOffers}
              {transfers}
              onselectshare={handleSelectShare}
              onbrowse={handleBrowseFolder}
              onloadmore={handleLoadMoreFolder}
              onrefresh={handleRefreshFiles}
              ondownload={handleDownloadEntry}
              onacceptoffer={handleAcceptOffer}
              ondeclineoffer={handleDeclineOffer}
              onuploadfiles={(files, shareId, path) => void handleUploadFiles(files, shareId, path)}
              oncanceltransfer={handleCancelTransfer}
              onclose={() => (activeDrawer = null)}
            />
          {:else if activeDrawer === 'audience'}
            <WorkAudiencePanel
              audience={grant.audience}
              canManage={effectiveCaps.manageAudience}
              sharingDesktop={effectiveIndicators.sharingDesktop}
              onremove={(member) => stream?.removeViewer(member.id)}
              onrevoke={(member) => stream?.revokeViewer(member.id)}
              onclose={() => (activeDrawer = null)}
            />
          {:else if activeDrawer === 'diagnostics'}
            <WorkDiagnosticsCard
              items={diagnosticItems}
              {stats}
              onclose={() => (activeDrawer = null)}
              onreauthorize={handleDisconnect}
              onretrystream={handleRetryStream}
              canFallbackHevc={false}
              onresetdisplay={handleResetDisplay}
              canResetDisplay={!linuxHost && grant.role === 'controller' && Boolean(activeDisplay)}
            />
          {/if}
        </div>
      {/if}

      <input
        bind:this={fileInput}
        class="visually-hidden"
        type="file"
        multiple
        tabindex="-1"
        aria-label="Files to upload"
        onchange={handleFileSelected}
      />
    </section>
  {/if}
</main>

{#snippet closingApps()}
  {#if grant && grant.affectedApps.length > 0}
    <p>Open now: {grant.affectedApps.map((app) => app.replace(/\.exe$/i, '')).join(', ')}</p>
  {/if}
{/snippet}

<Dialog
  instant
  open={confirmDialog === 'restart'}
  title="Restart the workstation?"
  description={linuxHost ? 'Only files in ~/Documents are kept. The PC itself keeps running.' : 'Its apps close, and what is not saved is lost. The PC itself and games on it keep running.'}
  onclose={closeConfirmDialog}
>
  {@render closingApps()}
  {#snippet actions()}
    <WorkButton onclick={closeConfirmDialog}>Cancel</WorkButton>
    <WorkButton variant="danger" onclick={() => void handleConfirmRestart()}>Restart workstation</WorkButton>
  {/snippet}
</Dialog>

<Dialog
  instant
  open={confirmDialog === 'end'}
  title="End the workstation?"
  description={linuxHost ? 'Only files in ~/Documents are kept. Disconnect to keep apps running.' : 'Its apps close, and what is not saved is lost. To keep them running, choose Disconnect instead.'}
  onclose={closeConfirmDialog}
>
  {@render closingApps()}
  {#snippet actions()}
    <WorkButton onclick={closeConfirmDialog}>Cancel</WorkButton>
    <WorkButton variant="danger" onclick={() => void handleConfirmEnd()}>End workstation</WorkButton>
  {/snippet}
</Dialog>

<Dialog
  instant
  open={confirmDialog === 'share-desktop'}
  title="Show the whole desktop?"
  description={viewerCount > 0
    ? `${viewerCount === 1 ? 'Someone is' : `${viewerCount} people are`} watching the shared apps. They are disconnected first, so nobody sees the rest of the desktop by accident.`
    : 'Everything on it will be in the picture, not only the shared apps.'}
  onclose={closeConfirmDialog}
>
  {#snippet actions()}
    <WorkButton onclick={closeConfirmDialog}>Cancel</WorkButton>
    {#if viewerCount > 0 && effectiveCaps?.manageAudience}
      <WorkButton onclick={() => confirmDesktop({ reauthorizeViewers: viewerMembers.map((m) => m.id) })}>Let them see it too</WorkButton>
    {/if}
    <WorkButton variant="primary" onclick={() => confirmDesktop(viewerCount > 0 ? { disconnectViewers: true } : {})}>
      {viewerCount > 0 ? 'Show it without them' : 'Show the desktop'}
    </WorkButton>
  {/snippet}
</Dialog>

<style>
  .work-root {
    min-height: 100dvh;
    background: var(--bg);
    color: var(--ink);
  }
  .stream-stage {
    position: relative;
    width: 100%;
    height: 100dvh;
    overflow: hidden;
    background: var(--media-black);
  }
  .video-surface {
    position: relative;
    display: grid;
    place-items: center;
    width: 100%;
    height: 100%;
    outline: none;
  }
  .video-surface:focus-visible {
    box-shadow: none;
  }
  video {
    width: 100%;
    height: 100%;
    object-fit: contain;
    background: var(--media-black);
  }
  .cursor-overlay {
    position: absolute;
    top: 0;
    left: 0;
    z-index: var(--z-raised);
    pointer-events: none;
  }
  /* What is left of the bar while it is away: a grip at the top edge that brings it back. */
  .handle {
    position: fixed;
    top: 0;
    left: 50%;
    z-index: var(--z-dock);
    display: grid;
    place-items: start center;
    width: 96px;
    padding: var(--space-1-5) 0 0;
    transform: translateX(-50%);
    border: 0;
    border-radius: 0 0 var(--radius) var(--radius);
    background: none;
    cursor: pointer;
  }
  .handle span {
    width: 56px;
    height: 7px;
    border: 1px solid var(--media-line-strong);
    border-radius: var(--radius-pill);
    background: var(--media-ink-2);
  }
  .handle:hover span {
    background: var(--media-ink);
  }
  /* The way back from the keyboard, said with the bar and gone with it. */
  .escape-hint {
    position: fixed;
    top: calc(var(--work-bar-space, 0px) + var(--space-2));
    left: 50%;
    z-index: var(--z-sticky);
    width: max-content;
    max-width: calc(100vw - var(--space-5));
    padding: var(--space-1-5) var(--space-3);
    transform: translateX(-50%);
    border-radius: var(--radius-pill);
    background: var(--media-panel);
    color: var(--media-ink);
    font-size: var(--text-xs);
    line-height: var(--leading-snug);
    text-align: center;
    pointer-events: none;
  }
  /* The open menu hangs over it. */
  .stream-stage:has(:global(.menu)) .escape-hint {
    display: none;
  }
  /* A touch screen has no such keys. */
  @media (hover: none) {
    .escape-hint {
      display: none;
    }
  }
  .live-notice {
    position: fixed;
    bottom: var(--space-3);
    inset-inline-start: var(--space-3);
    z-index: var(--z-toast);
    display: flex;
    align-items: center;
    gap: var(--space-2);
    max-width: min(28rem, calc(100vw - 2 * var(--space-3)));
    padding: var(--space-1) var(--space-1) var(--space-1) var(--space-4);
    border-radius: var(--radius-lg);
    background: var(--panel-raised);
    color: var(--ink);
    box-shadow: var(--edge), var(--shadow-pop);
    font-size: var(--text-sm);
    line-height: var(--leading-snug);
    animation: appear var(--duration-base) var(--ease-enter);
  }
  .live-notice > span {
    min-width: 0;
  }
  /* A sheet at the side, under the bar; the notice in the other corner keeps clear of it. */
  .drawer {
    --drawer-width: 25rem;
    position: fixed;
    top: calc(var(--work-bar-space, 0px) + var(--space-3));
    bottom: var(--space-3);
    inset-inline-end: var(--space-3);
    z-index: var(--z-dock);
    display: flex;
    align-items: flex-start;
    width: min(var(--drawer-width), calc(100vw - 2 * var(--space-3)));
    pointer-events: none;
  }
  .drawer > :global(*) {
    pointer-events: auto;
  }
  .drawer.start {
    inset-inline: var(--space-6) auto;
    top: var(--space-6);
    bottom: var(--space-6);
  }
  .stream-stage:has(> .drawer) .live-notice {
    max-width: min(28rem, calc(100vw - 25rem - 3 * var(--space-3)));
  }
  @media (max-width: 700px) {
    .drawer,
    .drawer.start {
      top: auto;
      bottom: 0;
      inset-inline: 0;
      /* Its own height ends at the maximum, so the panel fills it and its content scrolls. */
      align-items: stretch;
      width: 100%;
      max-height: min(72dvh, calc(100dvh - var(--work-bar-space, 0px) - var(--space-4)));
    }
    .live-notice,
    .stream-stage:has(> .drawer) .live-notice {
      bottom: calc(var(--work-drawer-h, 0px) + var(--space-3));
      inset-inline-end: var(--space-3);
      justify-content: space-between;
      max-width: none;
    }
  }
  /* Over the picture: that it is on its way back, or the press the browser asks for. */
  .over {
    position: absolute;
    inset: 0;
    z-index: var(--z-sticky);
    display: flex;
    flex-wrap: wrap;
    align-content: center;
    align-items: center;
    justify-content: center;
    gap: var(--space-3);
    background: var(--media-scrim);
    color: var(--media-ink-2);
  }
  .over strong {
    color: var(--media-ink);
    font-size: var(--text-lg);
    letter-spacing: var(--tracking-tight);
  }
  .over:has(strong) {
    flex-direction: column;
    gap: var(--space-2);
  }
  .spinner {
    width: 26px;
    height: 26px;
    margin-bottom: var(--space-2);
    border: 3px solid currentColor;
    border-right-color: transparent;
    border-radius: 50%;
    animation: spin var(--spin-duration) linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @keyframes appear {
    from {
      opacity: 0;
      transform: translateY(var(--space-2));
    }
  }
  @media (forced-colors: active) {
    .live-notice {
      border: 1px solid CanvasText;
    }
  }
</style>
