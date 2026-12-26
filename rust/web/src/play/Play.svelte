<script lang="ts">
  // The play page (docs/webrtc.md, "Play in a TV browser"): its own small build under /play/ on
  // the guest port, for TV, console and car browsers. It pairs once with a PIN the PC's console
  // confirms, lists the PC's games for a remote, the arrow keys or a pad, and plays one full
  // screen. Holding Back, Escape or the pad's Select for a second opens the play dock, and so does
  // the handle at the top edge. Rubylight 7.0: the pairing card, the library, the dock, the stats
  // capsule and the glyph bar are components of their own beside this file.
  import { onDestroy, onMount, tick } from 'svelte';
  import BrandMark from '../components/BrandMark.svelte';
  import PlayDock from './PlayDock.svelte';
  import { errorMessage as errorText } from '../lib/errors';
  import PlayErrorCard from './PlayErrorCard.svelte';
  import PlayGlyphBar from './PlayGlyphBar.svelte';
  import PlayLaunchCurtain from './PlayLaunchCurtain.svelte';
  import PlayLibrary from './PlayLibrary.svelte';
  import PlayPairCard from './PlayPairCard.svelte';
  import PlayReplaceCard from './PlayReplaceCard.svelte';
  import PlayScreenPad from './PlayScreenPad.svelte';
  import PlayStatsCapsule from './PlayStatsCapsule.svelte';
  import PlayTypeText from './PlayTypeText.svelte';
  import { loadRecent, recentFirst, savePlayed } from './play-library';
  import { activePad, firstSource, hints, keySource, onTv, padFamily, pointerSource, type HintContext, type InputSource } from './play-input-source';
  import {
    applyAutoplayUnmute,
    applySetVolume,
    applyToggleMute,
    bitrateOptionsFor,
    choicesEqual,
    chooseRate,
    chooseSize,
    clearSavedChoice,
    isEffectivelyMuted,
    loadSavedBitrate,
    loadSavedChoice,
    loadSavedVolume,
    rateOptionsFor,
    resolveStartAudioState,
    saveBitrate,
    saveChoice,
    saveVolume,
    showAutoplayMutedBanner,
    sizeId,
    sizeOptionsFor,
    stepVolume,
    VOLUME_STEP,
  } from './play-picture';
  import { copyText } from '../lib/clipboard';
  import { sourceText } from '../lib/i18n';
  import { droppedControls, HOW_TO_PLAY, MAY_NOT_START, UNKNOWN_ACCESS } from '../lib/webrtc/access';
  import { CODECS, codecName, defaultChoice, fitChoice, hardwareCodecs, inTheWay, optionFor, receivableCodecs, streamOptions, type AppEntry, type Choice, type StreamOption } from '../lib/webrtc/client';
  import { CursorController, overlayPosition } from '../lib/webrtc/cursor';
  import { countConnectedPads, PadReads } from '../lib/webrtc/gamepad-loop';
  import { CachedRect, chordMessages, cropPadding, exitPointerLock, lockKeyboard, requestPointerLock, shownSize } from '../lib/webrtc/input';
  import { savedScreenPad, saveScreenPad } from '../lib/webrtc/screen-pad';
  import { canSharpen, savedSharper, saveSharper, sharpen } from '../lib/webrtc/sharper';
  import { createSurfaceInput } from '../lib/webrtc/surface-input';
  import { savedTrackpad, saveTrackpad } from '../lib/webrtc/trackpad';
  import { deviceName, forgetCredentials, Hold, keyAction, loadCredentials, nearest, newPin, PadNavigator, PlayStream, saveCredentials, type Action, type Move } from '../lib/webrtc/play';
  import { RefusedError, SignallingError } from '../lib/webrtc/signalling';
  import { formatStreamDiagnostics, readStats, type Look, type StreamStats } from '../lib/webrtc/stats';

  type Phase = 'connecting' | 'pair' | 'library' | 'starting' | 'stream' | 'error';
  /** Whether the stats capsule shows: this browser's choice, never a host setting. */
  const STATS_KEY = 'rubylight.play.stats';
  const NINTENDO_KEY = 'rubylight.play.nintendo';
  const STATS_MS = 1000;

  let phase = $state<Phase>('connecting');
  let message = $state('');
  let notice = $state('');
  let pin = $state('');
  let pairError = $state('');
  let loading = $state(false);
  let apps = $state.raw<AppEntry[]>([]);
  let covers = $state<Record<string, string>>({});
  let options = $state.raw<StreamOption[]>([]);
  let preferredCodecs = $state.raw<Choice['codec'][]>([]);
  let hasSavedChoice = $state(loadSavedChoice() !== null);
  let choice = $state.raw<Choice | null>(null);
  /** What the player asks for in kbps; 0 leaves it to the resolution. */
  let bitrate = $state(loadSavedBitrate());
  let bitratesKbps = $state.raw<readonly number[] | undefined>(undefined);
  let status = $state('');
  let menu = $state(false);
  /** The menu shows the field for text instead of the dock. */
  let typing = $state(false);
  let userMuted = $state(false);
  let autoMuted = $state(false);
  let volume = $state(loadSavedVolume());
  let lastNonZeroVolume = loadSavedVolume();
  let host = $state('');
  /** The game that plays, for the dock and live codec switch. */
  let playing = $state('');
  let playingApp = $state.raw<AppEntry | null>(null);
  /** The game to start once the player agrees that the running one quits. */
  let replacing = $state.raw<{ app: AppEntry; running: AppEntry } | null>(null);
  let fullscreen = $state(false);
  let canFullscreen = $state(false);
  let canPointerLock = $state(false);
  let pointerLocked = $state(false);
  let pointerLockPref = $state(false);
  let pointerLockNotice = $state('');
  let trackpad = $state(savedTrackpad());
  let screenPad = $state(savedScreenPad());
  /** The picture is drawn with WebGPU, where the browser can (docs/webrtc.md, "Sharper picture"). */
  let sharper = $state(savedSharper());
  let canSharper = $state(false);
  let sharperNotice = $state('');
  let canvas = $state<HTMLCanvasElement>();
  /** What the PC lets this device do now, and what it did when the stream started: the host keeps that for the whole stream. */
  let access = $state.raw(UNKNOWN_ACCESS);
  let streamAccess = $state.raw(UNKNOWN_ACCESS);
  let canTouch = $state(false);
  let statsOn = $state(savedFlag(STATS_KEY));
  /** Nintendo pads press the letter printed on the button, not the one in its place on an Xbox pad. */
  let nintendoLayout = $state(savedFlag(NINTENDO_KEY));
  let stats = $state.raw<StreamStats | null>(null);
  const agent = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  /** What the page was last used with: the glyph bar draws that input's buttons. */
  let source = $state<InputSource>(firstSource(agent, false));
  let video = $state<HTMLVideoElement>();
  let surface = $state<HTMLDivElement>();
  let screen = $state<HTMLElement>();
  let page = $state<HTMLElement>();
  let menuBox = $state<HTMLElement>();
  let stream: PlayStream | null = null;
  let cancelPairing: (() => void) | null = null;
  /** The pairing or start in progress: a late answer to an earlier one is ignored. */
  let attempt: object | null = null;
  const name = deviceName(agent);
  const pad = new PadNavigator();
  const padHold = new Hold();
  const keyHold = new Hold();
  let backKey = false;
  /** The button that closed the menu may still be down: the game gets the pads once all are up. */
  let menuPress = false;
  let connectedPads = 0;
  let windowFocused = initialWindowFocused();
  let context = '';
  let frame = 0;
  let gone = false;
  let libraryRun = 0;
  let quitting = false;
  let cursorCss = $state('');
  let surfaceFocused = $state(false);
  let overlayCursor = $state.raw<{ url: string; width: number; height: number; x: number; y: number } | null>(null);
  const videoRect = new CachedRect();
  const surfaceRect = new CachedRect();
  const surfaceInput = createSurfaceInput({
    isActive: () => phase === 'stream' && !menu,
    getSurface: () => surface,
    getVideo: () => video,
    getStream: () => stream,
    getVideoRect: () => videoRect,
    getTargetSize: () => choice,
    getTrackpad: () => trackpad,
    getPointerLockPref: () => pointerLockPref,
    setPointerLockPref: (v) => (pointerLockPref = v),
    getPointerLocked: () => pointerLocked,
    setPointerLocked: (v) => (pointerLocked = v),
    onLocked: () => (pointerLockNotice = ''),
    onKey: (event, down) => {
      if (keyAction(event) === 'back' && !event.repeat) {
        backKey = down;
        if (!down) keyHold.update(false, performance.now());
        syncLoop();
      }
      unmute();
    },
    onPointerDown: () => unmute(),
  });
  $effect(() => {
    videoRect.setElement(video);
    return () => videoRect.destroy();
  });
  $effect(() => {
    surfaceRect.setElement(surface);
    return () => surfaceRect.destroy();
  });

  function syncCursor(event?: Event) {
    if (event) {
      videoRect.invalidate();
      surfaceRect.invalidate();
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
    const shown = choice ? shownSize(size, choice) : size;
    const pos = overlayPosition(
      ov.xNorm,
      ov.yNorm,
      { left: vRect.left - sRect.left, top: vRect.top - sRect.top, width: vRect.width, height: vRect.height },
      size,
      shown,
    );
    overlayCursor = pos
      ? { url: ov.url, width: ov.width, height: ov.height, x: pos.x - ov.hotspotX, y: pos.y - ov.hotspotY }
      : null;
  }
  const cursor = new CursorController(syncCursor);

  const live = $derived(phase === 'stream' || phase === 'starting');
  const muted = $derived(isEffectivelyMuted({ userMuted, autoMuted, volume }));
  const showAutoplayBanner = $derived(showAutoplayMutedBanner({ userMuted, autoMuted, volume }));
  const codecs = $derived(CODECS.filter((c) => options.some((o) => o.codec === c.id)));
  const sizeOptions = $derived(sizeOptionsFor(options, choice?.codec));
  const rateOptions = $derived(rateOptionsFor(options, choice));
  const bitrateOptions = $derived(bitrateOptionsFor(bitratesKbps, options, choice));
  /** A saved bitrate this PC no longer offers counts as automatic. */
  const activeBitrate = $derived(bitrateOptions.some((item) => item.kbps === bitrate) ? bitrate : 0);
  const activeSizeId = $derived(choice ? sizeId(choice.width, choice.height) : '');
  const picture = $derived(choice ? `${codecName(choice.codec)} · ${choice.height}p${choice.fps}` : '');
  const recommendedChoice = $derived(defaultChoice(options, preferredCodecs));
  const recommendedPicture = $derived(
    recommendedChoice ? `${codecName(recommendedChoice.codec)} · ${recommendedChoice.height}p${recommendedChoice.fps}` : '',
  );
  const isRecommended = $derived(!hasSavedChoice && activeBitrate === 0 && choicesEqual(choice, recommendedChoice));
  /** What a press does on the screen that shows, for the glyph bar; null where nothing can be pressed. */
  const hintContext = $derived<HintContext | null>(
    phase === 'library' ? (replacing ? 'question' : apps.length ? 'library' : null) : phase === 'error' ? 'error' : phase === 'pair' && pairError ? 'pair-failed' : null,
  );
  const footHints = $derived(hintContext !== null && hints(source, hintContext).length > 0);
  /** Touch and mouse get no hint, so the handle shows itself for a moment instead. */
  const pointing = $derived(source === 'touch' || source === 'mouse');
  /** Keep the CSS cursor and floating overlay strictly mutually exclusive so keystrokes never show both. */
  const showCssCursor = $derived(
    phase === 'stream' && !menu && !pointerLocked && surfaceFocused && Boolean(cursorCss) && (source === 'mouse' || source === 'keyboard'),
  );
  // The video has no cursor in it, so a locked mouse needs the overlay in the game's menus.
  const showOverlayCursor = $derived(
    Boolean(overlayCursor) && phase === 'stream' && !menu && (pointerLocked || (!showCssCursor && source !== 'mouse')),
  );


  function savedChoice(): Choice | null {
    return loadSavedChoice();
  }

  function savedFlag(key: string): boolean {
    try {
      return localStorage.getItem(key) === '1';
    } catch {
      return false;
    }
  }

  async function connect() {
    phase = 'connecting';
    message = '';
    const saved = loadCredentials();
    if (!saved) return pair();
    try {
      await ready(await PlayStream.signIn(saved));
    } catch (error) {
      if (error instanceof SignallingError && error.code === 'authentication-failed') {
        forgetCredentials();
        notice = 'This device is no longer paired with the PC.';
        return pair();
      }
      if (error instanceof SignallingError && error.code === 'client-disabled') {
        return failed(new Error('This device is switched off on the PC. In the Rubylight console, under Devices, turn on Allow this device to connect.'));
      }
      return failed(error);
    }
  }

  async function pair() {
    cancelPairing?.();
    const current = (attempt = {});
    phase = 'pair';
    pairError = '';
    pin = newPin();
    try {
      const pairing = await PlayStream.pairing(pin, name);
      if (gone || attempt !== current) return pairing.cancel();
      cancelPairing = pairing.cancel;
      const { stream: paired, credentials } = await pairing.result;
      cancelPairing = null;
      try {
        saveCredentials(credentials);
      } catch (error) {
        notice = errorText(error);
      }
      await ready(paired);
    } catch (error) {
      if (gone || attempt !== current) return;
      cancelPairing = null;
      const code = error instanceof SignallingError ? error.code : '';
      if (error instanceof RefusedError) return failed(error);
      pairError =
        code === 'incorrect-pin'
          ? 'The PIN entered on the PC did not match.'
          : code === 'pairing-expired'
            ? 'The PIN ran out before the PC confirmed it.'
            : code === 'pairing-cancelled'
              ? 'The PC turned the request down.'
              : code === 'pairing-sealed'
                ? 'The PC’s encrypted pairing reply could not be opened. Try a new PIN.'
                : errorText(error);
      console.error('Pairing failed:', error);
      await tick();
      focusFirst();
    }
  }

  /** Says why the page cannot play; a refused socket asks the page's own address why. */
  async function failed(error: unknown) {
    if (gone) return;
    console.error('Rubylight:', error);
    let text = errorText(error);
    if (error instanceof RefusedError) {
      const answer = await fetch(location.pathname, { method: 'HEAD', cache: 'no-store' }).then(
        (response) => response.status,
        () => 0,
      );
      text =
        answer === 403
          ? 'This PC lets browsers play on its local network and Tailscale only.'
          : answer === 404
            ? 'Playing in the browser is off on this PC. In the Rubylight console, turn on WebRTC server under Settings → Network.'
            : answer === 0
              ? 'The PC does not answer. Check that Rubylight is running.'
              : 'The PC refused this page’s connection.';
    }
    libraryRun++;
    attempt = null;
    cancelPairing?.();
    cancelPairing = null;
    stream?.close();
    stream = null;
    message = text;
    phase = 'error';
    await tick();
    focusFirst();
  }

  async function ready(opened: PlayStream) {
    if (gone) {
      opened.close();
      return;
    }
    stream = opened;
    host = opened.gatewayName;
    opened.onended = (reason, closed) => ended(opened, reason, closed);
    access = opened.access;
    opened.onaccess = (now) => {
      if (stream !== opened) return;
      access = now;
      if (notice === HOW_TO_PLAY) notice = '';
    };
    opened.oncursor = (data) => cursor.apply(data);
    opened.flipsFaces = (id) => nintendoLayout && padFamily(id) === 'nintendo';
    opened.onmuted = () => {
      if (!userMuted && volume > 0) {
        autoMuted = true;
        syncAudio();
      }
    };
    opened.oncapabilities = () => stream === opened && !gone && pictures(opened);
    const preferred = await hardwareCodecs(receivableCodecs(RTCRtpReceiver.getCapabilities?.('video')));
    if (gone || stream !== opened) return;
    preferredCodecs = preferred;
    hasSavedChoice = savedChoice() !== null;
    choice = null;
    pictures(opened);
    if (!choice) return failed(new Error('This browser cannot play any picture the PC sends. Update it or try another browser.'));
    await library();
  }

  /**
   * What the PC streams by now: its encoder check may end, or the console change the frame rates,
   * while this page is open. The player's choice is taken up as soon as the PC can do it; a stream
   * that runs keeps the picture it started with, and its end brings this up to date.
   */
  function pictures(from: PlayStream) {
    options = streamOptions(from.capabilities, receivableCodecs(RTCRtpReceiver.getCapabilities?.('video')));
    bitratesKbps = from.capabilities.bitratesKbps;
    if (live) return;
    const wanted = hasSavedChoice ? (savedChoice() ?? choice) : null;
    choice = defaultChoice(options, preferredCodecs, wanted) ?? choice;
  }

  /**
   * The library, with the running flags fresh, and the covers not loaded yet. After a `refused`
   * start it first asks about the game that stood in the way, if one did.
   */
  async function library(refused?: { app: AppEntry; error: unknown }) {
    const from = stream;
    if (!from) return;
    const run = ++libraryRun;
    replacing = null;
    phase = 'library';
    pictures(from);
    loading = true;
    try {
      const list = await from.apps();
      if (gone || stream !== from || libraryRun !== run) return;
      apps = recentFirst(list, loadRecent());
      const running = refused && inTheWay(refused.error, list, refused.app);
      if (refused && running) {
        notice = '';
        replacing = { app: refused.app, running };
      }
    } catch (error) {
      if (gone || stream !== from || libraryRun !== run) return;
      return failed(error);
    } finally {
      if (libraryRun === run) loading = false;
    }
    await tick();
    if (gone || stream !== from || libraryRun !== run || phase !== 'library') return;
    focusFirst();
    for (const app of apps) {
      if (gone || stream !== from || libraryRun !== run || phase !== 'library') return;
      if (!app.artworkAvailable || covers[app.id]) continue;
      try {
        const cover = await from.artwork(app.id);
        if (gone || stream !== from || libraryRun !== run || phase !== 'library') return;
        if (cover) covers = { ...covers, [app.id]: cover };
      } catch (error) {
        console.error(`The cover of ${app.title} did not load:`, error);
      }
    }
  }

  function setCodec(codec: Choice['codec']) {
    if (!choice) return;
    const wanted = { ...choice, codec };
    choice = optionFor(options, wanted) ? wanted : (fitChoice(options, wanted) ?? defaultChoice(options, [codec]));
    saveChoice(choice);
    hasSavedChoice = true;
  }

  function setSize(width: number, height: number) {
    if (!choice) return;
    const next = chooseSize(options, choice, width, height);
    if (!next) return;
    choice = next;
    saveChoice(choice);
    hasSavedChoice = true;
  }

  function setRate(fps: number) {
    if (!choice) return;
    const next = chooseRate(options, choice, fps);
    if (!next) return;
    choice = next;
    saveChoice(choice);
    hasSavedChoice = true;
  }

  function nextPicture() {
    if (!choice || codecs.length < 2) return;
    const index = codecs.findIndex((c) => c.id === choice!.codec);
    setCodec(codecs[(index + 1) % codecs.length]!.id);
  }

  async function renegotiate() {
    if (!stream || !playingApp) return;
    const keepFullscreen = Boolean(document.fullscreenElement);
    stream.disconnect();
    await start(playingApp, keepFullscreen, true);
  }

  async function resetToRecommended() {
    clearSavedChoice();
    hasSavedChoice = false;
    const startStream = stream;
    const startApp = playingApp;
    const startAttempt = attempt;
    const startChoice = choice;
    const receivable = receivableCodecs(RTCRtpReceiver.getCapabilities?.('video'));
    const preferred = await hardwareCodecs(receivable);
    if (gone || stream !== startStream) return;
    preferredCodecs = preferred;
    if (choice !== startChoice) return;
    const next = defaultChoice(options, preferred);
    if (!next) return;
    const changed = activeBitrate !== 0 || !choicesEqual(choice, next);
    bitrate = 0;
    saveBitrate(0);
    choice = next;
    if (changed && stream && playingApp === startApp && attempt === startAttempt && (phase === 'stream' || phase === 'starting')) {
      await renegotiate();
    }
  }

  async function switchCodec(codecId: string) {
    const found = codecs.find((c) => c.id === codecId);
    if (!found || !choice || found.id === choice.codec) return;
    setCodec(found.id);
    await renegotiate();
  }

  async function switchSize(id: string) {
    const found = sizeOptions.find((item) => item.id === id);
    if (!found || !choice || (found.width === choice.width && found.height === choice.height)) return;
    setSize(found.width, found.height);
    await renegotiate();
  }

  async function switchRate(fps: number) {
    if (!choice || fps === choice.fps || !rateOptions.some((item) => item.fps === fps)) return;
    setRate(fps);
    await renegotiate();
  }

  async function switchBitrate(kbps: number) {
    if (kbps === activeBitrate) return;
    bitrate = kbps;
    saveBitrate(kbps);
    await renegotiate();
  }

  async function start(app: AppEntry, fullscreen = true, gesture = false, quits?: string) {
    if (!stream || !choice || !video || !access.launch) return;
    streamAccess = access;
    if (!access.mouse) pointerLockPref = false;
    libraryRun++;
    const current = (attempt = {});
    replacing = null;
    notice = '';
    status = 'Starting…';
    menu = false;
    backKey = false;
    keyHold.update(false, performance.now());
    playing = app.title;
    playingApp = app;
    stats = null;
    exitPointerLock();
    pointerLocked = false;
    pointerLockNotice = '';
    cursor.reset();
    if (typeof matchMedia === 'function' && matchMedia('(pointer: fine)').matches) {
      stream.requestCursorShapes(true, true);
    }
    phase = 'starting';
    // Sound needs a key press or click on the page first; a pad press is none.
    // Preserve explicit manual mute across renegotiate()/start() so quality switches never blast audio back on.
    const activation = (navigator as Navigator & { userActivation?: { hasBeenActive: boolean } }).userActivation;
    const blockedByAutoplay = activation ? !activation.hasBeenActive : !gesture;
    const nextAudio = resolveStartAudioState(
      { userMuted, autoMuted, volume, lastNonZeroVolume },
      blockedByAutoplay,
    );
    userMuted = nextAudio.userMuted;
    autoMuted = nextAudio.autoMuted;
    syncAudio();
    connectedPads = countConnectedPads();
    syncLoop();
    // Full screen needs that too; without it the picture still fills the page.
    if (fullscreen) enterFullscreen();
    try {
      await stream.start(app.id, { ...choice, bitrateKbps: activeBitrate || undefined }, video, (text) => (status = text || 'Starting…'), { quits });
    } catch (error) {
      if (gone || attempt !== current || phase !== 'starting') return;
      console.error('The stream did not start:', error);
      leaveFullscreen();
      if (stream?.closed) return failed(error);
      notice = error instanceof SignallingError && sourceText(error.message) === MAY_NOT_START ? HOW_TO_PLAY : `${app.title} did not start: ${errorText(error)}`;
      return library({ app, error });
    }
    if (attempt !== current) return;
    phase = 'stream';
    savePlayed(app.id);
    status = '';
    surfaceInput.reset();
    surface?.focus();
  }

  function keepRunning() {
    replacing = null;
    void tick().then(focusFirst);
  }

  function leaveFullscreen() {
    if (document.fullscreenElement) void document.exitFullscreen()?.catch(() => {});
  }

  /** Full screen, with every key kept for the game where the browser can (Escape opens the dock when held). */
  function enterFullscreen() {
    document.documentElement
      .requestFullscreen?.()
      .then(() => lockKeyboard(true))
      .catch(() => {});
  }

  const toggleFullscreen = () => (document.fullscreenElement ? leaveFullscreen() : enterFullscreen());

  const syncPointerLock = () => surfaceInput.syncPointerLock();

  function onPointerLockError() {
    syncPointerLock();
    if (pointerLockPref && !pointerLocked) {
      pointerLockNotice = 'Mouse lock could not start. Click the picture to try again.';
    }
  }

  function togglePointerLock() {
    pointerLockPref = !pointerLockPref;
    pointerLockNotice = '';
    if (!pointerLockPref) exitPointerLock();
  }

  function toggleTrackpad() {
    trackpad = !trackpad;
    saveTrackpad(trackpad);
  }

  function toggleSharper() {
    sharper = !sharper;
    sharperNotice = '';
    saveSharper(sharper);
  }

  function toggleScreenPad() {
    screenPad = !screenPad;
    saveScreenPad(screenPad);
  }

  function syncAudio() {
    if (!video) return;
    video.volume = volume;
    video.muted = isEffectivelyMuted({ userMuted, autoMuted, volume });
  }

  function setVolume(next: number) {
    const updated = applySetVolume({ userMuted, autoMuted, volume, lastNonZeroVolume }, next);
    userMuted = updated.userMuted;
    autoMuted = updated.autoMuted;
    volume = updated.volume;
    lastNonZeroVolume = updated.lastNonZeroVolume;
    saveVolume(volume);
    syncAudio();
  }

  function toggleMute() {
    if (!video) return;
    const updated = applyToggleMute({ userMuted, autoMuted, volume, lastNonZeroVolume });
    userMuted = updated.userMuted;
    autoMuted = updated.autoMuted;
    volume = updated.volume;
    lastNonZeroVolume = updated.lastNonZeroVolume;
    syncAudio();
  }

  async function copyDiagnostics(): Promise<boolean> {
    let currentStats = stats;
    if (!currentStats && stream) {
      const report = await stream.stats().catch(() => null);
      if (report) {
        currentStats = readStats(report, null, performance.now()).stats;
      }
    }
    const text = formatStreamDiagnostics({
      stats: currentStats,
      codec: choice ? codecName(choice.codec) : '',
      width: choice?.width,
      height: choice?.height,
      fps: choice?.fps,
      picture,
    });
    try {
      await copyText(text);
      return true;
    } catch {
      return false;
    }
  }

  function toggleNintendo() {
    nintendoLayout = !nintendoLayout;
    try {
      localStorage.setItem(NINTENDO_KEY, nintendoLayout ? '1' : '0');
    } catch {
      // Not remembered; see savedFlag().
    }
  }

  function toggleStats() {
    statsOn = !statsOn;
    try {
      localStorage.setItem(STATS_KEY, statsOn ? '1' : '0');
    } catch {
      // Not remembered; the capsule is off again next time.
    }
  }

  // The capsule's numbers: the browser is asked a second after its last answer, and only while the capsule shows.
  $effect(() => {
    if (phase !== 'stream' || !statsOn) return;
    let last: Look | null = null;
    let over = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const look = async () => {
      if (document.hidden) {
        last = null;
        timer = setTimeout(look, STATS_MS);
        return;
      }
      const report = await stream?.stats().catch(() => null);
      if (over) return;
      if (report) {
        const read = readStats(report, last, performance.now());
        last = read.look;
        stats = read.stats;
      }
      timer = setTimeout(look, STATS_MS);
    };
    void look();
    return () => ((over = true), clearTimeout(timer));
  });

  let closeMenuTimer: ReturnType<typeof setTimeout> | undefined;

  function ended(from: PlayStream, reason: string, closed: boolean) {
    if (stream !== from || gone) return;
    clearTimeout(closeMenuTimer);
    exitPointerLock();
    pointerLocked = false;
    pointerLockNotice = '';
    cursor.reset();
    libraryRun++;
    attempt = null;
    playingApp = null;
    menu = false;
    backKey = false;
    keyHold.update(false, performance.now());
    syncLoop();
    leaveFullscreen();
    if (closed && /another tab/i.test(from.closeReason)) return failed(new Error(reason));
    notice = reason;
    // A closed socket signs in again: a device unpaired on the PC pairs anew.
    if (closed) void connect();
    else void library();
  }

  async function openMenu() {
    clearTimeout(closeMenuTimer);
    typing = false;
    exitPointerLock();
    stream?.releaseAll();
    surfaceInput.resetButtons();
    // The focus moves to the menu, so the picture never sees this key let go.
    backKey = false;
    keyHold.update(false, performance.now());
    syncLoop();
    menu = true;
    await tick();
    menuBox?.querySelector<HTMLElement>('[data-nav]')?.focus();
  }

  function closeMenu() {
    menu = false;
    menuPress = connectedPads > 0;
    clearTimeout(closeMenuTimer);
    // The dock is a modal dialog until it unmounts, so focus cannot move yet: hand it back next tick.
    closeMenuTimer = setTimeout(() => {
      if (gone || menu || phase !== 'stream') return;
      surface?.focus();
      if (pointerLockPref && source === 'mouse' && surface) void requestPointerLock(surface);
    });
  }

  /** Presses keys on the PC from the menu, and goes back to see what they did. */
  function pressChord(codes: readonly string[]) {
    for (const message of chordMessages(codes)) stream?.send(message);
    closeMenu();
  }

  function disconnect() {
    clearTimeout(closeMenuTimer);
    exitPointerLock();
    pointerLocked = false;
    pointerLockNotice = '';
    cursor.reset();
    stream?.requestCursorShapes(false, false);
    libraryRun++;
    attempt = null;
    playingApp = null;
    menu = false;
    backKey = false;
    keyHold.update(false, performance.now());
    syncLoop();
    stream?.disconnect();
    leaveFullscreen();
    void library();
  }

  async function quit() {
    const from = stream;
    if (quitting || !from || from.closed) return;
    clearTimeout(closeMenuTimer);
    exitPointerLock();
    pointerLocked = false;
    pointerLockNotice = '';
    cursor.reset();
    from.requestCursorShapes(false, false);
    quitting = true;
    libraryRun++;
    attempt = null;
    playingApp = null;
    menu = false;
    backKey = false;
    keyHold.update(false, performance.now());
    syncLoop();
    status = 'Quitting…';
    leaveFullscreen();
    try {
      await from.quit();
    } catch (error) {
      if (!gone && stream === from) notice = errorText(error);
    } finally {
      quitting = false;
    }
    if (gone || stream !== from || from.closed) return;
    status = '';
    void library();
  }

  /** The first control, never a text field: that would bring up a phone's or TV's keyboard. */
  function focusFirst() {
    (menuBox ?? screen)?.querySelector<HTMLElement>('[data-nav]:not(input)')?.focus();
  }

  /** The focus moves over the menu while it is open, else over the page with its header. */
  function move(direction: Move) {
    const items = [...((menu ? menuBox : page)?.querySelectorAll<HTMLElement>('[data-nav]') ?? [])];
    const index = items.indexOf(document.activeElement as HTMLElement);
    if (index < 0) return items[0]?.focus();
    const boxes = items.map((item) => item.getBoundingClientRect());
    const next = items[nearest(boxes[index]!, boxes, direction)];
    next?.focus();
    next?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }

  function act(action: Action) {
    if (action === 'menu') return;
    if (action === 'back') {
      if (menu) closeMenu();
      else if (replacing) keepRunning();
      return;
    }
    if (menu && (action === 'left' || action === 'right')) {
      const focused = document.activeElement;
      if (focused instanceof HTMLInputElement && focused.type === 'range') {
        setVolume(stepVolume(muted ? 0 : volume, action === 'right' ? VOLUME_STEP : -VOLUME_STEP));
        return;
      }
    }
    if (action === 'select') return (document.activeElement as HTMLElement | null)?.click();
    move(action);
  }

  /** Starts or stops the rAF loop so idle keyboard/mouse sessions run zero frames per second. */
  function syncLoop() {
    if (!gone && shouldResumePlayGamepadLoop(connectedPads, backKey, document.hidden, windowFocused)) {
      if (!frame) frame = requestAnimationFrame(loop);
      return;
    }
    padReads.run(false);
    if (frame) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
  }

  /** The game's pads between two frames; what they do to this page waits for the frame. */
  const padReads = new PadReads((now) => {
    if (gone || phase !== 'stream' || menu || menuPress || !stream || stream.padsWaiting) return;
    if (isPlayGamepadPaused(document.hidden, windowFocused)) return;
    stream.pollPads(navigator.getGamepads?.() ?? [], now);
  }, !onTv(agent));

  function onGamepadConnected() {
    connectedPads = Math.max(1, countConnectedPads());
    syncLoop();
  }

  function onGamepadDisconnected() {
    connectedPads = countConnectedPads();
    try {
      const now = performance.now();
      const pads = navigator.getGamepads?.() ?? [];
      const paused = isPlayGamepadPaused(document.hidden, windowFocused);
      if (live && stream) stream.pollPads(pads, now, paused || menu);
      if (!paused) pad.poll(pads, now);
      padHold.update(false, now);
    } catch (error) {
      console.error('Gamepad disconnect release failed:', error);
    }
    syncLoop();
  }

  /** Pads: to the host while a game plays, else they move the focus. */
  function loop(now: number) {
    frame = 0;
    if (gone || !shouldPollGamepadLoop(connectedPads, backKey)) return;
    const paused = isPlayGamepadPaused(document.hidden, windowFocused);
    if (paused) return;
    frame = requestAnimationFrame(loop);
    padReads.run(phase === 'stream' && !menu && connectedPads > 0);
    try {
      const pads = navigator.getGamepads?.() ?? [];
      const family = activePad(pads);
      if (family && family !== source) source = family;
      const here = `${phase}${menu}`;
      if (here !== context) {
        // What was held when the screen changed acts only once let go.
        context = here;
        pad.poll(pads, now);
      } else if (live && stream && !menu) {
        if (menuPress) menuPress = pads.some((p) => p?.buttons.some((button) => button.pressed));
        if (phase === 'stream') stream.pollPads(pads, now, paused || menuPress);
        const select = !paused && pads.some((p) => p?.buttons[8]?.pressed);
        if (padHold.update(select, now) || keyHold.update(backKey, now)) void openMenu();
      } else {
        if (live) stream?.pollPads(pads, now, true);
        for (const action of pad.poll(pads, now)) act(action);
      }
    } catch (error) {
      console.error('Gamepad poll failed:', error);
    }
  }

  $effect(() => {
    if (video && choice) return cropPadding(video, { width: choice.width, height: choice.height });
  });

  $effect(() => {
    if (!sharper || !canSharper || !live || !video || !canvas || !choice) return;
    return sharpen(video, canvas, { width: choice.width, height: choice.height }, (why) => {
      // For this visit only: another day the card may have less to do.
      sharper = false;
      sharperNotice = why === 'slow' ? 'Sharper picture is off: this device is too slow for it.' : 'Sharper picture is off: this browser could not draw it.';
    });
  });
  // The notice stays six seconds from when it can be seen.
  $effect(() => {
    if (!sharperNotice || menu || showAutoplayBanner || phase !== 'stream') return;
    const timer = setTimeout(() => (sharperNotice = ''), 6000);
    return () => clearTimeout(timer);
  });

  /** Left and Right move the caret there; Up and Down leave the field. */
  const inTextField = (target: EventTarget | null) =>
    target instanceof HTMLTextAreaElement || (target instanceof HTMLInputElement && target.type === 'search');

  function windowKey(event: KeyboardEvent) {
    const from = keySource(event, agent);
    if (from !== source) source = from;
    if (live && !menu) {
      if (keyAction(event) === 'back') {
        if (!event.repeat) {
          backKey = true;
          syncLoop();
        }
        if (phase === 'starting') event.preventDefault();
      }
      return;
    }
    const action = keyAction(event);
    if (!action || (inTextField(event.target) && (event.isComposing || action === 'left' || action === 'right'))) return;
    event.preventDefault();
    // Holding Back opened the menu; its repeats must not close it again.
    if (action === 'back' && event.repeat) return;
    act(action);
  }

  function windowKeyUp(event: KeyboardEvent) {
    if (keyAction(event) === 'back') {
      backKey = false;
      keyHold.update(false, performance.now());
      syncLoop();
    }
  }

  const key = (event: KeyboardEvent, down: boolean) => surfaceInput.key(event, down);
  const pointer = (event: PointerEvent) => surfaceInput.pointer(event);
  const pressed = (mask: number) => surfaceInput.pressed(mask);
  const wheel = (event: WheelEvent) => surfaceInput.wheel(event);

  function unmute() {
    if (!video) return;
    const updated = applyAutoplayUnmute({ userMuted, autoMuted, volume, lastNonZeroVolume });
    if (updated.autoMuted === autoMuted) return;
    autoMuted = updated.autoMuted;
    syncAudio();
  }

  function blurred() {
    windowFocused = false;
    surfaceFocused = false;
    surfaceInput.resetButtons();
    backKey = false;
    keyHold.update(false, performance.now());
    syncLoop();
    exitPointerLock();
    try {
      stream?.releaseAll();
    } catch (error) {
      console.error('Blur input release failed:', error);
    }
    try {
      if (phase === 'stream') stream?.pollPads(navigator.getGamepads?.() ?? [], performance.now(), true);
    } catch (error) {
      console.error('Blur gamepad release failed:', error);
    }
  }

  function pointed(event: PointerEvent) {
    const from = pointerSource(event.pointerType);
    if (from !== source) source = from;
  }

  function focused() {
    windowFocused = !document.hidden;
    syncLoop();
  }

  function surfaceBlurred() {
    surfaceFocused = false;
    surfaceInput.resetButtons();
    exitPointerLock();
    try {
      stream?.releaseAll();
    } catch (error) {
      console.error('Surface blur input release failed:', error);
    }
  }

  onMount(() => {
    // Edge on Xbox hands the pad to the page only when asked; it moves a pointer otherwise.
    const xbox = navigator as Navigator & { gamepadInputEmulation?: string };
    if ('gamepadInputEmulation' in xbox) xbox.gamepadInputEmulation = 'gamepad';
    canFullscreen = typeof document.documentElement.requestFullscreen === 'function';
    canPointerLock = typeof document.documentElement.requestPointerLock === 'function';
    canTouch = navigator.maxTouchPoints > 0;
    void canSharpen().then((can) => (canSharper = can));
    source = firstSource(agent, matchMedia('(pointer: coarse)').matches);
    windowFocused = initialWindowFocused();
    connectedPads = countConnectedPads();
    syncLoop();
    void connect();
  });

  onDestroy(() => {
    gone = true;
    attempt = null;
    exitPointerLock();
    cursor.reset();
    padReads.run(false);
    if (frame) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
    clearTimeout(closeMenuTimer);
    cancelPairing?.();
    stream?.close();
  });
</script>

<script module lang="ts">
  import { shouldPollGamepadLoop } from '../lib/webrtc/gamepad-loop';

  export function initialWindowFocused(): boolean {
    return typeof document !== 'undefined' && typeof document.hasFocus === 'function'
      ? document.hasFocus()
      : true;
  }

  export function isPlayGamepadPaused(hidden: boolean, windowFocused: boolean): boolean {
    return hidden || !windowFocused;
  }

  export function shouldResumePlayGamepadLoop(
    connectedPads: number,
    backKey: boolean,
    hidden: boolean,
    windowFocused: boolean,
  ): boolean {
    return !isPlayGamepadPaused(hidden, windowFocused) && shouldPollGamepadLoop(connectedPads, backKey);
  }
</script>

<svelte:window
  onkeydown={windowKey}
  onkeyup={windowKeyUp}
  onblur={blurred}
  onfocus={focused}
  onpointerdown={pointed}
  onpointermove={pointed}
  onresize={syncCursor}
  ongamepadconnected={onGamepadConnected}
  ongamepaddisconnected={onGamepadDisconnected}
  onpagehide={() => { exitPointerLock(); stream?.close(); }}
/>
<svelte:document
  onfullscreenchange={() => {
    fullscreen = !!document.fullscreenElement;
    videoRect.invalidate();
    surfaceRect.invalidate();
    syncCursor();
  }}
  onpointerlockchange={syncPointerLock}
  onpointerlockerror={onPointerLockError}
  onvisibilitychange={() => {
    if (document.hidden) blurred();
    else {
      windowFocused = initialWindowFocused();
      syncLoop();
    }
  }}
/>

<main class="media-plane" class:live class:hinted={footHints} bind:this={page}>
  {#if !live}
    <header class="top">
      <BrandMark size={40} />
      <span class="host">{host || 'Rubylight'}</span>
      {#if phase === 'library' && choice}
        {#if codecs.length > 1}
          <button class="chip" data-nav onclick={nextPicture} aria-label="Picture: {codecName(choice.codec)}, {choice.height}p, {choice.fps} fps. Press for the next codec.">
            <span class="chip-label" aria-hidden="true">Picture</span>{picture}
          </button>
        {:else}
          <span class="chip"><span class="chip-label">Picture</span>{picture}</span>
        {/if}
      {/if}
    </header>
    {#if notice && (phase === 'library' || phase === 'pair')}<p class="notice" role="alert">{notice}</p>{/if}
  {/if}

  <section class="screen" class:centred={phase !== 'library' || replacing !== null} bind:this={screen} hidden={live}>
    {#if phase === 'connecting'}
      <p class="connecting" role="status"><span class="pulse" aria-hidden="true"></span>Connecting…</p>
    {:else if phase === 'pair'}
      <PlayPairCard {pin} {name} error={pairError} onretry={pair} />
    {:else if phase === 'library' && replacing}
      <PlayReplaceCard next={replacing.app.title} running={replacing.running.title} onkeep={keepRunning} onreplace={(gesture) => replacing && start(replacing.app, true, gesture, replacing.running.id)} />
    {:else if phase === 'library'}
      <PlayLibrary {apps} {covers} {loading} locked={access.launch ? '' : HOW_TO_PLAY} onstart={(app, gesture) => start(app, true, gesture)} />
    {:else if phase === 'error'}
      <PlayErrorCard {message} onretry={connect} />
    {/if}
  </section>
  {#if !live && footHints && hintContext}
    <footer><PlayGlyphBar {source} context={hintContext} /></footer>
  {/if}

  <section class="player" hidden={!live} aria-label="Game">
    <!-- The picture takes every key and pointer event while it has the focus. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div
      class="surface"
      bind:this={surface}
      tabindex="0"
      role="application"
      aria-label="Game picture. Keys and the mouse go to the PC while it has the focus; Ctrl+Alt+Shift+Z gives the keyboard back."
      style:cursor={pointerLocked ? 'none' : showCssCursor ? cursorCss : null}
      onfocus={() => (surfaceFocused = true)}
      onkeydown={(event) => key(event, true)}
      onkeyup={(event) => key(event, false)}
      onpointermove={pointer}
      onpointerrawupdate={pointer}
      onpointerdown={pointer}
      onpointerup={pointer}
      onpointercancel={surfaceInput.cancelled}
      onwheel={wheel}
      oncontextmenu={(event) => event.preventDefault()}
      onblur={surfaceBlurred}
    >
      <video id="play-video" bind:this={video} autoplay playsinline onresize={syncCursor}></video>
      <canvas bind:this={canvas} aria-hidden="true"></canvas>
      {#if showOverlayCursor && overlayCursor}
        <img
          class="remote-cursor"
          src={overlayCursor.url}
          alt=""
          aria-hidden="true"
          style:width="{overlayCursor.width}px"
          style:height="{overlayCursor.height}px"
          style:transform="translate3d({overlayCursor.x}px, {overlayCursor.y}px, 0)"
        />
      {/if}
    </div>
    {#if surfaceFocused && source !== 'touch'}<p class="escape-hint" role="status">Ctrl+Alt+Shift+Z gives the keyboard back to this page</p>{/if}
    {#if phase === 'starting' || status}
      <PlayLaunchCurtain title={playing} cover={playingApp ? covers[playingApp.id] : ''} {host} {picture} {status} curtain={phase === 'starting'} />
    {/if}
    {#if phase === 'stream' && !menu}
      <!-- Nothing but the game shows once the first seconds have passed. -->
      {#if showAutoplayBanner}
        <p class="sound" role="status">Sound is off. Press a key or click to hear it.</p>
      {:else if sharperNotice}
        <p class="sound" role="status">{sharperNotice}</p>
      {:else if pointerLockNotice}
        <p class="sound" role="status">{pointerLockNotice}</p>
      {:else if pointerLockPref && !pointerLocked && source === 'mouse'}
        <p class="sound" role="status">Mouse lock is on. Click the picture to lock; press Esc to release.</p>
      {/if}
      {#if statsOn}<PlayStatsCapsule {stats} codec={picture} oncopy={copyDiagnostics} />{/if}
    {/if}
    {#if phase === 'stream' && screenPad && canTouch && streamAccess.controllers}
      <PlayScreenPad send={(pad) => stream?.sendScreenPad(pad, performance.now())} paused={menu} />
    {/if}
    {#if live && !menu}
      <!-- The pointer's way to the dock (during launch too); a key or a pad holds Back or Select instead. -->
      <button class="handle" class:peek={phase === 'starting' && pointing && !pointerLocked} tabindex="-1" aria-label="Stream menu" onclick={openMenu}>
        <span aria-hidden="true"></span>
      </button>
    {/if}
    {#if menu && typing}
      <PlayTypeText bind:box={menuBox} send={(message) => stream?.send(message)} onclose={closeMenu} />
    {:else if menu}
      <PlayDock
        bind:box={menuBox}
        title={playing}
        {picture}
        {codecs}
        codec={choice?.codec ?? ''}
        sizes={sizeOptions}
        size={activeSizeId}
        rates={rateOptions}
        rate={choice?.fps ?? 0}
        bitrates={bitrateOptions}
        bitrate={activeBitrate}
        recommended={isRecommended}
        {recommendedPicture}
        {muted}
        {volume}
        stats={statsOn}
        {fullscreen}
        {canFullscreen}
        pointerLock={pointerLockPref}
        canPointerLock={canPointerLock && streamAccess.mouse}
        {trackpad}
        {screenPad}
        {sharper}
        onsharper={canSharper ? toggleSharper : undefined}
        {source}
        onresume={closeMenu}
        oncodec={switchCodec}
        onsize={switchSize}
        onrate={switchRate}
        onbitrate={switchBitrate}
        onrecommended={() => void resetToRecommended()}
        oncopydiagnostics={copyDiagnostics}
        onvolume={setVolume}
        onfullscreen={toggleFullscreen}
        onpointerlock={togglePointerLock}
        ontrackpad={streamAccess.mouse ? toggleTrackpad : undefined}
        onscreenpad={streamAccess.controllers ? toggleScreenPad : undefined}
        {nintendoLayout}
        onnintendo={streamAccess.controllers ? toggleNintendo : undefined}
        dropped={droppedControls(streamAccess)}
        onmute={toggleMute}
        onstats={toggleStats}
        ontype={phase === 'stream' && streamAccess.keyboard ? () => (typing = true) : undefined}
        onchord={phase === 'stream' && streamAccess.keyboard ? pressChord : undefined}
        ondisconnect={disconnect}
        onquit={quit}
      />
    {/if}
  </section>
</main>

<style>
  main {
    display: flex;
    flex-direction: column;
    gap: 1.5em;
    min-height: 100vh;
    min-height: 100dvh;
    box-sizing: border-box;
    /* TVs crop the edges of the picture. */
    padding: 5vh 5vw;
    background-repeat: no-repeat;
    font-size: clamp(18px, 1.5vw, 32px);
  }
  main.hinted { padding-bottom: 0; }
  main.live {
    padding: 0;
  }
  .top { display: flex; align-items: center; gap: 0.75em; font-weight: var(--weight-semibold); }
  .host {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    font-family: var(--font-display);
    font-size: 1.15em;
    letter-spacing: var(--tracking-tight);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  [hidden] { display: none !important; }
  button { font: inherit; color: inherit; cursor: pointer; }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 0.6em;
    min-height: max(44px, 2.4em);
    box-sizing: border-box;
    padding: 0.3em 0;
    border: 0;
    border-radius: var(--radius);
    background: none;
    color: var(--media-ink-2);
    font-size: 0.8em;
    font-variant-numeric: tabular-nums;
    font-weight: var(--weight-semibold);
    white-space: nowrap;
    transition: background-color var(--duration-fast) var(--ease-standard);
  }
  button.chip {
    padding-inline: 1.1em;
    background: var(--media-control);
    color: var(--media-ink);
  }
  button.chip:hover {
    background: var(--media-control-hover);
  }
  .chip-label {
    color: var(--media-idle);
  }
  .chip:focus {
    outline: 3px solid var(--media-focus);
    outline-offset: 4px;
  }
  .screen {
    flex: 1 0 auto;
    min-width: 0;
  }
  .screen.centred {
    display: grid;
    align-content: center;
    min-height: 70vh;
  }
  p {
    margin: 0;
  }
  .notice {
    align-self: flex-start;
    padding: 0.6em 1em;
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--media-warn) 14%, var(--media-panel));
    color: var(--media-ink);
    font-size: 0.85em;
  }
  .connecting {
    display: flex;
    align-items: center;
    justify-self: center;
    gap: 0.7em;
    color: var(--media-ink-2);
  }
  .pulse {
    flex: none;
    width: 0.6em;
    height: 0.6em;
    border-radius: var(--radius-pill);
    background: var(--media-accent-text);
    animation: breathe var(--pulse-duration) var(--ease-standard) infinite alternate;
  }
  @keyframes breathe { to { opacity: 0.3; } }
  /* In-flow footer: pinned to the bottom edge on 100dvh TV/desktop screens and
     resting cleanly beneath the last game card on scrollable phone layouts. */
  footer {
    margin-top: auto;
    margin-inline: -5vw;
    padding: 0.9em 5vw max(2.4vh, env(safe-area-inset-bottom));
    background: var(--media-bg);
  }
  .player { position: fixed; inset: 0; background: var(--media-black); }
  .surface { position: absolute; inset: 0; overflow: hidden; outline: none; touch-action: none; }
  /* The picture swallows the keyboard, so its focus ring sits inside the picture where it is seen. */
  .surface:focus-visible { outline: none; box-shadow: var(--ring-media-focus); }
  .escape-hint {
    position: absolute;
    bottom: max(3vh, env(safe-area-inset-bottom));
    left: 50%;
    z-index: var(--z-raised);
    transform: translateX(-50%);
    max-width: 90vw;
    box-sizing: border-box;
    margin: 0;
    padding: 0.5em 1em;
    border-radius: var(--radius-pill);
    background: var(--media-panel);
    box-shadow: var(--media-shadow);
    color: var(--media-ink);
    font-size: 0.8em;
    text-align: center;
    pointer-events: none;
  }
  video { width: 100%; height: 100%; object-fit: contain; pointer-events: none; }
  canvas { position: absolute; visibility: hidden; pointer-events: none; }
  .remote-cursor { position: absolute; left: 0; top: 0; pointer-events: none; user-select: none; will-change: transform; }
  /* Over the picture: solid decks, never a blur. */
  .sound {
    position: absolute;
    top: max(3vh, env(safe-area-inset-top));
    left: 50%;
    z-index: var(--z-raised);
    transform: translateX(-50%);
    max-width: 90vw;
    box-sizing: border-box;
    padding: 0.6em 1.1em;
    border-radius: var(--radius-pill);
    background: var(--media-panel);
    box-shadow: var(--media-shadow);
    color: var(--media-ink);
    font-size: 0.85em;
    text-align: center;
    pointer-events: none;
  }
  /* The handle: a strip at the top edge that shows a grip under the pointer. */
  .handle {
    position: absolute;
    top: 0;
    left: 50%;
    z-index: var(--z-raised);
    display: grid;
    place-items: start center;
    width: min(12em, 60vw);
    height: 44px;
    padding: var(--space-2) 0 0;
    border: 0;
    background: none;
    opacity: 0;
    transform: translateX(-50%);
    transition: opacity var(--duration-base) var(--ease-standard);
  }
  .handle span {
    width: 4em;
    height: 8px;
    border: 1px solid var(--media-line-strong);
    border-radius: var(--radius-pill);
    background: var(--media-ink-2);
    box-shadow: var(--media-shadow);
  }
  .handle:hover, .handle:focus-visible, .handle.peek { opacity: 1; }
  @media (max-width: 600px) { .chip-label { display: none; } }
  @media (prefers-reduced-motion: reduce) {
    .pulse { animation: none; }
    .handle { transition: none; }
  }
</style>
