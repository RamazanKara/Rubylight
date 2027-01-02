// Console screenshots against fixture data, for design review. Never contacts a host.
//   PLAYWRIGHT_MODULE=<path to playwright> node scripts/screenshots.cjs <out-dir> [label]
// Writes <label>-<page>-<theme>-<form>.png for each page, theme and form factor.
// SHOT_PAGES=/,/devices picks pages (/design.html is the component gallery);
// SHOT_FULL=1 captures the full page on desktop too (phones always are).
// SHOT_CLICK=Select,"Select all" clicks those buttons, in order, before each shot.
// SHOT_OPEN="Per device" then opens the folds whose summary holds that text; SHOT_OPEN=all opens every fold.
// SHOT_CHECK=1 also prints, per picture, sideways scrolling, cut text, targets under 44 px and controls without a name.
// SHOT_KEYS=Control+k presses those keys, in order, after the clicks; SHOT_TYPE=text then types it
// (Control+k and SHOT_TYPE=po show the quick switcher with results).
// SHOT_AUTH=signed-out shows the sign-in page, SHOT_AUTH=setup first-run setup
// (the fixture is signed in otherwise); either one shoots that page by default.
// SHOT_COOP=missing, failed, blocked or notice sets the Co-op helper folder state (/troubleshoot, /library/steam-620).
// SHOT_TEXT=1 writes every text and spoken attribute of a page (.txt) instead of a picture, and SHOT_PLAIN=1 leaves out the
// build step that translates: the two must write the same files in English.
// SHOT_TIMEOUT=30000 waits longer for a page on a busy PC.
// SHOT_PSEUDO=1 with SHOT_LOCALE=de-DE marks every translated text with ⟦ ⟧ and makes it 40 % longer.
// SHOT_LOCALE=de-DE sets the browser locale, and with it the console's language; SHOT_STRESS=de|cjk injects German compound or CJK fixture strings.
// SHOT_CONFIG='{"amd_usage":"auto"}' adds saved settings to the fixture's configuration.
// SHOT_WARNINGS='[{"code":"firewall_rules","message":"…"}]' are the host's warnings: a problem, or good to know.
// SHOT_HOME sets Home's state: fresh (nothing paired), fresh-off (and pairing off), warning (paired, audio and
// wake need a look), ready, streaming, or paired-now (a device pairs a few seconds in; with SHOT_WAIT=7000).
// Each gives Skybound a last-played time and the home art as its cover. SHOT_WAIT=ms waits before each shot.
// For matched live sessions, SHOT_COVER=/path/to/local.png overrides the fixture's cover.
// SHOT_GAME, SHOT_DEVICE and SHOT_HOST set the game, streaming device and PC names.
// SHOT_ART=1 gives most games their own demo cover (client/app/src/debug/assets/demo/art); the rest keep a generated one.
// SHOT_COVERS=found or nokey answers a cover search (SHOT_PAGES=/library/steam-620 with SHOT_CLICK="Find cover"): SteamGridDB's
// games and covers from the demo art, or a PC without a key.
// SHOT_STREAM shows the play and guest pages (SHOT_PAGES=/play/ or /guest/#<32 hex digits>) against a fake
// host (scripts/fake-stream.cjs lists the states); SHOT_PAD=xbox, playstation or nintendo holds that pad,
// and SHOT_HOLD=Escape holds a key for the second that opens the play dock, after the clicks.
// SHOT_DESKTOP=live,files shows the browser desktop (/work/) against its own fake host, one picture for each
// state (scripts/fake-work.cjs lists them). SHOT_PAGES is not used then.
// SHOT_SETTLE=ms waits once more right before the shot (the stats capsule's second look).
// SHOT_CLIPS sets the Clips page (SHOT_PAGES=/clips): full (saved clips, replay armed), empty, near-full (quota),
// recording, off (Instant replay turned off) or pyrowave (a PyroWave stream cannot be clipped).
// SHOT_ASSISTANT selects setup, phone, request, measurements, control, active, missing or off on /settings/assistant.
// SHOT_WORK sets Workstations (SHOT_PAGES=/workstations): setup (guided setup, with a repair waiting), blocked (several
// things in the way at once), extras (ready, without its sound and a folder), ready, or live (a session with a
// controller, a viewer and measurements). password, password-each-time, -closed, -late, -locked, -front and -refused show what
// the page says while Windows needs the password; asking-button, -windows, -again and -signing_in the steps of the question.
// SHOT_DOCTOR=late (with SHOT_HOME=streaming) gives the live stage a Stream Doctor finding; SHOT_RELAY=on or off fills
// the away wake relay panel (SHOT_PAGES=/settings/network).
// SHOT_SET="PC name=Den;Stream audio=off" edits labelled controls first (text, a menu's words, on or off), before SHOT_CLICK.
// SHOT_FAIL=/api/tokens,/api/config answers those with an error, SHOT_HANG=... never answers them, and
// SHOT_DOWN=1 stops the host once the page is up (reconnecting), SHOT_DOWN=start before it (cannot connect).
// SHOT_USB_DEVICES=needs_setup, setting_up, needs_restart, needs_administrator, ready or off is where the PC stands (/devices).
// SHOT_LOGS=1 fills the log and its findings, SHOT_TOKENS=1 or many the API tokens, SHOT_UPDATE=1 offers a release,
// SHOT_BROWSERS=many signs in more browsers, SHOT_NVIDIA=missing, download, ready or failed is an NVIDIA PC,
// SHOT_MEDIA=contrast, forced or still emulates more contrast, forced colours or reduced motion.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const path = require('node:path');
const fs = require('node:fs');
const fakeStream = require('./fake-stream.cjs');
const fakeWork = require('./fake-work.cjs');

const out = path.resolve(process.argv[2] || 'shots');
const label = process.argv[3] || 'shot';
const cover = process.env.SHOT_COVER ? path.resolve(process.env.SHOT_COVER) : path.join(__dirname, '..', 'src', 'assets', 'home-landscape.webp');
if (process.env.SHOT_COVER && (!/\.(?:jpe?g|png|webp)$/i.test(cover) || !fs.existsSync(cover))) {
  throw new Error('SHOT_COVER must point to a local JPEG, PNG or WebP file.');
}
const art = process.env.SHOT_ART
  ? { desktop: 1, 'steam-620': 10, frostline: 16, tidebreaker: 30, hollow: 18, courier: 24, jade: 20 }
  : {};
const artFile = uuid => path.join(__dirname, '..', '..', '..', 'client', 'app', 'src', 'debug', 'assets', 'demo', 'art', `${art[uuid]}.jpg`);
const demoArt = name => path.join(__dirname, '..', '..', '..', 'client', 'app', 'src', 'debug', 'assets', 'demo', 'art', path.basename(name));
/** What the PC answers a cover search with. */
function foundCovers(search) {
  if (process.env.SHOT_COVERS === 'nokey') return { status: true, key: false, games: [], game: null, covers: [], more: false };
  const page = Number(search.get('page') || 0);
  const makers = ['Ada', 'northlight', 'Mirko', 'pixelwald', 'June K.', 'Tobi', 'oakleaf', 'Sora'];
  return { status: true, key: true,
    games: search.has('game') ? [] : [{ id: 41, name: 'Skybound', year: 2006 }, { id: 42, name: 'Skybound', year: 2024 }, { id: 43, name: 'Skybound: First Flight', year: null }],
    game: Number(search.get('game')) || 41, more: page < 2,
    covers: Array.from({ length: 12 }, (_, index) => page * 12 + index + 1).map(id => ({ id,
      url: `https://cdn2.steamgriddb.com/grid/${id}.jpg`, thumb: `https://cdn2.steamgriddb.com/thumb/${id}.jpg`, author: makers[id % makers.length] })) };
}
const auth = process.env.SHOT_AUTH || '';
if (auth && !['signed-out', 'setup'].includes(auth)) throw new Error(`SHOT_AUTH is signed-out or setup, not ${auth}`);
const pages = process.env.SHOT_DESKTOP ? process.env.SHOT_DESKTOP.split(',').map(fakeWork.address) : (process.env.SHOT_PAGES || { 'signed-out': '/login', setup: '/setup' }[auth] || '/,/devices,/settings,/help').split(',');
// SHOT_THEMES=dark picks themes; SHOT_FORMS=360,768,1440 picks viewport widths instead of desktop and phone
// (a width under 900 px is shot as a full page, like the phone).
const themes = (process.env.SHOT_THEMES || 'light,dark').split(',');
const locale = process.env.SHOT_LOCALE || '';
const stress = process.env.SHOT_STRESS || '';
if (stress && !['de', 'cjk'].includes(stress)) throw new Error(`SHOT_STRESS is de or cjk, not ${stress}`);
const forms = process.env.SHOT_FORMS
  ? Object.fromEntries(process.env.SHOT_FORMS.split(',').map(width => [width, { width: Number(width), height: Number(width) < 900 ? 844 : 900 }]))
  : { desktop: { width: 1440, height: 900 }, phone: { width: 390, height: 844 } };

