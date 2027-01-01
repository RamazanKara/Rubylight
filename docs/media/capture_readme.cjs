// The captures the README's pictures and films are made of: the console, its browser pages, the panel on a Steam Deck and
// the website's racing game. Every request is answered here, so no host is contacted.
//
// node docs/media/capture_readme.cjs <outdir> [game|stills|browser|decky|films|mcp|all]
//
// docs/media/README.md names what has to be installed and what the other captures are. This one takes the made-up host,
// devices and streams from capture_console.cjs, and the games from Nightjar's sample library.
//
//   game     <outdir>/game/<name>/0000.png, ...    the game, drawn frame by frame
//   stills   <outdir>/stills/<name>.png            pages of the console, or a part of one
//   browser  <outdir>/browser/<name>.png           /guest and /work. They show the game, so `game` comes first.
//   decky    <outdir>/decky/panel.png              after `npm run preview` in rust/decky
//   films    <outdir>/films/<name>/frames.txt      the console in motion
//   mcp      <outdir>/mcp/<theme>/timeline.json    not in `all`: the frames Nightjar's own assistant picture stands on
//
// Take only some again with README_GAMES, README_STILLS, README_BROWSER or README_FILMS, each a list of names.
// README_ROUTES=1 lists the requests no fixture answers, README_TIMEOUT=8000 fails sooner while an entry in `stills` is
// being changed, and README_NOW=2026-12-29T13:28 sets the clock, so a picture taken later agrees with the others.
// CONSOLE_DIST=rust/web/dist takes the console `npm run build` wrote instead of compiling it page by page.
//
// The script finds things by the words on the page. When a page changes, change the entry in `stills`: its state, what
// to press first, and what the picture ends with.
//
// No picture shows a real address, a MAC or a pairing code, and the build version is left out, so the pictures stay
// current across releases.
const fs = require('node:fs');
const path = require('node:path');
const { createRequire } = require('node:module');
const { pathToFileURL } = require('node:url');
const film = require('./capture_console.cjs');
const fakeStream = require('../../rust/web/scripts/fake-stream.cjs');
const fakeWork = require('../../rust/web/scripts/fake-work.cjs');

const out = path.resolve(process.argv[2] || 'readme-media');
const what = process.argv[3] || 'all';
/** README_NOW: the moment the pictures show, in local time. Without it this evening, whatever the hour they are taken at. */
const MOMENT = new Date(process.env.README_NOW ?? `${new Date().toLocaleDateString('sv-SE')}T20:15`).getTime();
const now = Math.floor(MOMENT / 1000);
/** README_TIMEOUT: how long a control may take to appear, in milliseconds. */
const TIMEOUT = process.env.README_TIMEOUT ? Number(process.env.README_TIMEOUT) : undefined;

/** What the PC and everything else is called, as on the website and in Nightjar's README. */
const PC = 'Gaming PC';
// Nightjar's sample library, read from its demo: title, store, installed. Its covers are numbered in that order.
const sample = path.join(film.repo, 'client', 'app', 'src', 'debug');
const DAY = 86_400;
const playedDaysAgo = { 'Racing Game': 0, 'Open World': 1, 'Ocean Explorer': 3, 'Space Sim': 9, Brightwater: 12, Tidebreaker: 20, 'Wild Meridian': 45 };
const library = fs.readFileSync(path.join(sample, 'java/com/limelight/demo/DemoConsole.java'), 'utf8')
  .split('LIBRARY = {')[1].split('};')[0].split('\n').map((line) => line.trim()).filter((line) => line.startsWith('{"'))
  .map((line) => line.replace(/^\{|\},?.*$/g, '').split(', ').map((field) => (field === 'null' ? null : field.replaceAll('"', ''))))
  .map(([name, store, installed], at) => ({
    uuid: `game-${at + 1}`, name, cmd: '', 'working-dir': '', 'prep-cmd': [], 'image-path': `covers/${at + 1}.jpg`,
    ...(store ? { 'launcher-source': store, 'launcher-id': `${at + 1}`, 'synced-by': 'launcher' } : {}),
    ...(installed === '1' ? {} : { 'not-installed': true }),
    ...(name in playedDaysAgo ? { 'last-played': now - 600 - playedDaysAgo[name] * DAY } : {}),
  }));
const GAME = library.find((game) => game.name === 'Racing Game');
/** The guides' pictures and the frames for Nightjar's own test keep the product film's games. */
const filmLibrary = film.library.map((game, i) => ({ ...game, 'launcher-source': 'steam', 'launcher-id': game.uuid, 'synced-by': 'launcher', 'last-played': now - (i + 1) * 43_200 }));
/** A game's cover on this PC, or null for a game without one. */
function coverFile(uuid) {
  const number = /^game-(\d+)$/.exec(uuid)?.[1];
  const file = number ? path.join(sample, 'assets/demo/art', `${number}.jpg`) : path.join(film.covers, `${uuid.replace(/-coop$/, '')}.webp`);
  return fs.existsSync(file) ? file : null;
}

// A running stream, with live pipeline rates and telemetry history.
const running = (uuid, name, size) => ({
  ...film.streamOf(uuid, name, { ...size, capture_backend: 'idd-push', chroma: '420', bit_depth: 10, rtt_ms: 2.5, jitter_ms: 0.37 }),
  pipeline_rates: {
    source_mhz: 120_000,
    capture_mhz: 119_900,
    submit_mhz: 119_900,
    output_mhz: 119_900,
    repeat_mhz: 0,
    window_ms: 5_000,
  },
  stutter: { windows: 507, pictures: 304_200, late_pictures: 0, lost_ms: 0, dominant: null,
    stages: [], not_measured: ['game', 'network', 'decode', 'present'] },
});
// The phone in the pictures, in its own shape.
const stream = running('phone', 'Phone', { width: 2400, height: 1080 });
// With the console on a phone, the game plays on the TV.
const tvStream = running('tv', 'Living room TV', { width: 3840, height: 2160 });

// Stream DVR: the replay buffer of the running stream and the clips saved from earlier ones, newest first.
const GB = 1024 ** 3;
const clip = (ago, app_title, seconds, kind, extra = {}) => ({
  id: `clip-${String(ago).padStart(8, '0')}`, app_title, created_unix_ms: (now - ago) * 1000, duration_ms: seconds * 1000,
  width: 2560, height: 1440, fps: 120, codec: 'hevc', hdr: true, container: 'mp4', size_bytes: Math.round(seconds * 7_300_000),
  kind, recovered: false, ...extra,
});
const clips = [
  clip(420, 'Racing Game', 60, 'replay', { codec: 'av1' }),
  clip(2_700, 'Ocean Explorer', 30, 'replay'),
  clip(23_400, 'Space Sim', 312, 'manual', { width: 3840, height: 2160, fps: 60, codec: 'av1', size_bytes: 1_610_000_000 }),
  clip(97_000, 'Open World', 90, 'replay', { hdr: true, codec: 'hevc' }),
  clip(183_000, 'Retro Arcade', 45, 'replay', { width: 1280, height: 800, fps: 90, hdr: false }),
];
const clipBytes = clips.reduce((sum, c) => sum + c.size_bytes, 0);
const dvr = (streaming) => ({
  enabled: true, state: streaming ? 'armed' : 'off', reason: streaming ? 'none' : 'not_streaming',
  ring_buffered_secs: streaming ? 120 : 0, ring_capacity_secs: 120, recording: false, recording_elapsed_secs: 0,
  quota_used_bytes: clipBytes, quota_limit_bytes: 20 * GB, clips_dir_available: true, container: 'mp4',
  clips_dir: 'D:\\Clips',
});

// Sample MCP agent lease for the README's still and film. Its actions are worded as the host's guard and bridge log them
// (mcp_ipc/guard.rs, mcp_bridge.rs): how much was typed and never what, and a picture only as a frame.
const mcpAgentActions = [
  { timestamp_ms: (now - 18) * 1000, tool: 'agent_control', summary: 'session approved', outcome: 'allowed' },
  { timestamp_ms: (now - 14) * 1000, tool: 'screen_capture', summary: 'frame', outcome: 'allowed' },
  { timestamp_ms: (now - 9) * 1000, tool: 'mouse_action', summary: 'Click', outcome: 'allowed' },
  { timestamp_ms: (now - 5) * 1000, tool: 'keyboard_type', summary: '7 chars', outcome: 'allowed' },
  { timestamp_ms: (now - 2) * 1000, tool: 'screen_capture', summary: 'frame', outcome: 'allowed' },
];
const mcpTakenOver = { tool: 'panic_kill_switch', summary: 'panic hotkey triggered; all inputs released', outcome: 'preempted' };
const mcpAgentReady = {
  active: false, paused: false, awaiting_approval: false, killed: false,
  hotkey: 'Ctrl+Alt+Esc', takeover_hotkey_registered: true, cooldown_remaining_ms: 0, recent_actions: [],
};
const mcpAgentApproval = {
  active: false, paused: false, awaiting_approval: true, killed: false, pending_request_id: 'demo-request',
  hotkey: 'Ctrl+Alt+Esc', takeover_hotkey_registered: true, cooldown_remaining_ms: 0, recent_actions: [],
};
const mcpAgentActive = {
  active: true, paused: false, awaiting_approval: false, killed: false,
  hotkey: 'Ctrl+Alt+Esc', takeover_hotkey_registered: true, cooldown_remaining_ms: 0, recent_actions: mcpAgentActions,
};
const mcpSettingsConfig = {
  mcp_computer_use_enabled: true,
  mcp_require_session_approval: true,
  mcp_panic_hotkey: 'Ctrl+Alt+Esc',
  mcp_human_takeover_cooldown_ms: 5000,
  mcp_max_actions_per_sec: 10,
  mcp_spectator_virtual_display: true,
};