const metadata = {
  version: '3.0.0-rc.3', host_name: 'Gaming PC', pc_address: '192.168.6.20', pc_addresses: ['192.168.6.20'],
  paired_devices: 2, enable_pairing: false, warnings: JSON.parse(process.env.SHOT_WARNINGS || '[]'),
  encoder_status: { state: 'ready', h264: true, hevc: true, av1: true, pyrowave: true },
  capture_status: { displays: [{ display_name: 'DISPLAY1', adapter: 'AMD Radeon RX 7900 XT' }], virtual_display_configured: true },
  gpus: [{ name: 'AMD Radeon RX 7900 XT', vendor: 0x1002, dedicated_memory: 20 << 30, luid: [1, 0], pnp_id: null }],
  virtual_display: { capable: true, ready: true }, audio_enabled: true, features: {},
};
/** The USB devices on this PC: with SHOT_USB_DEVICES=ready a wheel, a drive and a stick. */
function usbList(state) {
  const device = { class: 0, speed: 3, busid: '1-2', state: 'attached', since_unix_ms: 0, error: null };
  return {
    status: true, state, error: null, devices: state !== 'ready' ? [] : [
      { ...device, id: 1, client: 'Laptop', name: 'Logitech G29', vid: 0x046d, pid: 0xc24f, port: 1 },
      { ...device, id: 2, client: 'Laptop', name: 'SanDisk Ultra', vid: 0x0781, pid: 0x5581, port: 2 },
      { ...device, id: 3, client: 'Pixel 9', name: 'Thrustmaster T.16000M', vid: 0x044f, pid: 0xb10a, port: 3 },
    ],
  };
}
/** The USB/IP driver check: healthy, or `SHOT_USB=repair` with something to put right. */
function usbDoctor(state) {
  const repair = state === 'repair';
  return {
    status: repair ? 'needs_repair' : 'healthy',
    summary: repair ? '1 USB/IP issue found.' : 'USB/IP driver and virtual hub are healthy.',
    can_repair: repair, repair_blocked_reason: null,
    findings: [repair
      ? { code: 'legacy_vhci_leftovers', severity: 'error', title: 'Stale legacy USB/IP filter or service detected', detail: 'Found legacy USB/IP leftovers (usbip_vhci (service)).', fixable: true }
      : { code: 'healthy', severity: 'ok', title: 'USB/IP driver stack is healthy', detail: 'usbip-win2 (0.9.8.1) is ready.', fixable: false }],
    plan: { clean_legacy_leftovers: repair, enable_ude_service: false, restart_vhci_devnode: false, run_installer: false },
    probe: { installed_version: '0.9.8.1', expected_version: '0.9.8.1', client_exe_present: true, client_exe_path: 'C:\\Program Files\\USBip\\usbip.exe',
      ude_service: { present: true, running: true, state: 'running' }, legacy_vhci_leftovers: repair ? ['usbip_vhci (service)'] : [], vhci_devnodes: [] },
  };
}

const replies = {
  '/api/auth/status': {
    status: true, credentials_configured: auth !== 'setup', authenticated: !auth,
    ...(auth === 'signed-out' ? { creds_program: 'C:\\Program Files\\Rubylight\\butterpollo.exe' } : {}),
  },
  '/api/csrf-token': { csrf_token: 'fixture-token' },
  '/api/config': { sunshine_name: 'Gaming PC', enable_pairing: false, ...JSON.parse(process.env.SHOT_CONFIG || '{}') },
  '/api/metadata': metadata,
  '/api/clients/pending': { requests: [] },
  '/api/clients/list': { clients: [
    { uuid: 'phone', name: 'Pixel 9', enabled: true, connected: true, own_device: true, perm: 0x071f1f00 },
    { uuid: 'tv', name: 'Living room TV', enabled: true, own_device: true, connected: false, perm: 0x071f1f00, output_name_override: '{d1}',
      config_overrides: { max_bitrate: 40000, dd_hdr_option: 'force_off' } },
  ] },
  '/api/workstations': {
    enabled: false,
    background_mode: 'workstation',
    checks: [
      { id: 'os', state: 'pass', title: 'Windows edition', detail: 'Windows 11 Pro detected.' },
      { id: 'audio', state: 'blocked', title: 'Audio isolation', detail: 'Separate audio for each desktop could not be verified.' },
      { id: 'input', state: 'pending', title: 'Controller isolation', detail: 'Waiting for an isolated controller.' },
    ],
    access: {
      revision: 1, profile: 'balanced', activity: [],
      devices: [{ id: 'a'.repeat(64), name: 'Work laptop', enabled: true, grant: {
        view: false, control: false, wan: false, terminal: false, clipboard_read: false, clipboard_write: false,
        files_read: false, files_write: false, playback: false, microphone: false, webcam: false, printer: false,
        usb: false, tablet: false, notifications: false, require_approval: false,
      } }],
    },
  },
  '/api/clients/hdr-profiles': { profiles: [] },
  // Three displays as Windows would arrange them: a portrait monitor left of the primary, a virtual display right of it.
  '/api/display-devices': [
    { device_id: '{d1}', display_name: '\\\\.\\DISPLAY1', friendly_name: 'LG UltraGear 27GP950', hdr_supported: true, hdr_enabled: true, primary: true, x: 0, y: 0, width: 3840, height: 2160, refresh: 144, scale: 150, virtual: false },
    { device_id: '{d2}', display_name: '\\\\.\\DISPLAY2', friendly_name: 'Dell U2415', hdr_supported: false, hdr_enabled: false, primary: false, x: -1200, y: -220, width: 1200, height: 1920, refresh: 60, scale: 100, virtual: false },
    { device_id: '{d3}', display_name: '\\\\.\\DISPLAY3', friendly_name: 'Rubylight Virtual Display', hdr_supported: true, hdr_enabled: false, primary: false, x: 3840, y: 0, width: 2560, height: 1600, refresh: 120, scale: 200, virtual: true },
  ],
  '/api/apps': { apps: [
    { uuid: 'desktop', name: 'Desktop' }, { uuid: 'steam', name: 'Steam Big Picture', cmd: 'steam://open/bigpicture' },
    { uuid: 'playnite', name: 'Playnite (Fullscreen)', 'playnite-fullscreen': true, 'image-path': 'playnite_boxart.png' },
    { uuid: 'steam-620', name: 'Skybound', 'steam-id': '620', 'synced-by': 'steam', 'config-overrides': { fec_percentage: 10 },
      'device-overrides': { tv: { 'config-overrides': { max_bitrate: 80000, hevc_mode: '2', frame_limiter_fps_limit: 60 } } } },
    { uuid: 'ashen', name: 'Ashen Crown', 'launcher-source': 'ubisoft', 'launcher-id': '13504', 'synced-by': 'launcher' },
    { uuid: 'frostline', name: 'Frostline', 'launcher-source': 'epic', 'launcher-id': 'Frostline', 'synced-by': 'launcher' },
    { uuid: 'tidebreaker', name: 'Tidebreaker', 'launcher-source': 'microsoft', 'launcher-id': 'Studio.Tidebreaker', 'synced-by': 'launcher' },
    { uuid: 'hollow', name: 'Hollow Peak', 'launcher-source': 'battlenet', 'launcher-id': 'Peak', 'synced-by': 'launcher' },
    { uuid: 'starfall', name: 'Starfall Vanguard', 'playnite-id': 'b7c1', 'synced-by': 'playnite' },
    { uuid: 'courier', name: 'Night Courier', 'launcher-source': 'gog', 'launcher-id': '1207664663', 'synced-by': 'launcher' },
    { uuid: 'jade', name: 'Jade Circuit', 'launcher-source': 'gog', 'launcher-id': '1207664664', 'synced-by': 'launcher', 'not-installed': true },
  ], 'launcher-dismissed': ['steam:546560', 'steam:617830'] },
  '/api/library/discovery': { status: true,
    sources: [['steam', 'Steam', 'available'], ['epic', 'Epic Games', 'available'], ['battlenet', 'Battle.net', 'available'],
      ['microsoft', 'Microsoft Store and Xbox', 'available'], ['ea', 'EA app', 'unavailable'], ['ubisoft', 'Ubisoft Connect', 'available'],
      ['gog', 'GOG', 'error'], ['local', 'Game folders', 'disabled'], ['rom', 'ROM folders', 'disabled']]
      .map(([source, name, state]) => ({ source, name, state, errors: state === 'error' ? ['GOG Galaxy’s game list could not be read.'] : [] })),
    games: [
      ['steam', '620', 'Skybound', true], ['steam', '546560', 'Starfall Vanguard', false], ['steam', '617830', 'Night Courier', false],
      ['steam', '1145360', 'Jade Circuit', false], ['ubisoft', '13504', 'Ashen Crown', true], ['epic', 'Frostline', 'Frostline', true],
      ['epic', 'Hollow', 'Hollow Peak', false], ['microsoft', 'Studio.Tidebreaker', 'Tidebreaker', true],
    ].map(([source, id, name, already_added]) => ({ source, id, uuid: `${source}-${id}`, name, install_dir: '', already_added,
      unavailable_reason: null, has_cover: false })) },
  '/api/playnite/status': { status: true, enabled: true, active: true, available: true, installed: true, installed_version: '1.4.0',
    packaged_version: '1.4.0', update_available: false, auto_sync: true, game_count: 42, synced_seconds_ago: 30 },
  '/api/session/status': { activeSessions: 0, appRunning: false },
  '/api/rtsp/sessions': { status: true, sessions: [] },
  '/api/stream-timing': process.env.SHOT_TIMING ? [{
    stream: 'demo', attachment: '0', handle: '1', phase: process.env.SHOT_TIMING, consent: true,
    available: true, elapsed_ms: 42000, remaining_ms: 1758000, bytes: 1468006, partial: 0, host_only: true,
  }] : [],
  '/api/logs/tail': { offset: 0, text: '', reset: false },
  '/api/updates': { releases: [], checked_at: 0, auto_update: true, update_check_interval: 0,
    install_supported: true, update_available: false, phase: 'idle' },
  '/api/auth/sessions': { sessions: [] },
  '/api/tokens': { tokens: [] },
  '/api/token/routes': { status: true, routes: [
    { path: '/api/apps', methods: ['GET', 'POST'] }, { path: '/api/session/status', methods: ['GET'] },
    { path: '/api/clients/list', methods: ['GET'] }, { path: '/api/logs/tail', methods: ['GET'] },
  ] },
  '/api/usb': usbList(process.env.SHOT_USB_DEVICES ?? 'needs_setup'),
  '/api/usb/doctor': { status: true, diagnosis: usbDoctor(process.env.SHOT_USB) },
  '/api/webhooks': { status: true, max: 8, error: null,
    events: ['pairing.paired', 'pairing.unpaired', 'app.started', 'app.stopped', 'session.started', 'session.ended'],
    hooks: [{ url: 'https://home.example/hooks/rubylight', events: ['app.started', 'app.stopped'],
      last: { event: 'app.started', delivery: 'fixture', time_unix_ms: Date.now() - 12 * 60_000, ok: true, http_status: 200, error: null, attempts: 1 } }] },
  // Co-op helper in the folder the user chose;
  // SHOT_COOP=missing shows it not set up yet, SHOT_COOP=failed a folder with another release, SHOT_COOP=blocked
  // one Windows still marks as downloaded, SHOT_COOP=notice another release kept, so the earlier install runs.
  '/api/coop': { mode: { setting: 'nucleus', mode: 'nucleus', label: 'Co-op helper', reason: '' },
    install: { release: { version: '2.4.2', page: 'https://github.com/SplitScreen-Me/splitscreenme-nucleus/releases/tag/v2.4.2' }, ...{
      configured: { state: 'configured', path: 'C:\\Program Files\\Co-op helper', chosen: 'C:\\Program Files\\Co-op helper',
        version: '2.4.2', problem: null, error: null },
      missing: { state: 'missing', path: null, chosen: '', version: null, problem: null, error: null },
      failed: { state: 'failed', path: null, chosen: 'C:\\Program Files\\Co-op helper', version: null, problem: 'version',
        error: 'The CoopHelper.exe in C:\\Program Files\\Co-op helper isn\'t Co-op helper 2.4.2\'s: download 2.4.2 from its release page and choose its folder' },
      blocked: { state: 'failed', path: null, chosen: 'C:\\Program Files\\Co-op helper', version: null, problem: 'blocked',
        error: 'C:\\Program Files\\Co-op helper\\CoopHelper.exe is marked as downloaded from the internet. Unblock the zip before extracting: right-click CoopHelper.zip, choose Properties, tick Unblock, then unpack it again into a new folder' },
      notice: { state: 'configured', path: 'C:\\ProgramData\\Butterpollo\\coop\\2.4.2', chosen: 'C:\\Program Files\\Co-op helper',
        version: '2.4.2', problem: null, error: null,
        notice: 'The CoopHelper.exe in C:\\Program Files\\Co-op helper isn\'t Co-op helper 2.4.2\'s: download 2.4.2 from its release page and choose its folder. Until then Rubylight runs the Co-op helper 2.4.2 an earlier Rubylight installed, in C:\\ProgramData\\Butterpollo\\coop\\2.4.2' },
    }[process.env.SHOT_COOP || 'configured'] },
    available: true, reason: null, elevates: true, admin_protection: false, open_refusal: null, opened: false,
    games: [{ app: 'steam-620', name: 'Skybound', status: 'unknown', reason: null, handler: null, players: null, entry: 'Skybound (Co-op)' }],
    catalog_error: null, sessions: [] },
  '/api/logs/analysis': { status: true, findings: [], since: '2026-10-31T08:02:11Z', until: '2026-10-31T09:41:57Z', read_bytes: 812_544 },
  '/api/session/console': { status: true, recovery: { session_id: 1, console_session_id: 1, can_reattach: false,
    reason: 'Rubylight already runs on the physical console.' } },
  '/api/display/golden_status': { status: true, exists: true, comparison_available: true, current_mismatch_reason: '' },
  '/api/privacy-curtain': { status: true, mode: 'off', active: false, emergency_dismissed: false, can_toggle: false, monitors_covered: 0 },
  // SHOT_TIP: tip, back (it did not help) or applied.
  '/api/advice': { status: true, tip: null, applied: null, ...{
    tip: { tip: { id: 'loss:80000kbps>55000kbps', device: 'Living room TV', missed: false, from_kbps: 80_000, to_kbps: 55_000,
      now: { streams: 5, minutes: 412, lossy: 48, troubled: 4 }, other: null } },
    back: { tip: { id: 'missed:loss:80000kbps>55000kbps', device: 'Living room TV', missed: true, from_kbps: 55_000, to_kbps: 80_000,
      now: { streams: 3, minutes: 190, lossy: 44, troubled: 3 }, other: { streams: 5, minutes: 412, lossy: 48, troubled: 4 } } },
    applied: { applied: { id: '550c9b95-51af-45ab-8b06-a9d2859809ec', device: 'Living room TV', kbps: 55_000 } },
  }[process.env.SHOT_TIP] },
  '/api/frame-limiter/status': { enabled: false, configured_provider: 'none', active_provider: 'none', resolved_path: '' },
  '/api/power': power(),
};

// SHOT_HOME: Home's states, on top of the fixture above.
const home = process.env.SHOT_HOME || '';
const HOMES = ['fresh', 'fresh-off', 'warning', 'ready', 'streaming', 'paired-now'];
if (home && !HOMES.includes(home)) throw new Error(`SHOT_HOME is one of ${HOMES.join(', ')}, not ${home}`);
// SHOT_SESSIONS: the Sessions page's state: full (history, nothing live), live (a stream
// running) or empty.
const sessionsState = process.env.SHOT_SESSIONS || 'full';
if (!['full', 'live', 'empty'].includes(sessionsState)) throw new Error(`SHOT_SESSIONS is full, live or empty, not ${sessionsState}`);
/** One running stream, as `/api/rtsp/sessions` reports it. */
function liveStream() {
  const history = Array.from({ length: 90 }, (_, second) => ({ fps: 119 + (second % 3 === 0 ? 1 : 0) - (second % 29 === 0 ? 3 : 0),
    bitrate_mbps: 44 + 6 * Math.sin(second / 7) + (second % 11 === 0 ? 5 : 0), encode_mean_ms: 2.9, encode_max_ms: 4.1,
    host_processing_mean_ms: 3.2 + 0.3 * Math.sin(second / 4) + (second % 17 === 0 ? 0.6 : 0), host_processing_max_ms: 4.4, frame_age_mean_ms: 0.8,
    rtt_ms: 3.4 + 0.45 * Math.sin(second / 5) + (second % 19 === 0 ? 0.9 : 0), jitter_ms: 0.55 + 0.15 * Math.cos(second / 6) }));
  const timed = (mean_ms) => ({ mean_ms, p95_ms: mean_ms * 1.3, p99_ms: mean_ms * 1.6 });
  const stages = { frames: 1190, window_seconds: 10, delivery: timed(0.12), capture: timed(0.30), hold: timed(0.08), claim: timed(0.05), convert: timed(0.31),
    encode_hw: timed(1.6), collect: timed(0.24), queue: timed(0.06), packetize: timed(0.12), send_queue: timed(0.09), send: timed(0.23),
    present_to_sent: timed(3.2), moonlight_host: timed(2.9) };
  return {
    uuid: 'phone', device_name: 'Pixel 9', role: 'stream', state: 'RUNNING', width: 2400, height: 1080, fps: 120,
    video_format: 1, hdr: false, vrr: false, chroma: '420', bit_depth: 8, encoder: 'amf', capture_backend: 'idd-push', rtt_ms: 3.8, jitter_ms: 0.6,
    encoder_bitrate_kbps: 50_000, pyrowave_minimum_kbps: null,
    pyrowave_recommended_kbps: null, audio_channels: 2, frames_sent: 10_800, bytes_sent: 0, idr_requests: 1,
    uptime_seconds: 754, warnings: [],
    performance: { fps: 120, bitrate_mbps: 47.6, encode_mean_ms: 2.9, encode_p95_ms: 3.4, encode_p99_ms: 3.8,
      host_processing_mean_ms: 3.2, host_processing_p95_ms: 3.7, host_processing_p99_ms: 4.1, host_processing_max_ms: 4.4,
      frame_age_mean_ms: 0.8, frame_age_p95_ms: 1.2, present_to_send_mean_ms: 4.1, send_interval_p99_ms: 9, sample_frames: 240, history, stages },
  };
}
/** The ended sessions `/api/sessions/history` lists, newest first. */
const ended = (seconds) => Math.floor(Date.now() / 1000) - seconds;
const sessionHistory = [
  { id: 'stream-1', device: 'phone', device_name: 'Pixel 9', app_id: 3, app: 'Skybound', role: 'stream', transport: 'moonlight',
    codec: 'hevc', width: 2400, height: 1080, fps: 120, hdr: false, bitrate_kbps: 50_000, requested_bitrate_kbps: 50_000, mean_bitrate_kbps: 47_600,
    mean_fps: 119.4, p95_fps: 117.8, loss_percent: 0.04, end_reason: 'ended', end_detail: '', end_category: null,
    started_unix_ms: (ended(120) - 3_720) * 1000, ended_unix_ms: ended(120) * 1000, duration_ms: 3_720_000 },
  { id: 'stream-2', device: 'tv', device_name: 'Living room TV', app_id: 7, app: 'Jade Circuit', role: 'stream', transport: 'moonlight',
    codec: 'av1', width: 3840, height: 2160, fps: 60, hdr: true, bitrate_kbps: 80_000, requested_bitrate_kbps: 120_000, mean_bitrate_kbps: 76_900,
    mean_fps: 59.8, p95_fps: 58.1, loss_percent: 1.84, end_reason: 'failed', end_category: 'encoder',
    end_detail: 'Stream ended: AMF error AMF_ENCODER_NOT_PRESENT (24)', started_unix_ms: (ended(14_400) - 2_640) * 1000,
    ended_unix_ms: ended(14_400) * 1000, duration_ms: 2_640_000 },
  { id: 'stream-3', device: 'deck', device_name: 'Handheld', app_id: 12, app: 'Starfall Vanguard', role: 'stream', transport: 'moonlight',
    codec: 'h264', width: 0, height: 0, fps: 0, hdr: false, bitrate_kbps: 0, requested_bitrate_kbps: 0, mean_bitrate_kbps: 0,
    mean_fps: 0, p95_fps: 0, loss_percent: null, end_reason: 'start_failed', end_category: null,
    end_detail: 'the stream could not start: the app exited before its first frame', started_unix_ms: ended(90_000) * 1000,
    ended_unix_ms: ended(90_000) * 1000, duration_ms: 0 },
  { id: 'stream-4', device: 'phone', device_name: 'Pixel 9', app_id: 3, app: 'Skybound', role: 'stream', transport: 'webrtc',
    codec: 'pyrowave', width: 2560, height: 1440, fps: 90, hdr: false, bitrate_kbps: 60_000, requested_bitrate_kbps: 60_000, mean_bitrate_kbps: 58_200,
    mean_fps: 89.1, p95_fps: 86.4, loss_percent: null, end_reason: 'interrupted', end_category: null,
    end_detail: 'The host stopped during the session; its duration ends at the host\'s last minute, so the last part is not counted.',
    started_unix_ms: (ended(259_200) - 1_500) * 1000, ended_unix_ms: ended(259_200) * 1000, duration_ms: 1_500_000 },
];
replies['/api/sessions/history'] = { status: true, limit: 200, days: 90, bytes: 262_144, sessions: sessionsState === 'empty' ? [] : sessionHistory };
if (sessionsState === 'live') {
  replies['/api/rtsp/sessions'] = { status: true, sessions: [liveStream()] };
  replies['/api/session/status'] = { activeSessions: 1, appRunning: true, appName: 'Skybound', paused: false, running: true,
    app: { name: 'Skybound', id: 3, uuid: 'steam-620' } };
}
// SHOT_CLIPS: Stream DVR on the Clips page (/api/dvr and /api/dvr/clips).
const clipsState = process.env.SHOT_CLIPS || 'full';
const CLIPS = ['full', 'empty', 'near-full', 'recording', 'off', 'pyrowave'];
if (!CLIPS.includes(clipsState)) throw new Error(`SHOT_CLIPS is one of ${CLIPS.join(', ')}, not ${clipsState}`);
const GiB = 1024 ** 3;
const clipUsed = { 'near-full': 19.2 * GiB, empty: 0 }[clipsState] ?? 4.2 * GiB;
const savedAgo = (minutes) => Date.now() - minutes * 60_000;
const clipFixture = [
  ['clip_skybound_01', 'Skybound', 4, 60_000, 2400, 1080, 120, 'hevc', false, 92 * 1024 ** 2, 'replay', false],
  ['clip_jade_rec', 'Jade Circuit', 95, 754_000, 3840, 2160, 60, 'av1', true, 2.4 * GiB, 'manual', false],
  ['clip_starfall_002', 'Starfall Vanguard', 1_500, 30_000, 1920, 1080, 60, 'h264', false, 41 * 1024 ** 2, 'replay', false],
  ['clip_ashen_rec', 'Ashen Crown', 4_400, 1_312_000, 2560, 1440, 60, 'hevc', true, 1.7 * GiB, 'manual', true],
].map(([id, app_title, minutes, duration_ms, width, height, fps, codec, hdr, size_bytes, kind, recovered]) => ({
  id, app_title, created_unix_ms: savedAgo(minutes), duration_ms, width, height, fps, codec, hdr, container: 'mp4', size_bytes, kind, recovered }));