// Work access is independent of permission to play. All IDs, readings and sessions are fixtures.
function workstations(active, agent = null) {
  const none = {
    view: false, control: false, wan: false, terminal: false, clipboard_read: false, clipboard_write: false,
    files_read: false, files_write: false, playback: false, microphone: false, webcam: false, printer: false,
    usb: false, tablet: false, notifications: false, require_approval: false, security_key: false,
  };
  const grant = { ...none, view: true, control: true, terminal: true, clipboard_read: true, clipboard_write: true,
    files_read: true, files_write: true, playback: true, notifications: true };
  return {
    enabled: true, background_mode: 'workstation',
    setup_state: 'ready',
    setup_message: 'Work is ready.',
    provisioning_revision: 3,
    capabilities: {
      security_key: false, wheel_input: true, pen_input: false, clipboard_image: true,
      files_download: true, multi_app: true, microphone: true, desktop_presentation: true,
    },
    provisioning: {
      enabled: true, port: 55421, playback: true, microphone: false, presentation_default: 'apps',
      applications: [
        { id: 1, name: 'Code Studio', path: 'C:\\Program Files\\Code Studio\\CodeStudio.exe' },
        { id: 2, name: 'Vector Pro', path: 'C:\\Program Files\\Vector Pro\\VectorPro.exe' },
        { id: 3, name: 'Notes', path: 'C:\\Program Files\\Notes\\Notes.exe' },
      ],
      shared_folders: [
        { id: 1, name: 'Project Files', path: 'D:\\Projects', read_only: false },
        { id: 2, name: 'Reference Assets', path: 'D:\\Assets', read_only: true },
      ],
    },
    checks: [
      { id: 'os', state: 'pass', title: 'Windows edition', detail: 'Windows 11 Pro verified.' },
      { id: 'child_sessions', state: 'pass', title: 'Child sessions', detail: 'Isolated child session ready.' },
      { id: 'audio', state: 'pass', title: 'Audio isolation', detail: 'Separate virtual speakers verified.' },
      { id: 'input', state: 'pass', title: 'Input & clipboard', detail: 'Pinned input and private clipboard verified.' },
    ],
    access: { revision: 1, profile: 'balanced', activity: [], devices: [
      { id: 'a'.repeat(64), name: 'Laptop', enabled: true, grant: { ...grant, require_approval: true } },
      { id: 'b'.repeat(64), name: 'Tablet', enabled: true, grant: { ...none, view: true, require_approval: true } },
      { id: 'c'.repeat(64), name: 'Handheld', enabled: true, grant: none },
    ] },
    ...(agent ? { agent } : {}),
    session: active ? {
      generation: 1, phase: 'active', started_at_ms: (now - 820) * 1000,
      presentation: 'apps', presentation_label: 'Editor and Terminal',
      controller: { id: 'laptop', name: 'Laptop', role: 'controller', path: 'lan', connected_at_ms: (now - 800) * 1000 },
      viewers: [{ id: 'tablet', name: 'Tablet', role: 'viewer', path: 'lan', presentation: 'single_app',
        presentation_label: 'Editor', connected_at_ms: (now - 315) * 1000 }],
      affected_apps: ['Editor', 'Terminal'],
      telemetry: { cpu: { value: 12, unit: '%', scope: 'Work session' },
        gpu: { value: 8, unit: '%', scope: 'Work encoder' },
        ram: { value: 2048, unit: 'MiB', scope: 'Work apps' },
        bandwidth: { value: 18, unit: 'Mbps', scope: 'Work stream' } },
      ...(agent ? { agent } : {}),
    } : null,
  };
}

// Private networks: one Tailscale and two ZeroTier memberships. The names, IDs and addresses are made up; the
// addresses come from the documentation ranges, so they lead nowhere.
const privateNetworks = {
  enabled: true, tailscale: true, zerotier: true, profiles: [
    { id: 'tail', provider: 'tailscale', network: 'Home tailnet', state: 'online', detail: 'gaming-pc.example.net', acceptRoutes: false },
    { id: 'zt-1', provider: 'zerotier', network: 'a1b2c3d4e5f60001', state: 'online', detail: '192.0.2.24', acceptRoutes: false },
    { id: 'zt-2', provider: 'zerotier', network: 'a1b2c3d4e5f60002', state: 'online', detail: '198.51.100.24', acceptRoutes: true },
  ],
};
const internetPlay = {
  enabled: true, portMapping: true, externalIp: '203.0.113.24',
  mapping: { enabled: true, method: 'UPnP', externalIpv4: '203.0.113.24', failed: [], error: null, ipv6Method: null, ipv6Pinholes: 0, ipv6Error: null,
    mapped: [{ protocol: 'UDP', port: 47998 }, { protocol: 'TCP', port: 47984 }] },
  rendezvous: { public: [], nat: 'cone', stunError: null, dhtError: null, devices: 4, published: 4, paths: [], pathErrors: [] },
  notes: [],
};
// Invites for friends: one link not used yet and one friend's device paired from a link.
const invites = {
  links: [{ id: 1, permission: 'controller', created: now - 3600, expires: now + 23 * 3600 }],
  friends: [{ uuid: 'friend-1', name: 'Sam’s phone', permission: 'controller', until: now + 3 * 86_400 }],
  max_links: 8, default_seconds: 86_400,
};

// Browser guests: a friend in the game, and the link the next one gets. Nobody lives at that address.
const guests = (streaming) => ({
  streaming, max_guests: 4, port: 47995, media_ports: [47996], invites: [],
  guests: streaming ? [{ id: 1, name: 'Sam', permission: 'controller-keyboard-mouse', invite: 1 }] : [],
});
const guestInvite = { token: '5f0c9a7e31d84b26a1f7c03e9d52b864', invite: { id: 2, permission: 'controller-keyboard-mouse', expires: now + 86_400 + 30, internet: false } };

function privacyCurtainFor(scene, streaming) {
  if (scene.curtain) return scene.curtain;
  if (!streaming) {
    return { status: true, mode: 'off', active: false, emergency_dismissed: false, can_toggle: false, monitors_covered: 0 };
  }
  const mode = scene.curtainMode ?? 'blank';
  return {
    status: true,
    mode,
    active: mode !== 'off',
    emergency_dismissed: false,
    can_toggle: true,
    monitors_covered: mode !== 'off' ? 1 : 0,
  };
}