replies['/api/dvr'] = {
  state: { recording: 'recording', off: 'off', pyrowave: 'unsupported' }[clipsState] ?? 'armed',
  reason: { off: 'disabled', pyrowave: 'pyrowave' }[clipsState] ?? 'none',
  ring_buffered_secs: clipsState === 'off' ? 0 : 48, ring_capacity_secs: 60, recording: clipsState === 'recording',
  recording_elapsed_secs: clipsState === 'recording' ? 134 : 0, quota_used_bytes: clipUsed, quota_limit_bytes: 20 * GiB,
  clips_dir_available: true, container: 'mp4', enabled: clipsState !== 'off', clips_dir: 'D:\\Clips\\Rubylight',
};
replies['/api/dvr/clips'] = { clips: clipsState === 'empty' ? [] : clipFixture, next_cursor: null,
  quota_used_bytes: clipUsed, quota_limit_bytes: 20 * GiB };
/** Requests for the device list so far: paired-now pairs Pixel 9 after the first. */
let clientLists = 0;
const pixel = { uuid: 'phone', name: 'Pixel 9', enabled: true, connected: false, perm: 0x071f1f00 };
if (home || sessionsState === 'live') {
  const skybound = replies['/api/apps'].apps.find(app => app.uuid === 'steam-620');
  Object.assign(skybound, { 'image-path': 'covers/skybound.png', 'last-played': Math.floor(Date.now() / 1000) - 2 * 86400 });
}
for (const app of replies['/api/apps'].apps) if (art[app.uuid]) app['image-path'] = `covers/${app.uuid}.jpg`;
if (home.startsWith('fresh') || home === 'paired-now') {
  Object.assign(metadata, { paired_devices: 0, enable_pairing: home !== 'fresh-off' });
  replies['/api/clients/list'] = { clients: [] };
}
if (['ready', 'streaming', 'paired-now'].includes(home)) {
  metadata.audio_sinks = [{ id: 'speakers', name: 'Speakers', description: 'Realtek Audio', adapter: '', default: true, virtual_sink: false }];
  replies['/api/power'] = power(true);
}
if (home === 'streaming') {
  metadata.webrtc = { enabled: true, running: true };
  replies['/api/config'].webrtc_server = 'enabled';
  replies['/api/session/status'] = { status: true, launch: 'cf6d44cf-b68c-441d-8a3c-00de4cc3b218', activeSessions: 1, appRunning: true, appName: 'Skybound', paused: false, running: true,
    app: { name: 'Skybound', id: 3, uuid: 'steam-620' } };
  replies['/api/rtsp/sessions'] = { status: true, sessions: [liveStream()] };
  replies['/api/privacy-curtain'] = { status: true, mode: 'blank', active: true, emergency_dismissed: false, can_toggle: true, monitors_covered: 1 };
}
const assistant = process.env.SHOT_ASSISTANT || 'off';
const germanDemo = locale.startsWith('de');
const asking = {
  id: 'demo', client: germanDemo ? 'Mein Assistent' : 'My assistant', remaining_seconds: 265,
  reason: germanDemo ? 'Finde heraus, warum der Stream ruckelt.' : 'Find out why the stream stutters.',
};
const helper = '"/opt/rubylight/rubylight-mcp" --assistant --target host';
replies['/api/assistant'] = {
  status: true, requests: assistant !== 'off', enabled: assistant !== 'off', notice: 0,
  local: assistant !== 'phone', connected: ['measurements', 'request', 'control', 'active'].includes(assistant),
  setup: assistant !== 'setup' ? null : {
    cursor: '#fixture', vscode: '#fixture', other: helper,
    claude_code: 'claude mcp add --transport stdio rubylight -- ' + helper, codex: 'codex mcp add rubylight -- ' + helper,
  },
  pending: assistant === 'request' ? asking : null, grant: assistant === 'measurements'
    ? { ...asking, rights: { log: false, suggest: false }, remaining_seconds: 2720 } : null,
  target: 'ask', separate_available: true, proposals: [], devices: [], activity: [],
  agent: {
    enabled: true, active: assistant === 'active', paused: false, killed: false, hotkey: 'Ctrl+Alt+Esc',
    awaiting_approval: assistant === 'control', pending_request_id: assistant === 'control' ? 'demo' : null,
    reason: germanDemo ? 'Fülle das Testformular aus.' : 'Fill in the test form.', remaining_seconds: 2720, takeover_hotkey_registered: true, recent_actions: [],
  },
};
if (replies['/api/config'].mcp_allow_requests) {
  replies['/api/workstations'].agent = {
    active: false, paused: false, awaiting_approval: false, killed: false,
    hotkey: 'Ctrl+Alt+Esc', takeover_hotkey_registered: true, cooldown_remaining_ms: 0, recent_actions: [],
  };
}
const work = process.env.SHOT_WORK || '';
// The host's sentences while the Windows password is missing (services/startup.rs).
const passwordStates = {
  'password': 'Windows needs your password before Work can open.',
  'password-each-time': 'Credential Guard is running. Windows may ask for your password each time Work opens.',
  'password-closed': 'The window for your Windows password was closed, so Work did not open.',
  'password-late': 'The sign-in window timed out. Try again.',
  'password-locked': 'This PC was locked. Unlock it and try again.',
  'password-front': 'Another window came to the front, so Windows did not ask for your password.',
  'password-refused': 'Windows did not open Work with this password. Restart the PC, then try again.',
};
const askingStates = ['asking-button', 'asking-windows', 'asking-again', 'asking-signing_in'];
const workStates = ['setup', 'blocked', 'extras', 'ready', 'live', ...Object.keys(passwordStates), ...askingStates];
if (work && !workStates.includes(work)) throw new Error(`SHOT_WORK is one of ${workStates.join(', ')}, not ${work}`);
if (work) {
  const status = replies['/api/workstations'];
  const done = work !== 'setup' && work !== 'blocked';
  const minutes = count => Date.now() - count * 60_000;
  Object.assign(status, {
    enabled: done,
    setup_state: done ? 'ready' : 'unconfigured',
    capabilities: { security_key: true, wheel_input: true, pen_input: false, clipboard_image: true, files_download: true,
      multi_app: true, microphone: false, desktop_presentation: false },
    provisioning: { enabled: done, port: 55421, playback: done, microphone: false, presentation_default: 'apps',
      applications: [{ id: 1, name: 'Visual Studio Code', path: 'C:\\Program Files\\VS Code\\Code.exe' },
        { id: 2, name: 'Blender', path: 'C:\\Program Files\\Blender Foundation\\Blender\\blender.exe' }],
      shared_folders: [{ id: 1, name: 'Projects', path: 'C:\\Users\\Alex\\Projects', read_only: true }] },
    checks: [
      { id: 'windows', state: 'pass', title: 'Windows Pro/Enterprise', detail: 'Windows 11 Pro, build 26100.' },
      { id: 'console', state: 'pass', title: 'Local sign-in', detail: 'Rubylight is running in the active physical session.' },
      done ? { id: 'provider', state: 'pass', title: 'Child sessions', detail: 'Enabled.' }
        : { id: 'provider', state: 'blocked', title: 'Child sessions', detail: 'Windows child sessions are disabled.',
          repair: { id: 'enable_child_sessions', label: 'Enable child sessions', summary: 'Enables native Windows child-session support.',
            requires_elevation: true, automated: true } },
      { id: 'rdp', state: 'pass', title: 'Loopback RDP', detail: 'Local TermService listener passed checks.' },
      { id: 'encoder', state: 'pass', title: 'Hardware encoder', detail: 'AMD AMF passed the host codec probe.' },
      { id: 'playback', state: done ? 'pass' : 'pending', title: 'Audio routes', detail: 'Dedicated virtual output ready for verification.' },
      { id: 'clipboard', state: done ? 'pass' : 'pending', title: 'Clipboard privacy', detail: 'Checks that clipboard history and cloud sync are off.' },
    ],
  });
  if (done) {
    status.changed_in_windows = ['child_sessions', 'remote_desktop', 'clipboard_history', 'clipboard_sync'];
    const none = status.access.devices[0].grant;
    status.access.idle_policy = { mode: 'idle_timeout', timeout_minutes: 30, disconnect_on_lock: true };
    status.access.devices = [
      { id: 'a'.repeat(64), name: 'Work laptop', enabled: true, grant: { ...none, view: true, control: true, clipboard_read: true, files_read: true, require_approval: true } },
      { id: 'b'.repeat(64), name: 'Pixel 9', enabled: true, grant: { ...none, view: true, wan: true } },
      { id: 'c'.repeat(64), name: 'Living room TV', enabled: true, grant: none },
    ];
    status.access.activity = [
      { at_ms: minutes(4), kind: 'started', device: 'Work laptop', path: 'lan' },
      { at_ms: minutes(26), kind: 'viewer_joined', device: 'Pixel 9', path: 'wan' },
      { at_ms: minutes(90), kind: 'declined', device: 'Pixel 9', path: 'wan' },
    ];
  }
  if (work === 'blocked' || work === 'extras') {
    // The host's own sentences (rust/host/web/src/web/workstations/obstacles.rs).
    const press = (id, label, summary, more) => ({ label, repair: { id, label, summary, automated: true, ...more } });
    const password = detail => ({ id: 'password', detail,
      action: press('ask_for_password', 'Enter the password', 'Windows asks for your password in its own window on this PC.') });
    const windows = (...changes) => press('change_windows', 'Let Rubylight change this',
      'If you turn Work off, Rubylight puts all of this back.', { changes }).repair;
    const change = (label, ...changes) => ({ label, repair: windows(...changes) });
    const blocks = [
      { id: 'child_sessions_off', detail: 'Windows doesn’t allow a second session beside yours yet.',
        action: change('Rubylight allows it. Windows may ask for your password.', 'child_sessions') },
      { id: 'remote_desktop_off', detail: 'Remote Desktop is switched off in Windows, and Work runs on it.',
        action: change('Rubylight switches it on. The Windows firewall stays as it is, so other PCs still can’t connect.', 'remote_desktop') },
      { id: 'clipboard',
        detail: 'Windows keeps a history of what you copy or sends it to your other devices, and what is copied in Work could go along.',
        action: change('Rubylight switches the clipboard history and the clipboard sync off.', 'clipboard_history', 'clipboard_sync') },
      password('Windows needs your password before Work can open.'),
    ].map(one => ({ ...one, blocks: true }));
    const extras = [
      { id: 'sound', detail: 'Windows plays through the virtual speakers that Work needs, so Work has no sound.',
        action: press('restore_pc_speakers', 'Use the PC’s speakers again',
          'Windows plays through Speakers (Desk) again, and Work has the virtual speakers to itself.', { speakers: 'Speakers (Desk)' }) },
      { id: 'folders', detail: 'These shared folders are not on this PC: Projects.', action: { label: 'Review the setup', open: 'setup' } },
    ].map(one => ({ ...one, blocks: false }));
    status.obstacles = work === 'extras' ? extras : [...blocks, ...extras];
    if (work === 'blocked') {
      status.one_press = windows('child_sessions', 'remote_desktop', 'clipboard_history', 'clipboard_sync');
      Object.assign(status, { enabled: true, setup_state: 'blocked', setup_message: blocks[0].detail });
      Object.assign(status.provisioning, { enabled: true, playback: true });
    }
  }
  if (passwordStates[work]) {
    const detail = passwordStates[work];
    const repair = { id: 'ask_for_password', label: 'Enter the password', summary: 'Windows asks for your password in its own window on this PC.', automated: true };
    Object.assign(status, { setup_state: 'blocked', setup_message: detail,
      obstacles: [{ id: 'password', blocks: true, detail, action: { label: repair.label, repair } }] });
  }
  if (askingStates.includes(work)) {
    Object.assign(status, { setup_state: 'checking', setup_message: 'Work is checking this PC.', asking: work.slice('asking-'.length), obstacles: [] });
  }
  if (work === 'live') {
    status.session = {
      generation: 7, phase: 'active', started_at_ms: minutes(42), presentation: 'apps', presentation_label: 'Visual Studio Code and Blender',
      controller: { id: 'v1', name: 'Work laptop', role: 'controller', path: 'lan', connected_at_ms: minutes(41) },
      viewers: [{ id: 'v2', name: 'Pixel 9', role: 'viewer', path: 'wan', presentation: 'single_app', presentation_label: 'Blender' }],
      affected_apps: ['Code.exe', 'blender.exe'],
      telemetry: {
        cpu: { value: 24, unit: '%', scope: 'workstation session', limit: 60 }, gpu: { value: 18, unit: '%', scope: 'workstation encoder' },
        vram: { value: 1.4, unit: 'GiB', scope: 'workstation surfaces' }, ram: { value: 2048, unit: 'MiB', scope: 'workstation processes' },
        bandwidth: { value: 18.5, unit: 'Mbps', scope: 'workstation stream', limit: 40 },
        throttled: true, throttle_reason: 'Local game active on physical display',
      },
    };
    status.processes = [
      { pid: 4120, name: 'Code.exe', title: 'main.rs - Visual Studio Code', start_time_ms: minutes(41), cpu_percent: 6.2, memory_mib: 812 },
      { pid: 5532, name: 'blender.exe', title: 'Blender', start_time_ms: minutes(20), cpu_percent: 12.8, memory_mib: 1480 },
      { pid: 960, name: 'explorer.exe', start_time_ms: minutes(42), cpu_percent: 0.3, memory_mib: 96, protected: true },
    ];
    status.displays = [{ id: 'd1', label: 'Workstation display', width: 2560, height: 1440, refresh_hz: 60, scale_percent: 125, orientation: 'landscape', primary: true, virtual: true }];
    status.peripherals = [{ id: 'p1', kind: 'playback', label: 'Workstation speakers', device_id: 'a'.repeat(64), device_name: 'Work laptop', active: true, direction: 'output' }];
  }
}
// SHOT_DOCTOR=late (with SHOT_HOME=streaming): the last 30 seconds had late pictures, as Stream Doctor reports them.
if (process.env.SHOT_DOCTOR === 'late') {
  const stream = { ...liveStream(), stutter_recent: { windows: 6, pictures: 3540, late_pictures: 212, lost_ms: 418, dominant: 'encode',
    stages: [{ id: 'encode', lost_ms: 301, percent: 72 }, { id: 'capture', lost_ms: 117, percent: 28 }], not_measured: ['game', 'network', 'decode', 'present'] } };
  replies['/api/rtsp/sessions'] = { status: true, sessions: [stream] };
}
// SHOT_RELAY: the away wake relay panel on /settings/network: on (two relays, one not refreshing) or off.
const relayState = process.env.SHOT_RELAY || '';
if (relayState && !['on', 'off'].includes(relayState)) throw new Error(`SHOT_RELAY is on or off, not ${relayState}`);
{
  const now = Math.floor(Date.now() / 1000);
  replies['/api/wake-relay'] = { enabled: relayState === 'on', epoch: 2, relays: relayState ? [
    { id: 'a'.repeat(64), name: 'Living room Shield', enrolled_unix: now - 9 * 86400, last_seen_unix: now - 180 },
    { id: 'b'.repeat(64), name: '', enrolled_unix: now - 30 * 86400, last_seen_unix: now - 3 * 3600 },
  ] : [] };
}
// SHOT_PAIR: pairing on /devices, with two devices paired already: on (a code shows), pin (a device
// waits for its PIN) or now (a third device pairs a few seconds in; with SHOT_WAIT=7000).
const pair = process.env.SHOT_PAIR || '';
if (pair && !['on', 'pin', 'now'].includes(pair)) throw new Error(`SHOT_PAIR is on, pin or now, not ${pair}`);
if (pair) {
  metadata.enable_pairing = true;
  replies['/api/config'].enable_pairing = true;
}
if (pair === 'pin') {
  replies['/api/clients/pending'] = { requests: [{
    uniqueid: 'deck', request_id: 'db87018a-e058-444e-b279-dd98dd2eb900',
    name: stress === 'de' ? 'Wohnzimmer-Fernseher (Bildschirmeinstellungen)' : stress === 'cjk' ? 'リビング有機ELテレビ4K' : 'Steam Deck',
    address: '192.0.2.31', age_seconds: 12,
  }] };
}
replies['/api/session-guests'] = { guests: [], waiting: [], policy: 'ask', default_permission: 'controller',
  owner: null, owner_name: null, max_guests: 4, version: 1, keyboard_mouse: null };
// Home's invites: one link not used yet and one friend's device paired from a link (Unix seconds).
replies['/api/session-guests/invites'] = {
  links: [{ id: 1, permission: 'controller', created: Math.floor(Date.now() / 1000) - 3600, expires: Math.floor(Date.now() / 1000) + 23 * 3600 }],
  friends: [{ uuid: 'friend-1', name: 'Sam’s Pixel', permission: 'controller', until: Math.floor(Date.now() / 1000) + 3 * 86400 }],
  max_links: 8,
  default_seconds: 86400,
};
// States of the Settings, Logs and API tokens pages.
{
  const now = Math.floor(Date.now() / 1000);
  const browser = (id, device_label, remote_address, seen, current = false) => ({ id, current, username: 'alex', created_at: now - 9 * 86400,
    expires_at: now + 7200, refresh_expires_at: now + 6 * 86400, last_seen: now - seen, remember_me: true, user_agent: '', remote_address, device_label });
  replies['/api/auth/sessions'] = { sessions: [browser('s1', 'Chrome on Windows', '192.168.1.20', 5, true), browser('s2', 'Safari on iPhone', '192.168.1.31', 7200),
    ...(process.env.SHOT_BROWSERS === 'many' ? Array.from({ length: 7 }, (_, i) => browser(`m${i}`, `Firefox on ${['Linux', 'Android', 'macOS'][i % 3]}`, `2001:db8:85a3::8a2e:370:73${i}4`, 86400 * (i + 1))) : [])] };
  replies['/api/internet-play'] = { enabled: true, portMapping: true, mapping: { enabled: true, method: 'UPnP', externalIpv4: '203.0.113.24',
    mapped: [{ protocol: 'UDP', port: 47998 }, { protocol: 'TCP', port: 47984 }], failed: [{ protocol: 'UDP', port: 48010, reason: 'The router gave this port to another device.' }],
    error: null, ipv6Method: null, ipv6Pinholes: 0, ipv6Error: null }, externalIp: '203.0.113.24',
    rendezvous: { public: [], nat: 'cone', stunError: null, devices: 2, published: 2, dhtError: null, paths: [{ device: 'Pixel 9', peer: '198.51.100.7:40112', connected: true }], pathErrors: [] },
    notes: [] };
  const scope = (path, ...methods) => ({ path, methods });
  const tokens = [['Home automation', 40, [scope('/api/session/status', 'GET')]], ['Backup script', 12, [scope('/api/apps', 'GET', 'POST'), scope('/api/clients/list', 'GET'), scope('/api/logs/tail', 'GET')]]];
  replies['/api/tokens'] = { tokens: !process.env.SHOT_TOKENS ? [] : Array.from({ length: process.env.SHOT_TOKENS === 'many' ? 14 : 1 }, (_, i) => ({
    hash: (i * 7919 + 4096).toString(16).padStart(6, '0').repeat(10).slice(0, 64), username: 'alex', created_at: now - (i + 1) * 5 * 86400, scopes: tokens[(i + 1) % 2][2] })) };
  if (process.env.SHOT_LOGS) {
    const said = [['INFO', 'butterpollo::rtsp: SETUP video port=47998 client=pixel-9'], ['INFO', 'butterpollo::video: encoder=av1_amf 2400x1080@120 bitrate=50000 kbps'],
      ['DEBUG', 'butterpollo::capture: frame age 0.8 ms, 120 fps'], ['WARN', 'butterpollo::audio: default output changed to "Speakers (Realtek Audio)", reopening the capture stream for this session'],
      ['INFO', 'butterpollo::input: gamepad 0 connected type=xbox'], ['ERROR', 'butterpollo::video::amf: SubmitInput failed: AMF_INPUT_FULL (12) after 3 tries; the frame was dropped']];
    const log = Array.from({ length: 220 }, (_, i) => `${new Date(Date.now() - (220 - i) * 1700).toISOString()} ${said[i % 13 === 7 ? 3 : i % 41 === 30 ? 5 : [0, 1, 2, 4][i % 4]].map((word, at) => at ? word : word.padStart(5)).join(' ')}`).join('\n') + '\n';
    replies['/api/logs/tail'] = { status: true, offset: Buffer.byteLength(log), size: Buffer.byteLength(log), text: log, reset: false };
    replies['/api/logs/analysis'].findings = [{ id: 'amf-full', category: 'encoder', level: 'error', title: 'The encoder fell behind', explanation: 'The graphics card could not encode every frame in time, so some were dropped.',
      fix: 'Lower the resolution or frame rate, or choose the Speed quality preset.', link: 'https://github.com/RamazanKara/Rubylight', setting: 'amd_quality', count: 5,
      first_seen: new Date(Date.now() - 340_000).toISOString(), last_seen: new Date(Date.now() - 52_000).toISOString(), sample: said[5][1] }];
  }
  if (process.env.SHOT_UPDATE) Object.assign(replies['/api/updates'], { checked_at: now - 900, next_check_at: now + 85500, update_available: true, latest_version: '3.0.0',
    update_check_interval: 86400, releases: [{ tag_name: 'v3.0.0', name: 'Rubylight 3.0', body: 'A new console.', html_url: 'https://github.com/RamazanKara/Rubylight/releases', prerelease: false, published_at: '2026-10-28T10:00:00Z' }] });
  const nvidia = process.env.SHOT_NVIDIA;
  if (nvidia) {
    metadata.gpus = [{ name: 'NVIDIA GeForce RTX 5080', vendor: 0x10de, dedicated_memory: 16 << 30, luid: [1, 0], pnp_id: null }];
    replies['/api/nvidia-component'] = { state: nvidia, done: 88e6, total: 21e7, error: nvidia === 'failed' ? 'The download stopped: the connection was closed.' : null, installed: nvidia === 'ready', outdated: false, nvidia_gpu: true };
    metadata.nvidia_enhancements = { component: replies['/api/nvidia-component'], rtx_hdr: nvidia === 'ready', rtx_video: false, errors: { rtx_video: 'The driver is too old for it.' } };
  }
}
/** Whether the fake host answers. */
let down = false;
const listed = (name, pathname) => (process.env[name] || '').split(',').includes(pathname);