/** `film.answer` plus the replies the README's pages read. `state` is read on every request, so a tour can change it. */
function answer(state) {
  return (url) => {
    const scene = state.scene;
    const streaming = !!(scene.streams && scene.streams.length);
    if (url.pathname === '/api/workstations') return workstations(scene.activeWork, scene.agent ?? null);
    if (url.pathname === '/api/privacy-curtain') return privacyCurtainFor(scene, streaming);
    if (url.pathname === '/api/private-networks') return privateNetworks;
    if (url.pathname === '/api/internet-play') return internetPlay;
    if (url.pathname === '/api/session-guests/invites') return invites;
    if (url.pathname === '/api/guests') return guests(streaming);
    if (url.pathname === '/api/guests/addresses') return { addresses: ['192.0.2.20'] };
    // The launch and the game's id are what "Continue here" needs to move the stream to this browser.
    if (url.pathname === '/api/session/status' && scene.app) {
      const entry = (scene.apps ?? []).find((game) => game.name === scene.app);
      return { status: true, launch: '00000000-0000-4000-8000-000000000001', activeSessions: scene.streams?.length ?? 0, appRunning: true,
        appName: scene.app, paused: false, running: true, app: { name: scene.app, id: 1, uuid: entry?.uuid } };
    }
    if (url.pathname === '/api/dvr') return dvr(streaming);
    if (url.pathname === '/api/dvr/clips') {
      return { clips, next_cursor: null, quota_used_bytes: clipBytes, quota_limit_bytes: 20 * GB };
    }
    if (url.pathname === '/api/session/suspend') {
      return streaming
        ? { status: true, state: 'ready', reason: 'none', message: null, app_title: scene.app, suspended_count: 0 }
        : { status: true, state: 'unavailable', reason: 'no_game', message: null, app_title: null, suspended_count: 0 };
    }
    // Away wake relay on, with one always-on computer that checked in a few minutes ago.
    if (url.pathname === '/api/wake-relay') {
      return { enabled: true, epoch: 1, relays: [{ id: 'a'.repeat(64), name: 'Mini PC', enrolled_unix: now - 9 * 86_400, last_seen_unix: now - 160 }] };
    }
    if (url.pathname === '/api/config') return { sunshine_name: PC, webrtc_server: 'enabled', ...(scene.config || {}) };
    if (url.pathname === '/api/clients/list') {
      return { status: true, clients: [
        // Co-op offers the tablet the free slot, not two devices at once.
        ...(scene.coop ? [] : [{ uuid: 'phone', name: 'Phone', enabled: true, perm: film.clients[0].perm }]),
        film.clients[1], { ...film.clients[0], name: 'Handheld' }, film.clients[2],
        { uuid: 'tablet', name: 'Tablet', enabled: true, perm: film.clients[1].perm, coop_join: false },
      ].filter((client) => client.uuid !== scene.without).map((client) => ({ ...client, connected: (scene.streams ?? []).some((item) => item.uuid === client.uuid) })) };
    }
    if (url.pathname === '/api/metadata') {
      const workActive = Boolean(scene.activeWork);
      return {
        ...film.metadata,
        host_name: PC,
        ...(scene.mac ? { platform: 'macos', host_name: 'MacBook', encoder_status: { ...film.metadata.encoder_status, av1: false, pyrowave: false } } : {}),
        paired_devices: 5,
        workstation: {
          enabled: true,
          readiness: 'ready',
          phase: workActive ? 'active' : 'idle',
          ...(workActive ? { controller: 'Laptop', viewers: ['Tablet'], viewer_count: 1 } : {}),
          ...(scene.agent ? { agent: scene.agent } : {}),
        },
        // From the documentation range: pairing offers its QR code only to a PC with an address, and HIDE_VERSION hides it.
        pc_address: '192.0.2.20',
        pc_addresses: ['192.0.2.20'],
        audio_sinks: [{ id: 'speakers', name: 'Speakers', description: '', adapter: '', default: true, virtual_sink: false }],
        webrtc: { enabled: true, running: true },
      };
    }
    const reply = film.answer(scene)(url);
    // README_ROUTES=1 lists the routes no fixture answers, so a new console page shows what it still needs.
    if (process.env.README_ROUTES && reply.available === false && Object.keys(reply).length === 3) console.log(`  fallback ${url.pathname}`);
    return reply;
  };
}

const coopEntry = { ...filmLibrary.find((game) => game.name === film.coopGame), uuid: 'turbo-critters-coop', name: `${film.coopGame} (Co-op)` };
const coopStreams = film.coopStreams.map((item) => (item.uuid === 'deck' ? { ...item, device_name: 'Handheld' } : item));
const idle = { apps: library };
// A TV waits for its PIN.
const pairing = { ...idle, pending: [{ uniqueid: 'bedroom', name: 'Bedroom TV', age_seconds: 6 }] };
const live = { apps: library, streams: [stream], app: GAME.name, curtainMode: 'off' };
const onTv = { ...live, streams: [tvStream] };
// Co-op with two devices in, one of them away, and one paired device that may not join yet.
const coopSession = film.coop.sessions[0];
const coopAway = { ...film.coop, sessions: [{ ...coopSession, players: [
  { slot: 0, device: 'tv', name: 'Living room TV', away: false },
  { slot: 1, device: 'deck', name: 'Handheld', away: true, rejoin_in: 84 },
  { slot: 2, device: null, name: null, away: false },
  { slot: 3, device: null, name: null, away: false },
] }] };
const sourceRate = { ...stream, pipeline_rates: { source_mhz: 48_200, capture_mhz: 48_200, submit_mhz: 48_200, output_mhz: 48_200, repeat_mhz: 0, window_ms: 5_000 }, warnings: [{ code: 'source_rate', message: 'The game is rendering about 48 fps, below the 120 fps this stream can show, so the picture cannot run smoother than that. '
  + "Raise the game's own frame-rate cap, lower its resolution or graphics settings, or lower the stream's frame rate to match." }],
  performance: { ...stream.performance, fps: 48.2, bitrate_mbps: 31.4,
    history: stream.performance.history.map((sample) => ({ ...sample, fps: sample.fps * 0.4, bitrate_mbps: sample.bitrate_mbps * 0.54 })) } };

// How people find things: the words on the page, not its classes.
const press = (page, name) => page.getByRole('button', { name }).first().click();
/** A part of a page by its heading: the smallest section that holds it. */
const part = (page, name) => page.locator('section').filter({ has: page.getByRole('heading', { name, exact: true }) }).last();
/** Nothing in a picture has the keyboard's ring: the pages move the focus for the person they lead. */
const streamCard = (page) => page.getByRole('article', { name: 'Stream to Phone' });
const unfocus = (page) => page.evaluate(() => document.activeElement?.blur());
/**
 * Each still: the console page, the mocked state and what to do before the picture (`act`).
 *
 * The console is `window` CSS pixels wide, and its words stay readable where that is not much more than the picture gets.
 * `crop` leaves out everything around `from` and `to`. It ends between two rows (`above`, `below`), never through one,
 * and its sides are those of `sides`. `element` pictures only that part of the page, from its top left, in the shape
 * `guide` gives.
 */
const details = (page) => page.getByRole('region', { name: 'Stream details' });
// A Mac has other stores, and sends HEVC.
const onMac = { ...onTv, mac: true, apps: library.filter((game) => ['steam', 'epic', 'gog', undefined].includes(game['launcher-source'])),
  streams: [running('tv', 'Living room TV', { width: 3840, height: 2160, fps: 60, hdr: false, video_format: 1, encoder: 'videotoolbox', capture_backend: 'screencapturekit' })] };