/** Answers that change while a page is open. */
// Home polls the co-op sessions alone.
replies['/api/coop/sessions'] = { sessions: replies['/api/coop'].sessions };

function dynamic(pathname) {
  if (pair === 'now') {
    const deck = { uuid: 'deck', name: 'Steam Deck', enabled: true, connected: false, perm: 0x07001f00 };
    const before = replies['/api/clients/list'].clients;
    if (pathname === '/api/clients/list') return { clients: ++clientLists > 1 ? [...before, deck] : before };
    if (pathname === '/api/metadata') return { ...metadata, paired_devices: before.length + (clientLists > 1 ? 1 : 0) };
    return undefined;
  }
  if (home !== 'paired-now') return undefined;
  if (pathname === '/api/clients/list') return { clients: ++clientLists > 1 ? [pixel] : [] };
  if (pathname === '/api/metadata') return { ...metadata, paired_devices: clientLists > 1 ? 1 : 0 };
  return undefined;
}
/** A pairing QR code's picture that encodes nothing: three finder squares and a fixed fill. */
function sampleQr(size = 29) {
  let seed = 7, cells = '';
  const finder = (x, y) => x >= 0 && y >= 0 && x < 7 && y < 7 && (x % 6 === 0 || y % 6 === 0 || (x > 1 && x < 5 && y > 1 && y < 5));
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
      const corner = [[0, 0], [size - 7, 0], [0, size - 7]].find(([cx, cy]) => x - cx >= -1 && x - cx < 8 && y - cy >= -1 && y - cy < 8);
      if (corner ? finder(x - corner[0], y - corner[1]) : (seed >>> 16) % 2) cells += `M${x} ${y}h1v1h-1z`;
    }
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-2 -2 ${size + 4} ${size + 4}" shape-rendering="crispEdges"><path d="${cells}"/></svg>`;
}
/** The wake status: an adapter that needs a setting turned on, or (`ready`) one that wakes the PC. */
function power(ready = false) {
  return {
    status: true,
    wake: { revision: 1, primary: '9c:6b:00:12:34:56', targets: [
      { mac: '9c:6b:00:12:34:56', kind: 'ethernet', connected: true, route: true, broadcasts: ['192.168.6.255'], state: ready ? 'ready' : 'needs_setup',
        checks: [{ id: 'wake_enabled', state: ready ? 'ok' : 'error' }, { id: 'magic_packet', state: 'ok' }, { id: 'magic_packet_only', state: ready ? 'ok' : 'warning' }] },
      { mac: '9c:6b:00:ab:cd:ef', kind: 'wifi', connected: false, route: false, broadcasts: [], state: 'experimental', checks: [] },
    ], system: { sleep: 's3', modern_standby: false, hibernate: true, fast_startup: 'active', shutdown_wake: 'firmware_unknown' } },
    idle_sleep: { state: 'armed', minutes: 30, reason: 'waiting for console activity', remaining_seconds: 1260 },
    last_sleep: null,
    fix: { running: false, changes: ready ? [] : ['Realtek PCIe 2.5GbE: allow this device to wake the computer',
      'Realtek PCIe 2.5GbE: only allow a magic packet to wake the computer'], skipped: [], error: null,
    fast_startup_off_offered: true, last: null },
  };
}

if (stress === 'de') {
  metadata.host_name = 'Wohnzimmer-Streamingrechner';
  replies['/api/config'].sunshine_name = metadata.host_name;
  if (replies['/api/clients/list'].clients[0]) replies['/api/clients/list'].clients[0].name = 'Tragbares Handheld-Gerät';
  if (replies['/api/clients/list'].clients[1]) replies['/api/clients/list'].clients[1].name = 'Wohnzimmer-Fernseher (Bildschirmeinstellungen)';
  replies['/api/apps'].apps[2].name = 'Himmelsstürmer: Überarbeitete Gesamtausgabe';
  replies['/api/apps'].apps[3].name = 'Schattenkrone-Chroniken';
  replies['/api/apps'].apps[7].name = 'Sternenfall-Vorhut';
  replies['/api/apps'].apps[8].name = 'Nachtkurier-Geschwindigkeitsrausch';
  sessionHistory[0].device_name = 'Tragbares Handheld-Gerät';
  sessionHistory[0].app = 'Himmelsstürmer: Überarbeitete Gesamtausgabe';
  sessionHistory[1].device_name = 'Wohnzimmer-Fernseher (Bildschirmeinstellungen)';
  sessionHistory[1].app = 'Jadeschaltkreis-Erweiterung';
  sessionHistory[1].end_detail = 'Netzwerkverbindungsunterbrechungsprotokoll: Übertragungsrate überschritten';
  clipFixture[0].app_title = 'Himmelsstürmer: Überarbeitete Gesamtausgabe';
  clipFixture[1].app_title = 'Jadeschaltkreis-Erweiterung';
  clipFixture[2].app_title = 'Sternenfall-Vorhut';
  clipFixture[3].app_title = 'Schattenkrone-Chroniken';
} else if (stress === 'cjk') {
  metadata.host_name = 'リビングゲーム配信サーバー';
  replies['/api/config'].sunshine_name = metadata.host_name;
  if (replies['/api/clients/list'].clients[0]) replies['/api/clients/list'].clients[0].name = '携帯ゲーム端末・黒';
  if (replies['/api/clients/list'].clients[1]) replies['/api/clients/list'].clients[1].name = 'リビング有機ELテレビ4K';
  replies['/api/apps'].apps[2].name = '蒼穹の境界：完全版エディション';
  replies['/api/apps'].apps[3].name = '灰燼の王冠・特別収録版';
  replies['/api/apps'].apps[7].name = '星降る前衛戦記';
  replies['/api/apps'].apps[8].name = '夜明けの宅配人DX';
  sessionHistory[0].device_name = '携帯ゲーム端末・黒';
  sessionHistory[0].app = '蒼穹の境界：完全版エディション';
  sessionHistory[1].device_name = 'リビング有機ELテレビ4K';
  sessionHistory[1].app = '翡翠回路リマスター';
  sessionHistory[1].end_detail = 'ストリーム終了：帯域幅制限およびエンコーダ再初期化タイムアウト';
  clipFixture[0].app_title = '蒼穹の境界：完全版エディション';
  clipFixture[1].app_title = '翡翠回路リマスター';
  clipFixture[2].app_title = '星降る前衛戦記';
  clipFixture[3].app_title = '灰燼の王冠・特別収録版';
}

// Match the live session to its local library entry and device after stress strings
// and diagnostic cases have been applied. Overrides affect fixtures only.
if (process.env.SHOT_HOST) {
  metadata.host_name = process.env.SHOT_HOST;
  replies['/api/config'].sunshine_name = process.env.SHOT_HOST;
}
const featured = replies['/api/apps'].apps.find(app => app.uuid === 'steam-620');
if (process.env.SHOT_GAME) featured.name = process.env.SHOT_GAME;
const current = replies['/api/session/status'];
if (current.app?.uuid === featured.uuid) current.appName = current.app.name = featured.name;
const phone = replies['/api/clients/list'].clients.find(client => client.uuid === 'phone') || pixel;
if (process.env.SHOT_DEVICE) phone.name = process.env.SHOT_DEVICE;
for (const stream of replies['/api/rtsp/sessions'].sessions) {
  if (stream.uuid === phone.uuid) stream.device_name = phone.name;
}

/** SHOT_CHECK: what a picture hides. Runs in the page; one line per fault. */
function layoutFaults() {
  const found = [];
  const named = el => `${el.tagName.toLowerCase()}${el.id ? `#${el.id}` : ''}.${[...el.classList].filter(c => !c.startsWith('svelte-')).join('.')} "${(el.getAttribute('aria-label') || el.innerText || el.value || '').trim().replace(/\s+/g, ' ').slice(0, 50)}"`;
  const wide = document.documentElement.scrollWidth - innerWidth;
  if (wide > 0) found.push(`page scrolls sideways by ${wide}px`);
  const shown = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) && !el.closest('.visually-hidden, [inert]');
  for (const el of document.querySelectorAll('body *')) {
    if (el instanceof SVGElement || !shown(el)) continue;
    const box = el.getBoundingClientRect();
    if (box.width < 2 || box.height < 2) continue;
    const style = getComputedStyle(el);
    const scroller = el.parentElement?.closest('*') && (() => {
      for (let up = el.parentElement; up; up = up.parentElement) if (/auto|scroll|hidden|clip/.test(getComputedStyle(up).overflowX)) return up;
      return null;
    })();
    if (!scroller && (box.right > innerWidth + 1 || box.left < -1)) found.push(`off the page: ${named(el)}`);
    const text = [...el.childNodes].some(node => node.nodeType === 3 && node.data.trim());
    if (text && el.scrollWidth > el.clientWidth + 1 && /hidden|clip/.test(style.overflowX)) found.push(`cut text: ${named(el)}`);
    if (el.matches('a[href], button, input, select, textarea, summary, [role=button], [role=tab], [role=switch]')) {
      const label = el.matches('input') ? el.closest('label') : null;
      const hit = label ? label.getBoundingClientRect() : box;
      const inline = el.matches('a') && style.display === 'inline';
      const spread = getComputedStyle(el, '::after');
      const grown = spread.position === 'absolute' ? { height: parseFloat(spread.height) || 0, width: parseFloat(spread.width) || 0 } : { height: 0, width: 0 };
      if (!inline && (Math.max(hit.height, grown.height) < 43.5 || Math.max(hit.width, grown.width) < 43.5)) found.push(`small target ${Math.round(hit.width)}x${Math.round(hit.height)}: ${named(el)}`);
      if (!(el.getAttribute('aria-label') || el.getAttribute('aria-labelledby') || el.innerText?.trim() || el.labels?.length || el.title || el.getAttribute('placeholder'))) found.push(`no name: ${named(el)}`);
    }
  }
  return [...new Set(found)];
}