/** The word DEMO beside a name, for a picture of readings that stands in a guide. The README says it once, for all of its own. */
const demo = (locator) => locator.evaluate((node) => {
  const badge = document.createElement('span');
  badge.textContent = 'DEMO';
  badge.style.cssText = 'display:inline-block;margin-left:10px;padding:0 8px;border-radius:99px;font-size:11px;line-height:20px;'
    + 'letter-spacing:.06em;vertical-align:2px;color:var(--ink-2);border:1px solid var(--line-strong)';
  node.append(badge);
});
const PHONE = 390;
// Close-ups for the small pictures: a narrow window, whose words stay readable there, yet wide enough for rows of one line.
const NEAR = 450;
const stills = {
  // The stream that plays, from its name to its figures.
  'near-live': { path: '/', scene: live, window: PHONE, scale: 3, crop: true, pad: 0, above: 14, below: 16, sides: (page) => page.getByRole('region', { name: 'Live stream' }),
    from: (page) => page.getByText(/^Playing on/).first(), to: (page) => page.locator('button.quality') },
  // The same once the TV has the game.
  'near-live-tv': { path: '/', scene: onTv, window: PHONE, scale: 3, crop: true, pad: 0, above: 14, below: 16, sides: (page) => page.getByRole('region', { name: 'Live stream' }),
    from: (page) => page.getByText(/^Playing on/).first(), to: (page) => page.locator('button.quality') },
  // Where a frame's time goes on the PC.
  'near-time': { path: '/', scene: live, window: NEAR, scale: 3, crop: true, pad: 0, above: 10, below: 12, act: (page) => press(page, 'Stream details'), sides: details,
    from: (page) => page.locator('.trace.host'), to: (page) => page.locator('.legend') },
  // How devices outside the home find this PC.
  'near-internet': { path: '/settings/network', scene: { ...idle, config: { internet_play: true } }, window: NEAR, scale: 3, crop: true, pad: 16, above: 16, below: 16,
    from: (page) => page.locator('dl.facts').first(), to: (page) => page.locator('dl.facts').first() },
  // The last two minutes, ready to save.
  'near-replay': { path: '/clips', scene: live, window: NEAR, scale: 3, crop: true, pad: 0, sides: (page) => part(page, 'Instant Replay'),
    from: (page) => page.locator('.dvr-live').locator('xpath=..'), to: (page) => page.locator('.dvr-live').locator('xpath=..') },
  // A wall of covers.
  'near-games': { path: '/library', scene: idle, window: 1240, scale: 2, crop: true, pad: 0, above: 2, below: 2, sides: (page) => page.locator('.library-grid, .grid').first(),
    from: (page) => page.getByRole('link', { name: /Racing Game/ }).first(), to: (page) => page.getByRole('link', { name: /Skybound/ }).first() },
  // Pairing: the code, then the device that scanned it. A TV shows a PIN instead.
  'near-code': { path: '/devices?pair=qr', scene: idle, window: NEAR, scale: 3, crop: true, pad: 16, act: unfocus, from: (page) => page.locator('.qr-way'), to: (page) => page.locator('.qr-way') },
  'near-paired': { path: '/devices?pair=qr', scene: { ...idle, without: 'phone' }, window: NEAR, scale: 3, crop: true, pad: 16,
    act: async (page, state) => { await page.waitForTimeout(600); state.scene = { ...state.scene, without: null }; await page.locator('.welcome').waitFor(); await unfocus(page); },
    from: (page) => page.locator('.welcome'), to: (page) => page.locator('.welcome') },
  'near-pin': { path: '/devices?pair=pin', scene: pairing, window: NEAR, scale: 3, crop: true, pad: 16, above: 18, below: 18, act: unfocus,
    sides: (page) => page.locator('details.access'), from: (page) => page.getByText('Enter a PIN').first(), to: (page) => page.getByRole('button', { name: 'Pair device' }) },
  // A link for a friend, for a game in their browser.
  'near-invite': { path: '/stream', scene: live, window: PHONE, scale: 3, crop: true, pad: 0,
    act: async (page) => {
      await page.evaluate(() => localStorage.setItem('butterpollo.guest-address', 'gaming-pc.example.net:47995'));
      await press(page, 'Invite');
      await press(page, 'Create link');
      await page.getByText('Copy link').waitFor();
      await unfocus(page);
    },
    from: (page) => page.getByRole('dialog'), to: (page) => page.getByRole('dialog') },
  // The same console on a Mac.
  'mac-home': { path: '/', scene: onMac, mac: true, window: 1216, min: 760 },
  // The guides' pictures (docs/media/showcase): one part of a page.
  'guide-coop-ready': { path: '/library/turbo-critters', scene: { apps: filmLibrary }, window: 1216, crop: true, act: (page) => press(page, 'Edit game'),
    from: (page) => part(page, 'Play together'), to: (page) => part(page, 'Play together') },
  'guide-coop-home': { path: '/', scene: { apps: [...filmLibrary, coopEntry], streams: coopStreams.slice(0, 1), app: coopEntry.name, coop: coopAway },
    guide: [1440, 619], window: 1475, element: (page) => part(page, film.coopGame) },
  // The card a stream has when more than one device plays, without the lines that part it from the cards around it.
  'guide-source-rate': { path: '/', scene: { ...live, streams: [coopStreams[0], sourceRate] }, window: 1216, crop: true, pad: 18, above: 14, below: 2,
    act: (page) => demo(streamCard(page).getByRole('heading').first()),
    from: (page) => streamCard(page).getByRole('button', { name: 'Leave' }), to: (page) => streamCard(page).locator('details').first() },
};

/** What a page takes for the time. Its timers stay its own, so a notice in a film lasts as long as it does for a player. */
const CLOCK = (ahead) => {
  const Real = Date;
  globalThis.Date = class extends Real {
    constructor(...at) { super(...(at.length ? at : [Real.now() + ahead])); }
    static now() { return Real.now() + ahead; }
  };
};

async function open(browser, base, { width, height, scale, theme }, state) {
  // English dates and numbers, whatever the capturing PC's language.
  const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: scale, colorScheme: theme, locale: 'en-US' });
  // Its own browser opens the console there, so the keys on it are a Mac's.
  if (state.scene.mac) await context.addInitScript(() => Object.defineProperty(navigator, 'platform', { get: () => 'MacIntel' }));
  await context.addInitScript(CLOCK, MOMENT - Date.now());
  await context.addInitScript((value) => {
    try { localStorage.setItem('butterpollo.theme', value); } catch { /* the console falls back to system */ }
  }, theme);
  const page = await context.newPage();
  // Vite compiles a page's modules on first use, which can take a while under parallel build load.
  page.setDefaultTimeout(TIMEOUT ?? 90_000);
  const errors = [];
  page.on('pageerror', (error) => errors.push(process.env.TOUR_DEBUG ? error.stack : error.message));
  const reply = answer(state);
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== base) {
      errors.push(`blocked a request outside the console: ${url.origin}`);
      return route.abort();
    }
    if (!url.pathname.startsWith('/api/')) return route.continue();
    if (route.request().method() !== 'GET') {
      // Devices asks for a pairing code as it opens: the film's pattern, which encodes nothing and has no address.
      if (url.pathname === '/api/pairing/qr') {
        return route.fulfill({ json: { ...film.pairingCodes, name: PC, codes: film.pairingCodes.codes.map((code) => ({ ...code, address: '' })) } });
      }
      // Saved settings stay for the rest of the tour.
      if (url.pathname === '/api/config') {
        state.scene = { ...state.scene, config: { ...state.scene.config, ...route.request().postDataJSON() } };
        return route.fulfill({ json: { status: true, restart_required: false, warning: null } });
      }
      if (url.pathname === '/api/guests/invite') return route.fulfill({ json: guestInvite });
      if (url.pathname === '/api/privacy-curtain/mode') {
        let body = {};
        try { body = route.request().postDataJSON() || {}; } catch { /* ignore */ }
        const mode = body.mode || 'off';
        state.scene = {
          ...state.scene,
          curtainMode: mode,
          curtain: { status: true, mode, active: mode !== 'off', emergency_dismissed: false, can_toggle: true, monitors_covered: mode !== 'off' ? 1 : 0 },
        };
        return route.fulfill({ json: state.scene.curtain });
      }
      if (url.pathname === '/api/privacy-curtain/dismiss') {
        state.scene = {
          ...state.scene,
          curtainMode: 'off',
          curtain: { status: true, mode: 'off', active: false, emergency_dismissed: true, can_toggle: true, monitors_covered: 0 },
        };
        return route.fulfill({ json: state.scene.curtain });
      }
      if (url.pathname === '/api/workstations') {
        let body = {};
        try { body = route.request().postDataJSON() || {}; } catch { /* ignore */ }
        const current = state.scene.agent || { ...mcpAgentReady };
        let nextAgent = current;
        if (body.action === 'approve_agent') {
          nextAgent = { ...mcpAgentActive };
        } else if (body.action === 'pause_agent') {
          nextAgent = { ...current, active: false, paused: true, awaiting_approval: false, killed: false };
        } else if (body.action === 'takeover_agent') {
          nextAgent = { ...current, active: false, paused: false, awaiting_approval: false, killed: true,
            recent_actions: [...current.recent_actions, { ...mcpTakenOver, timestamp_ms: (now + 4) * 1000 }] };
        } else if (body.action === 'deny_agent') {
          nextAgent = { ...current, active: false, paused: false, awaiting_approval: false, killed: false, recent_actions: [] };
        } else if (body.action === 'reset_agent') {
          nextAgent = { ...mcpAgentReady };
        }
        state.scene = { ...state.scene, agent: nextAgent };
        return route.fulfill({ json: { status: true, agent: nextAgent } });
      }
      return route.fulfill({ json: { status: true } });
    }
    const cover = /^\/api\/apps\/([a-z0-9-]+)\/cover$/.exec(url.pathname);
    if (cover) {
      const file = coverFile(cover[1]);
      if (!file) return route.fulfill({ status: 404, body: '' });
      return route.fulfill({ contentType: file.endsWith('.jpg') ? 'image/jpeg' : 'image/webp', body: fs.readFileSync(file) });
    }
    return route.fulfill({ json: reply(url) });
  });
  return { context, page, errors };
}

/** Where a part starts and ends on the page, however far the page is scrolled. */
const extent = (locator) => locator.evaluate((node) => {
  const box = node.getBoundingClientRect();
  return { left: box.left, right: box.right, top: box.top + scrollY, bottom: box.bottom + scrollY };
});

/** Makes the window tall enough for `still.to`. The page reflows with its size, so that settles in a few rounds. */
async function grow(page, still) {
  for (let round = 0; round < 4; round++) {
    const { bottom } = await extent(still.to(page));
    // The tab bar of a narrow window lies over its last rows.
    await page.setViewportSize({ width: still.window, height: Math.min(4000, Math.max(760, Math.ceil(bottom) + 120)) });
    await page.waitForTimeout(150);
  }
  await page.evaluate(() => window.scrollTo(0, 0));
}