/** SHOT_TEXT: what people read or hear on the page, in document order. Runs in the page. */
function pageTexts() {
  const found = [document.title];
  const plain = text => text.replace(/\s+/g, ' ').trim();
  const walk = node => {
    for (const child of node.childNodes) {
      if (child.nodeType === 1 && !['SCRIPT', 'STYLE'].includes(child.tagName)) {
        for (const name of ['title', 'placeholder', 'aria-label', 'alt', 'label', 'aria-description', 'aria-valuetext', 'data-label', 'id', 'href', 'value']) {
          if (child.getAttribute(name)) found.push(`${child.tagName.toLowerCase()} ${name}: ${plain(child.getAttribute(name))}`);
        }
        // One line for each element that holds words of its own, whatever nodes they are cut into.
        if ([...child.childNodes].some(inner => inner.nodeType === 3 && inner.data.trim())) found.push(`${child.tagName.toLowerCase()}: ${plain(child.textContent)}`);
        walk(child);
      }
    }
  };
  walk(document.body);
  return found;
}

(async () => {
  fs.mkdirSync(out, { recursive: true });
  const { createServer } = await import('vite');
  const { svelte } = await import('@sveltejs/vite-plugin-svelte');
  const { texts } = await import('../i18n/plugin.mjs');
  const server = await createServer({ root: path.join(__dirname, '..'), configFile: false, plugins: [process.env.SHOT_PLAIN ? { ...texts(), transform: undefined } : texts({ pseudo: !!process.env.SHOT_PSEUDO }), svelte()],
    server: { host: '127.0.0.1', port: 0, hmr: false } });
  await server.listen();
  const base = `http://127.0.0.1:${server.httpServer.address().port}`;
  const browser = await chromium.launch({ headless: true,
    // Nobody clicks in the fake desktop, so its sound may start by itself.
    ...(process.env.SHOT_DESKTOP ? { args: ['--autoplay-policy=no-user-gesture-required'] } : {}),
    ...(process.env.CHROMIUM_EXECUTABLE ? { executablePath: process.env.CHROMIUM_EXECUTABLE } : {}) });
  try {
    for (const [form, viewport] of Object.entries(forms)) {
      for (const theme of themes) {
        const page = await browser.newPage({ viewport, colorScheme: theme, ...(locale ? { locale } : {}),
          ...(process.env.SHOT_DESKTOP && viewport.width < 900 ? { hasTouch: true, isMobile: true } : {}),
          ...({ contrast: { contrast: 'more' }, forced: { forcedColors: 'active' }, still: { reducedMotion: 'reduce' } }[process.env.SHOT_MEDIA] || {}) });
        page.setDefaultTimeout(Number(process.env.SHOT_TIMEOUT || 8000));
        await page.route('**/*', async route => {
          const url = new URL(route.request().url());
          if (process.env.SHOT_COVERS && url.hostname === 'cdn2.steamgriddb.com') return route.fulfill({ path: demoArt(url.pathname) });
          if (url.origin !== base) return route.abort();
          if (process.env.SHOT_COVERS && url.pathname === '/api/covers/steamgriddb') return route.fulfill({ json: foundCovers(url.searchParams) });
          if (!url.pathname.startsWith('/api/')) return route.continue();
          if (down) return route.abort();
          if (listed('SHOT_HANG', url.pathname)) return undefined;
          if (listed('SHOT_FAIL', url.pathname)) return route.fulfill({ status: 500, json: { status: false, error: 'The host could not read its state file.' } });
          if (route.request().method() === 'POST' && url.pathname === '/api/pairing/qr') {
            return route.fulfill({ json: { status: true, codes: [{ address: metadata.pc_address, svg: sampleQr(), uri: 'rubylight://pair?fixture' }],
              name: metadata.host_name, expires_in_seconds: 180 } });
          }
          if (route.request().method() !== 'GET') return route.fulfill({ json: { status: true } });
          const owner = url.pathname.match(/^\/api\/apps\/([^/]+)\/cover$/)?.[1];
          if (art[owner] && !process.env.SHOT_COVER) return route.fulfill({ path: artFile(owner) });
          if ((home || sessionsState === 'live') && url.pathname === '/api/apps/steam-620/cover') {
            return route.fulfill({ path: cover });
          }
          return route.fulfill({ json: dynamic(url.pathname) ?? replies[url.pathname] ?? { status: true, available: false, enabled: false } });
        });
        if (process.env.SHOT_STREAM) await page.addInitScript(fakeStream.install, { state: process.env.SHOT_STREAM, pad: process.env.SHOT_PAD || '', stress });
        if (process.env.SHOT_DESKTOP) await page.addInitScript(fakeWork.install, { stress });
        for (const where of pages) {
          clientLists = 0;
          down = process.env.SHOT_DOWN === 'start';
          await page.goto(base + where);
          if (process.env.SHOT_HANG) await page.waitForTimeout(1500);
          else await page.waitForLoadState('networkidle');
          if (process.env.SHOT_DESKTOP) {
            await page.waitForFunction(() => document.documentElement.dataset.shot);
            const shot = await page.evaluate(() => document.documentElement.dataset.shot);
            if (shot !== 'ready') throw new Error(shot);
          }
          await page.waitForTimeout(Number(process.env.SHOT_WAIT || 300));
          for (const edit of (process.env.SHOT_SET || '').split(';').filter(Boolean)) {
            const [, control, to] = edit.match(/^([^=]*)=(.*)$/s);
            const field = page.locator('main').getByLabel(control, { exact: true }).first();
            const kind = await field.evaluate(el => el.tagName === 'SELECT' ? 'menu' : el.type === 'checkbox' || el.getAttribute('role') === 'switch' ? 'switch' : 'text');
            if (kind === 'menu') await field.selectOption({ label: to });
            else if (kind === 'switch') await field.setChecked(to === 'on', { force: true });
            else await field.fill(to);
          }
          if (process.env.SHOT_DOWN && !down) {
            down = true;
            await page.locator('.reconnecting').waitFor({ timeout: 20_000 });
            await page.waitForTimeout(300);
          }
          for (const button of (process.env.SHOT_CLICK || '').split(',').filter(Boolean)) {
            await page.getByRole('button', { name: button, exact: true }).first().click();
            await page.waitForTimeout(300);
          }
          // Folds inside folds open on the next round.
          for (let round = 0; process.env.SHOT_OPEN === 'all' && round < 3; round++) {
            await page.evaluate(() => document.querySelectorAll('main details:not([open]) > summary').forEach(summary => summary.click()));
            await page.waitForTimeout(300);
          }
          for (const fold of (process.env.SHOT_OPEN === 'all' ? '' : process.env.SHOT_OPEN || '').split(',').filter(Boolean)) {
            await page.locator('summary', { hasText: fold }).first().click();
            await page.waitForTimeout(300);
          }
          if (process.env.SHOT_HOLD) {
            await page.keyboard.down(process.env.SHOT_HOLD);
            await page.waitForTimeout(1300);
            await page.keyboard.up(process.env.SHOT_HOLD);
            await page.waitForTimeout(300);
          }
          for (const key of (process.env.SHOT_KEYS || '').split(',').filter(Boolean)) {
            await page.keyboard.press(key);
            await page.waitForTimeout(300);
          }
          if (process.env.SHOT_TYPE) {
            await page.keyboard.type(process.env.SHOT_TYPE);
            await page.waitForTimeout(300);
          }
          // SHOT_SCROLL=<selector> brings that element to the top of a desktop shot.
          if (process.env.SHOT_SCROLL) await page.locator(process.env.SHOT_SCROLL).first().evaluate(el => el.scrollIntoView({ block: "start" }));
          if (process.env.SHOT_SETTLE) await page.waitForTimeout(Number(process.env.SHOT_SETTLE));
          const desk = where.match(/^\/work\/\?shot=(.+)$/)?.[1];
          const name = desk ? `work-${desk}` : where === '/' ? 'home' : where.slice(1).replace(/#.*$/, '').replace(/[?=&%]+/g, '-').replace(/\/$/, '').replace(/\.html$/, '').replace(/\//g, '-') || 'home';
          const file = path.join(out, `${label}-${name}-${theme}-${form}.png`);
          // The live desktop is a window's size on every form: it has nothing to scroll.
          const full = desk ? !(await page.locator('video').count()) : viewport.width < 900 || !!process.env.SHOT_FULL;
          // A window as tall as the page, so what sticks to its bottom edge (the tab bar, a save bar) lands there.
          if (full) {
            const height = await page.evaluate(() => document.documentElement.scrollHeight);
            await page.setViewportSize({ width: viewport.width, height: Math.max(viewport.height, height) });
            await page.waitForTimeout(150);
          }
          if (process.env.SHOT_TEXT) fs.writeFileSync(file.replace(/png$/, 'txt'), `${(await page.evaluate(pageTexts)).join('\n')}\n`);
          else await page.screenshot({ path: file });
          if (process.env.SHOT_CHECK) for (const line of await page.evaluate(layoutFaults)) console.log(`  ${name} ${theme} ${form}: ${line}`);
          if (full) await page.setViewportSize(viewport);
          console.log(file);
        }
        await page.close();
      }
    }
  } finally {
    await browser.close();
    await server.close();
  }
})().catch(error => { console.error(error); process.exit(1); });