/** The part of the page from `still.from` to `still.to`, with the page's own space around it. */
async function cropped(page, still) {
  const pad = still.pad ?? 24;
  const [from, to] = [await extent(still.from(page)), await extent(still.to(page))];
  const sides = still.sides ? await extent(still.sides(page)) : { left: Math.min(from.left, to.left), right: Math.max(from.right, to.right) };
  const left = sides.left - pad;
  // `above` and `below` are less where the part before or after would show.
  const top = Math.max(0, from.top - (still.above ?? pad));
  return { x: left, y: top, width: sides.right + pad - left, height: to.bottom + (still.below ?? pad) - top };
}

async function shootStills(browser, base, mac = false) {
  const dir = path.join(out, 'stills');
  fs.mkdirSync(dir, { recursive: true });
  const pages = process.env.README_STILLS?.split(',') ?? Object.keys(stills);
  const wrong = pages.find((name) => !stills[name]);
  if (wrong) throw new Error(`There is no still called ${wrong}`);
  if (!mac && pages.some((name) => stills[name].mac)) {
    const other = await film.serve('macos');
    await shootStills(other.browser, other.base, true).finally(other.close);
  }
  const jobs = pages.filter((name) => !!stills[name].mac === mac);
  // A few pages of the one browser at a time: most of a picture's time is waiting for the page to settle.
  await Promise.all(Array.from({ length: 3 }, async () => {
    for (let name = jobs.shift(); name; name = jobs.shift()) {
      const still = stills[name];
      const state = { scene: still.scene };
      const { context, page, errors } = await open(browser, base, { width: still.window, height: 900, scale: still.scale ?? 2, theme: 'dark' }, state);
      await page.goto(base + still.path);
      await page.waitForLoadState('networkidle');
      await page.addStyleTag({ content: film.HIDE_VERSION });
      if (still.act) await still.act(page, state);
      if (still.to) await grow(page, still);
      // Park the pointer in the top-left corner outside any nav link so nothing shows a hover ring.
      await page.mouse.move(4, 4);
      await page.waitForTimeout(900);
      const file = path.join(dir, `${name}.png`);
      if (still.element) {
        const pad = 24;
        const box = await still.element(page).boundingBox();
        const width = box.width + 2 * pad;
        const height = width * still.guide[1] / still.guide[0];
        await page.setViewportSize({ width: still.window, height: Math.ceil(box.y - pad + height) });
        await page.waitForTimeout(600);
        await page.screenshot({ path: file, clip: { x: box.x - pad, y: box.y - pad, width, height } });
      } else {
        await page.screenshot({ path: file, ...(still.crop ? { clip: await cropped(page, still) } : {}) });
      }
      await context.close();
      if (errors.length) throw new Error(`${name}: ${errors.join('; ')}`);
      console.log(`Wrote ${file}`);
    }
  }));
}

/** The website's racing game (www/src/engine) is the game in every picture: original art, and it can be drawn frame by frame. */
const DRIVE = { seed: 21, s: 400, skip: 1 };
/** How a hand turns the camera in the Frame Warp film, in radians, over a film of 3.4 seconds, and how late the picture is. */
const WARP = { swing: 0.24, seconds: 3.4, late: 0.24, slower: 8 };
const games = {
  // The first picture: the game moves between the TV and the phone, so both show the same drive.
  tv: { size: [1280, 720], frames: 190 },
  phone: { size: [680, 306], frames: 190 },
  // The phone that turns: the game draws the shape it gets.
  wide: { size: [720, 324], frames: 142 },
  tall: { size: [324, 720], frames: 142 },
  // Wider than shown: a turned picture has to fill its edge, and that edge is not what the film is about.
  warp: { size: [1060, 620], frames: 102, warp: true },
  // Stills: another moment of the drive each.
  'still-couch': { size: [1920, 1200], frames: 1, skip: 60, shift: 0.62 },
  'still-friends': { size: [1728, 1080], frames: 1, skip: 1.4 },
  'still-desk': { size: [1600, 900], frames: 1, skip: 7.2 },
  'still-clip': { size: [1236, 1260], frames: 1, skip: 30 },
  'still-deck': { size: [1280, 800], frames: 1, skip: 30, shift: -0.34 },
};

/** Draws them without a screen, a GPU or a clock: each frame takes the time it takes. */
async function shootGame(browser) {
  const need = createRequire(path.join(film.repo, 'rust', 'web', 'package.json'));
  const { createServer } = await import(pathToFileURL(need.resolve('vite')).href);
  const server = await createServer({ root: path.join(film.repo, 'www'), configFile: false, logLevel: 'error', appType: 'custom', cacheDir: path.join(out, '.vite'),
    server: { host: '127.0.0.1', port: 0, hmr: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  await server.listen();
  const base = `http://127.0.0.1:${server.httpServer.address().port}`;
  const drawing = await browser.browserType().launch({ ...film.LAUNCH, args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
  const draw = async (name) => {
    const job = { ...DRIVE, fps: 30, shift: 0, ...games[name] };
    const dir = path.join(out, 'game', name);
    fs.rmSync(dir, { recursive: true, force: true });
    fs.mkdirSync(dir, { recursive: true });
    const page = await drawing.newPage();
    page.on('pageerror', (error) => { throw error; });
    // Any file of the site will do: the page only has to come from the address the modules come from.
    await page.goto(`${base}/src/engine/math.ts`);
    await page.evaluate(async ([{ size: [width, height], seed, s, skip }, warp]) => {
      document.documentElement.innerHTML = '<body><canvas></canvas></body>';
      const [{ Drive }, { Game }, { Pane, turn, within }] = await Promise.all(['drive', 'game', 'warp'].map((part) => import(`/src/engine/${part}.ts`)));
      const canvas = Object.assign(document.querySelector('canvas'), { width, height });
      const gl = canvas.getContext('webgl2', { alpha: false, antialias: false, depth: false, stencil: false, preserveDrawingBuffer: true });
      const game = new Game(gl, await (await fetch('/world/car.bin')).arrayBuffer(), width, height, 4);
      const pane = new Pane(gl);
      while (!game.ready() || !pane.ready()) await new Promise((done) => { setTimeout(done, 16); });
      const drive = new Drive(seed);
      for (const other of drive.others) other.s += s - drive.s;
      drive.s = s;
      for (let i = 0; i < skip * 60; i++) drive.step(1 / 60, null);
      const same = [1, 0, 0, 0, 1, 0, 0, 0, 1];
      const hand = (seconds) => warp.swing * Math.sin((2 * Math.PI * seconds) / warp.seconds);
      window.next = ({ at, fps, shift, warp: shown }) => {
        const time = 1 / fps / (shown ? warp.slower : 1);
        for (let i = 0; i < 2; i++) drive.step(time / 2, null);
        // On the left the picture as it arrived, `late` seconds after the hand. On the right the same picture, turned by
        // what the hand has done since, by the app's own formula.
        const [was, is] = shown ? [hand(at / fps - warp.late), hand(at / fps)] : [0, 0];
        game.draw(drive, time, 0, was, shift);
        pane.draw(game.texture, shown ? turn(game.camera, within(game.camera, is - was)) : same, shown ? 0.5 : 1, width, height);
        return canvas.toDataURL('image/png');
      };
    }, [job, WARP]);
    for (let at = 0; at < job.frames; at++) {
      const url = await page.evaluate((how) => window.next(how), { ...job, at });
      fs.writeFileSync(path.join(dir, `${String(at).padStart(4, '0')}.png`), Buffer.from(url.slice(url.indexOf(',') + 1), 'base64'));
    }
    await page.close();
    console.log(`Wrote ${job.frames} ${job.frames > 1 ? 'frames' : 'frame'} to ${dir}`);
  };
  try {
    // README_GAMES=tv,phone draws only those.
    const names = process.env.README_GAMES?.split(',') ?? Object.keys(games);
    await Promise.all(Array.from({ length: 3 }, async () => { for (let name = names.shift(); name; name = names.shift()) await draw(name); }));
  } finally {
    await drawing.close();
    await server.close();
  }
}

/** The optional Decky Loader panel, as `npm run preview` in rust/decky builds it, with this page's games and devices. */
async function shootDecky(browser) {
  const preview = path.join(film.repo, 'rust', 'decky', 'out', 'preview.html');
  if (!fs.existsSync(preview)) throw new Error('Build the panel first: cd rust/decky && npm ci && npm run preview');
  const dir = path.join(out, 'decky');
  fs.mkdirSync(dir, { recursive: true });
  const context = await browser.newContext({ viewport: { width: 400, height: 720 }, deviceScaleFactor: 3, colorScheme: 'dark', locale: 'en-US' });
  // The preview's stand-in for the backend answers get_state; the picture shows its own made-up stream instead.
  await context.addInitScript(() => {
    const name = '__DECKY_SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED_deckyLoaderAPIInit';
    const state = { host: 'Steam Deck', app: 'Racing Game', version: '', addresses: ['192.0.2.7'],
      devices: [{ name: 'Living room TV', uuid: 'a', connected: true, enabled: true }, { name: 'Phone', uuid: 'b', connected: false, enabled: true }],
      streams: [{ uuid: 'a', device_name: 'Living room TV', width: 1280, height: 800, fps: 60, video_format: 1,
        encoder_bitrate_kbps: 20000, encoder: 'VA-API', hdr: false }] };
    // The preview draws the panel without its title, which Decky puts above it, beside the way back.
    let show;
    Object.defineProperty(window, 'showPlugin', { configurable: true, get: () => show, set: (given) => {
      show = (plugin) => {
        given(plugin);
        const bar = document.createElement('header');
        bar.style.cssText = 'display:flex;align-items:center;gap:14px;padding:15px 16px 13px;font-size:18px;font-weight:700;box-shadow:0 1px 0 #2a3440';
        bar.innerHTML = '<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="#afbfce" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="M20 12H5M11 6l-6 6 6 6"/></svg>';
        document.querySelector('main').before(bar);
        window.ReactDOM.createRoot(bar.appendChild(document.createElement('div'))).render(plugin().titleView);
      };
    } });
    let api;
    Object.defineProperty(window, name, { configurable: true, get: () => api, set: (given) => {
      api = { connect: (version) => {
        const real = given.connect(version);
        return { ...real, callable: (method) => async (...args) => ({ ...await real.callable(method)(...args), ...(method === 'get_state' ? state : {}) }) };
      } };
    } });
  });
  const page = await context.newPage();
  await page.goto(`${pathToFileURL(preview).href}#live`);
  await page.getByRole('button', { name: 'Disconnect viewer' }).waitFor({ timeout: 10_000 });
  // The build version is left out, as on the console's pictures.
  await page.evaluate(() => {
    for (const line of document.querySelectorAll('.desc')) if (line.childElementCount === 0) line.textContent = line.textContent.replace(/ · $/, '');
  });
  await page.getByText('Rubylight', { exact: true }).waitFor();
  // As much room below the last button as at its sides, and nothing below that.
  await page.addStyleTag({ content: 'main { min-height: 0; padding-bottom: 14px; } html { background: #171d25; }' });
  await page.waitForTimeout(300);
  const file = path.join(dir, 'panel.png');
  const end = await page.locator('main').boundingBox();
  await page.setViewportSize({ width: 400, height: Math.ceil(end.y + end.height) });
  await page.screenshot({ path: file });
  await context.close();
  console.log(`Wrote ${file}`);
}

const dataUrl = (file) => `data:image/${file.endsWith('.jpg') ? 'jpeg' : 'webp'};base64,${fs.readFileSync(file).toString('base64')}`;

/** A desktop to work on: one of this repository's own files in an editor, and its tests in a terminal. */
async function drawDesktop(browser) {
  const folder = path.join(film.repo, 'rust/core/session/src/workstation');
  const escaped = (text) => text.replace(/[&<>]/g, (sign) => `&#${sign.charCodeAt(0)};`);
  const code = fs.readFileSync(path.join(folder, 'awake.rs'), 'utf8').split('\n').slice(8, 36).map((line) => (/^\s*\/\//.test(line) ? `<i>${escaped(line)}</i>`
    : escaped(line).replace(/\b(use|pub|struct|impl|for|type|fn|let|mut|extern|unsafe|self)\b/g, '<b>$1</b>').replace(/\b(Self|Duration|Awake|Add|Output|Ordering)\b/g, '<u>$1</u>')));
  const files = fs.readdirSync(folder).filter((name) => name.endsWith('.rs')).slice(0, 14);
  const page = await browser.newPage({ viewport: { width: 1920, height: 1080 } });
  await page.setContent(`<style>
    * { box-sizing: border-box; margin: 0 } body { height: 1080px; overflow: hidden; font: 23px/1 Figtree, sans-serif; color: #c9ccd6;
      background: radial-gradient(1200px 900px at 78% 12%, #6a4a7e 0, #33325c 46%, #161a33 100%) }
    @font-face { font-family: Figtree; src: url(${fontUrl('Figtree-400.ttf')}) } @font-face { font-family: Figtree; font-weight: 700; src: url(${fontUrl('Figtree-700.ttf')}) }
    .window { position: absolute; border-radius: 16px; overflow: hidden; background: #16171d; box-shadow: 0 30px 80px #0009, 0 0 0 1px #fff2 }
    .bar { height: 58px; padding: 0 24px; display: flex; align-items: center; gap: 16px; background: #20222b; color: #e8eaf0 }
    .bar s { width: 15px; height: 15px; border-radius: 50%; background: #454957 } .bar span { margin-left: 8px }
    pre { font: 25px/37px "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", monospace; white-space: pre } pre b { font-weight: 400; color: #ff86a0 } pre u { text-decoration: none; color: #8fc7ff } pre i { font-style: normal; color: #7c8294 }
    .files { position: absolute; top: 58px; bottom: 0; left: 0; width: 290px; padding: 24px; background: #1a1c23; line-height: 46px; color: #989cab } .files b { font-weight: 400; color: #fff }
    .code { position: absolute; top: 78px; left: 322px } .code span { display: inline-block; width: 54px; color: #575c6d }
  </style>
  <div class="window" style="left:60px;top:84px;width:1340px;height:940px"><div class="bar"><s></s><s></s><s></s><span>awake.rs</span></div>
    <div class="files">${files.map((name) => (name === 'awake.rs' ? `<b>${name}</b>` : name)).join('<br>')}</div>
    <pre class="code">${code.slice(0, 23).map((line, at) => `<span>${at + 9}</span>${line}`).join('\n')}</pre></div>
  <div class="window" style="left:1110px;top:560px;width:750px;height:380px;background:#0e0f14"><div class="bar"><s></s><s></s><s></s><span>Terminal</span></div>
    <pre style="padding:22px 26px"><u>~/rubylight</u> cargo test awake
   Compiling butterpollo-session
running 1 test
test it_runs_like_a_clock ... <b style="color:#6fdc9a">ok</b>

test result: <b style="color:#6fdc9a">ok</b>. 1 passed</pre></div>`);
  await page.evaluate(() => document.fonts.ready);
  const picture = `data:image/png;base64,${(await page.screenshot()).toString('base64')}`;
  await page.close();
  return picture;
}
const fontUrl = (name) => `data:font/ttf;base64,${fs.readFileSync(path.join(film.repo, 'client/site/assets', name)).toString('base64')}`;

/** The browser's own pages, /guest and /work, against the stand-ins their screenshots and tests use, with the README's games. */
async function shootBrowser(browser, base) {
  const dir = path.join(out, 'browser');
  fs.mkdirSync(dir, { recursive: true });
  const game = path.join(out, 'game', 'still-friends', '0000.png');
  if (!fs.existsSync(game)) throw new Error('Draw the game first: node docs/media/capture_readme.cjs <outdir> game');
  const content = {
    state: 'stream', host: PC,
    games: [{ id: GAME.uuid, title: GAME.name, running: true, cover: dataUrl(coverFile(GAME.uuid)) }],
    picture: dataUrl(game),
    // The window's shape, so the picture fills it.
    size: [1728, 1080],
    decodes: ['video/H265', 'video/AV1', 'video/H264'],
    stats: { fps: 60, bytesPerSecond: 2_800_000, codec: 'video/AV1' },
  };
  // Nobody presses anything here, and a picture may still start.
  const playing = await browser.browserType().launch({ ...film.LAUNCH, args: ['--autoplay-policy=no-user-gesture-required'] });
  const visit = async (name, address, [width, height], scripts, act) => {
    if (process.env.README_BROWSER && !process.env.README_BROWSER.split(',').includes(name)) return;
    const context = await playing.newContext({ viewport: { width, height }, deviceScaleFactor: 2, colorScheme: 'dark', locale: 'en-US' });
    for (const [script, how] of scripts) await context.addInitScript(script, how);
    const page = await context.newPage();
    page.setDefaultTimeout(TIMEOUT ?? 30_000);
    const errors = [];
    page.on('pageerror', (error) => errors.push(error.message));
    page.on('response', (response) => { if (response.status() >= 400) errors.push(`${response.status()} ${response.url()}`); });
    await page.goto(base + address);
    await page.waitForLoadState('networkidle');
    try {
      await act(page);
    } catch (error) {
      const words = (await page.locator('body').innerText()).slice(0, 400);
      throw new Error(`${name}: ${error.message}\nThe page says: ${words}\n${errors.join('\n')}`);
    }
    const file = path.join(dir, `${name}.png`);
    await page.screenshot({ path: file });
    await context.close();
    console.log(`Wrote ${file}`);
  };
  try {
    await Promise.all([
      // A friend in the game, with the bar and the figures at the top.
      visit('guest', '/guest/#0123456789abcdef0123456789abcdef', [1280, 800], [[fakeStream.install, content]], async (page) => {
        await page.getByRole('button', { name: /^Join/ }).click();
        await page.waitForTimeout(2600);
        await unfocus(page);
        // The pointer keeps the bar awake.
        await page.mouse.move(640, 24);
        await page.waitForTimeout(450);
      }),
      // The work desktop, while the PC's own screen shows something else.
      visit('work', fakeWork.address('live'), [1000, 562], [
        [(picture) => {
          const image = Object.assign(new Image(), { src: picture });
          const stream = HTMLCanvasElement.prototype.captureStream;
          HTMLCanvasElement.prototype.captureStream = function captureStream(...how) {
            this.getContext('2d').drawImage(image, 0, 0, this.width, this.height);
            return stream.apply(this, how);
          };
        }, await drawDesktop(browser)],
        [fakeWork.install, {}],
        [(name) => {
          const ask = window.fetch;
          window.fetch = async (...how) => {
            const reply = await ask(...how);
            return String(how[0]?.url ?? how[0]).includes('/work/auth') ? Response.json({ ...await reply.json(), host_name: name }) : reply;
          };
        }, PC],
      ], async (page) => {
        await page.waitForFunction(() => document.documentElement.dataset.shot);
        await unfocus(page);
        await page.waitForTimeout(1500);
      }),
    ]);
  } finally {
    await playing.close();
  }
}

// A pointer drawn into the page: a headless browser has none, and the tour is easier to follow with one.
const POINTER = () => {
  const dot = document.createElement('div');
  dot.id = 'tour-pointer';
  dot.style.cssText = 'position:fixed;left:0;top:0;width:22px;height:22px;margin:-11px 0 0 -11px;border-radius:50%;'
    + 'background:rgba(255,255,255,.28);border:2px solid rgba(255,255,255,.9);box-shadow:0 1px 6px rgba(0,0,0,.5);'
    + 'pointer-events:none;z-index:2147483647;opacity:0;transition:transform .12s ease,opacity .2s ease;will-change:left,top';
  const place = () => document.body && !dot.isConnected && document.body.append(dot);
  document.addEventListener('DOMContentLoaded', place);
  place();
  addEventListener('mousemove', (event) => { place(); dot.style.left = `${event.clientX}px`; dot.style.top = `${event.clientY}px`; }, true);
  addEventListener('mousedown', () => { dot.style.transform = 'scale(.7)'; }, true);
  addEventListener('mouseup', () => { dot.style.transform = ''; }, true);
  window.showTourPointer = () => { dot.style.opacity = 1; };
};

// A README shows a film about 840 pixels wide, and on a phone about 300: each film is made for both, with a window small
// enough that its words stay readable. Below `ROOMY` the assistant's page has no room for what it did.
const ROOMY = 620;
const films = {
  tour: { width: 1152, height: 720, scale: 1.25, shoot: shootTour },
  'tour-phone': { width: PHONE, height: 640, scale: 1.5, shoot: shootTour },
  agent: { width: 760, height: 520, scale: 2, shoot: shootAgent },
  'agent-phone': { width: PHONE, height: 640, scale: 1.5, shoot: shootAgent },
};
/** Everything in a film takes this much longer and is sped up afterwards, so a busy PC still draws every movement. */
const SLOW = Number(process.env.README_SLOW || 2);

/** A screencast leaves out the scale a page emulates, so each film's browser itself runs at that scale. README_FILMS=tour takes only that one. */
async function shootFilms(browser, base) {
  await Promise.all((process.env.README_FILMS?.split(',') ?? Object.keys(films)).map(async (name) => {
    const { shoot, ...size } = films[name];
    const filming = await browser.browserType().launch({ ...film.LAUNCH, args: [`--force-device-scale-factor=${size.scale}`] });
    try {
      await shoot((scenes) => shootFilm(filming, base, name, size, scenes), size);
    } finally {
      await filming.close();
    }
  }));
}

/** What FFmpeg's concat reader takes: each frame and its seconds. The last one is named again, or its time is lost. */
function writeFrames(dir, shots) {
  const lines = shots.map(([file, seconds]) => `file '${file}'\nduration ${Math.max(0.001, seconds).toFixed(4)}`);
  fs.writeFileSync(path.join(dir, 'frames.txt'), `${[...lines, `file '${shots.at(-1)[0]}'`].join('\n')}\n`);
}

/** Films `script` on the console's page `address`. */
async function recordScreencast(filming, base, subdir, size, scene, address, script) {
  const dir = path.join(out, subdir);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  const state = { scene };
  const { context, page, errors } = await open(filming, base, { ...size, theme: 'dark' }, state);
  await context.addInitScript(POINTER);
  // The pages were compiled by the first visit: a control that is not there soon is a mistake in the script.
  page.setDefaultTimeout(TIMEOUT ?? 30_000);

  // The pointer comes from the edge, where it hides nothing.
  let at = { x: size.width * 0.62, y: size.height - 24 };
  const pause = (ms) => page.waitForTimeout(ms * SLOW);
  const showPointer = () => page.evaluate(() => window.showTourPointer());
  // By the clock, not by steps, so a move takes as long on a busy PC.
  const glide = async (x, y, ms = 480) => {
    await showPointer();
    const [from, began] = [at, Date.now()];
    for (let p = 0; p < 1;) {
      p = Math.min(1, (Date.now() - began) / (ms * SLOW));
      const e = p * p * (3 - 2 * p);
      await page.mouse.move(from.x + (x - from.x) * e, from.y + (y - from.y) * e);
      await page.waitForTimeout(8);
    }
    at = { x, y };
  };
  const middle = async (locator) => {
    const box = await locator.first().boundingBox();
    if (!box) throw new Error(`${subdir}: lost an element to click`);
    return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  };
  /** Brings a control into view and the pointer onto it. */
  const point = async (locator) => {
    await locator.first().scrollIntoViewIfNeeded();
    await pause(120);
    const { x, y } = await middle(locator);
    await glide(x, y);
    await pause(100);
  };
  const click = async (locator, wait = 1400) => {
    await point(locator);
    await page.mouse.down();
    await pause(80);
    await page.mouse.up();
    await pause(wait);
  };
  /** Off the control that was just pressed, so the picture that stays shows its words. */
  const aside = () => glide(at.x - 60, at.y + 90);
  const type = (text) => page.keyboard.type(text, { delay: 100 * SLOW });
  const scrollToNode = async (locator, margin, ms = 800, way = 600) => {
    await locator.first().evaluate((node, [m, time]) => new Promise((done) => {
      const from = scrollY;
      const far = Math.max(0, node.getBoundingClientRect().top + from - m) - from;
      const began = performance.now();
      const step = () => {
        const p = Math.min(1, (performance.now() - began) / time);
        window.scrollTo(0, from + far * p * p * (3 - 2 * p));
        if (p < 1) requestAnimationFrame(step); else done();
      };
      step();
    }), [margin, way * SLOW]);
    await pause(ms);
  };
  const frames = [];
  const keep = (time, jpeg) => {
    const name = `frame-${String(frames.length).padStart(5, '0')}.jpg`;
    frames.push({ name, time });
    fs.writeFileSync(path.join(dir, name), jpeg);
  };
  const cdp = await context.newCDPSession(page);
  cdp.on('Page.screencastFrame', (frame) => {
    keep(frame.metadata.timestamp, Buffer.from(frame.data, 'base64'));
    cdp.send('Page.screencastFrameAck', { sessionId: frame.sessionId }).catch(() => {});
  });
  /** Films from here on. The pointer shows once it moves. */
  const start = async () => {
    await page.mouse.move(at.x, at.y);
    await pause(300);
    await cdp.send('Animation.enable');
    await cdp.send('Animation.setPlaybackRate', { playbackRate: 1 / SLOW });
    // A page that stands still sends nothing, so the first frame is a picture of its own.
    const first = await page.screenshot({ type: 'jpeg', quality: 94 });
    keep(Date.now() / 1000, first);
    // Every frame: a notice that goes is drawn once, and then nothing until something moves again.
    await cdp.send('Page.startScreencast', { format: 'jpeg', quality: 94, maxWidth: size.width * size.scale, maxHeight: size.height * size.scale, everyNthFrame: 1 });
  };

  await page.goto(base + address);
  await page.waitForLoadState('networkidle');
  await page.addStyleTag({ content: film.HIDE_VERSION });
  await pause(600);
  await script({ page, state, pause, point, click, aside, type, scrollToNode, start });

  // A page that stands still sends no frames, so the last one lasts until now.
  const end = Date.now() / 1000;
  await cdp.send('Page.stopScreencast');
  await pause(200);
  await context.close();
  if (errors.length) throw new Error(`${subdir}: ${errors.join('; ')}`);
  const shots = frames.map(({ name, time }, i) => [name, ((frames[i + 1]?.time ?? end) - time) / SLOW]);
  writeFrames(dir, shots);
  console.log(`Wrote ${frames.length} frames to ${dir}`);
  return shots;
}

/** The scenes of a film do not need each other, so they are filmed side by side and then joined. */
async function shootFilm(filming, base, name, size, scenes) {
  const dir = path.join(out, 'films', name);
  fs.rmSync(dir, { recursive: true, force: true });
  const shots = await Promise.all(scenes.map(([scene, page, script], i) => recordScreencast(filming, base, `films/${name}/${i + 1}`, size, scene, page, script)));
  writeFrames(dir, shots.flatMap((list, i) => list.map(([file, seconds]) => [`${i + 1}/${file}`, seconds])));
}

/** A short walk through the console: the game that streams, the library, the clips, the settings. */
async function shootTour(run, { height }) {
  await run([
    [live, '/', async ({ page, pause, click, scrollToNode, start }) => {
      await start();
      await pause(350);
      await click(page.getByRole('button', { name: 'Stream details' }), 150);
      await scrollToNode(page.locator('.timeline'), height * 0.5, 650, 300);
    }],
    [live, '/library', async ({ page, pause, point, start }) => {
      await start();
      await pause(200);
      await point(page.getByRole('link', { name: /Open World/ }));
      await pause(450);
    }],
    [live, '/clips', async ({ page, pause, click, start }) => {
      await start();
      await pause(100);
      await click(page.getByRole('button', { name: 'Save clip' }), 500);
    }],
    [idle, '/settings', async ({ page, pause, click, type, start }) => {
      await start();
      await click(page.getByRole('searchbox', { name: 'Search settings' }), 50);
      await type('hdr');
      await pause(850);
    }],
  ]);
}

/** An assistant asks. Nothing happens on the PC until someone approves, and Take over ends it at once. */
async function shootAgent(run, { width }) {
  await run([[{ ...idle, activeWork: true, config: mcpSettingsConfig, agent: mcpAgentApproval }, '/workstations', async ({ page, pause, click, aside, scrollToNode, start }) => {
    await scrollToNode(page.getByRole('region', { name: /^AI Agent/ }).locator('xpath=ancestor::section[1]'), 72, 100);
    await start();
    await pause(900);
    await click(page.getByRole('button', { name: 'Approve', exact: true }), width > ROOMY ? 500 : 1300);
    if (width > ROOMY) await click(page.locator('summary').filter({ hasText: 'Recent agent actions' }), 1500);
    await click(page.getByRole('button', { name: 'Take over', exact: true }), 300);
    await aside();
    await pause(1000);
  }]]);
}

async function shootMcp(browser, base) {
  const size = { width: 1280, height: 720 };
  for (const theme of ['dark', 'light']) {
    const dir = path.join(out, 'mcp', theme);
    fs.rmSync(dir, { recursive: true, force: true });
    fs.mkdirSync(dir, { recursive: true });
    const state = { scene: { apps: filmLibrary } };
    const { context, page, errors } = await open(browser, base, { ...size, scale: 1, theme }, state);
    // Subtle crisp pointer rendered into the captured library so both agent & human motion read clearly.
    await context.addInitScript(() => {
      const dot = document.createElement('div');
      dot.id = 'mcp-demo-pointer';
      dot.style.cssText = 'position:fixed;left:-40px;top:-40px;width:20px;height:20px;margin:-10px 0 0 -10px;border-radius:50%;'
        + 'background:color-mix(in srgb, var(--agent-active-rim) 30%, transparent);border:2px solid var(--agent-active-rim);box-shadow:0 1px 6px rgba(0,0,0,.45);'
        + 'pointer-events:none;z-index:2147483647;will-change:left,top,transform,border-color,background';
      const place = () => document.body && !dot.isConnected && document.body.append(dot);
      window.__mcpSetPointer = (x, y, mode = 'agent', down = false) => {
        place();
        dot.style.left = `${x}px`;
        dot.style.top = `${y}px`;
        const colour = `var(--agent-${mode === 'human' ? 'paused' : 'active'}-rim)`;
        dot.style.borderColor = colour;
        dot.style.background = `color-mix(in srgb, ${colour} 32%, transparent)`;
        dot.style.transform = down ? 'scale(.72)' : 'scale(1)';
      };
      document.addEventListener('DOMContentLoaded', place);
      place();
    });
    await page.goto(`${base}/library`);
    await page.waitForLoadState('networkidle');
    await page.addStyleTag({ content: film.HIDE_VERSION });
    await page.waitForTimeout(500);

    const search = page.getByPlaceholder('Search by name');
    await search.waitFor({ state: 'visible' });
    const searchBox = await search.boundingBox();
    if (!searchBox) throw new Error('mcp: library search box not found');
    const searchPt = { x: searchBox.x + searchBox.width * 0.42, y: searchBox.y + searchBox.height / 2 };

    const entries = [];
    const snap = async (phase, durationMs) => {
      const name = `frame-${String(entries.length).padStart(4, '0')}.png`;
      await page.screenshot({ path: path.join(dir, name), type: 'png' });
      entries.push({ file: name, phase, duration_ms: durationMs });
    };
    const setPtr = async (x, y, mode = 'agent', down = false) => {
      await page.evaluate(([px, py, m, d]) => window.__mcpSetPointer(px, py, m, d), [x, y, mode, down]);
    };

    // 1. Idle / agent active on the full library.
    await setPtr(260, 440, 'agent', false);
    await snap('active_idle', 400);
    await snap('active_idle', 400);

    // 2. Agent pointer glides to the search box (smooth cubic ease).
    const startPt = { x: 260, y: 440 };
    const glideSteps = 10;
    for (let i = 1; i <= glideSteps; i++) {
      const t = i / glideSteps;
      const e = t * t * (3 - 2 * t);
      await setPtr(startPt.x + (searchPt.x - startPt.x) * e, startPt.y + (searchPt.y - startPt.y) * e, 'agent', false);
      await snap('agent_glide_search', 100);
    }

    // 3. Click search box.
    await setPtr(searchPt.x, searchPt.y, 'agent', true);
    await search.click();
    await snap('agent_click_search', 150);
    await setPtr(searchPt.x, searchPt.y, 'agent', false);
    await snap('agent_focus_search', 200);

    // 4. Type "Redline" one character at a time.
    for (const ch of 'Redline') {
      await page.keyboard.type(ch);
      await page.waitForTimeout(90);
      await snap(`agent_type_${ch.toLowerCase()}`, 140);
    }
    await page.waitForTimeout(300);
    await snap('agent_filtered', 450);

    // Locate filtered Redline card for the human takeover glide.
    const redlineCard = page.getByRole('link', { name: /Redline/ }).first();
    const cardBox = await redlineCard.boundingBox();
    const targetPt = cardBox
      ? { x: cardBox.x + cardBox.width / 2, y: cardBox.y + cardBox.height * 0.48 }
      : { x: 460, y: 310 };

    // 5. Hold while agent opens the Actions feed (composited in desktop-ui).
    await snap('agent_actions_open', 450);
    await snap('agent_actions_open', 450);
    await snap('agent_actions_open', 450);

    // 6. Human moves pointer -> immediate amber preemption!
    const preSteps = 8;
    for (let i = 1; i <= preSteps; i++) {
      const t = i / preSteps;
      const e = t * t * (3 - 2 * t);
      await setPtr(searchPt.x + (targetPt.x - searchPt.x) * e, searchPt.y + (targetPt.y - searchPt.y) * e, 'human', false);
      await snap(i === 1 ? 'human_takeover_start' : 'human_glide_redline', 120);
    }

    // 7. Human rests over Redline while paused countdown ticks down.
    for (let i = 0; i < 6; i++) {
      await snap('human_paused_hold', 420);
    }

    fs.writeFileSync(path.join(dir, 'timeline.json'), `${JSON.stringify({ width: size.width, height: size.height, theme, frames: entries }, null, 2)}\n`);
    await context.close();
    if (errors.length) throw new Error(`mcp (${theme}): ${errors.join('; ')}`);
    console.log(`Wrote ${entries.length} MCP frames to ${dir}`);
  }
}

(async () => {
  const { base, browser, close } = await film.serve();
  try {
    if (what === 'all' || what === 'game') await shootGame(browser);
    if (what === 'all' || what === 'stills') await shootStills(browser, base);
    if (what === 'all' || what === 'browser') await shootBrowser(browser, base);
    if (what === 'all' || what === 'decky') await shootDecky(browser);
    if (what === 'all' || what === 'films') await shootFilms(browser, base);
    if (what === 'mcp') await shootMcp(browser, base);
  } finally {
    await close();
  }
})().catch((error) => {
  console.error(error);
  process.exit(1);
});
