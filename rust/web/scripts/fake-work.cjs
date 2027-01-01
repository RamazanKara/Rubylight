// A fake host for the browser desktop's screenshots (scripts/screenshots.cjs, SHOT_DESKTOP).
// `install` runs in the page before its scripts: it answers /work/auth, /work/signal and the WebRTC
// connection as a host would, then presses the page's own buttons until the state shows. The desktop
// is a canvas drawn in the page. Nothing here ships: only the screenshot script loads it.
//
// SHOT_DESKTOP takes one state or several with commas, each its own picture (work-<state>):
//   signin, short-code, denied, approving, connecting   before the desktop
//   live, bare (the bar gone), viewer, menu
//   people, clipboard, files, files-upload, files-none, display, diagnostics   one open panel
//   choose (the whole desktop instead of shared apps), share (the same while others watch), restart, end   a question first
//   lost (reconnecting), blocked (the browser holds picture and sound back), notice
//   disconnected, revoked, expired, ended, unconfirmed, check   after the desktop

const STATES = ['signin', 'short-code', 'denied', 'approving', 'connecting', 'live', 'bare', 'viewer', 'menu',
  'choose', 'people', 'clipboard', 'files', 'files-upload', 'files-none', 'display', 'diagnostics', 'share', 'restart',
  'end', 'lost', 'blocked', 'notice',
  'disconnected', 'revoked', 'expired', 'ended', 'unconfirmed', 'check'];

/** The page address that shows a state. */
const address = state => {
  if (!STATES.includes(state)) throw new Error(`SHOT_DESKTOP is one of ${STATES.join(', ')}, not ${state}`);
  return `/work/?shot=${state}`;
};

/** Runs in the page. `stress` is SHOT_STRESS. */
function install({ stress = '' }) {
  if (!location.pathname.startsWith('/work')) return;
  const state = new URL(location.href).searchParams.get('shot') || 'signin';
  const long = stress === 'de';
  const words = long
    ? { host: 'Arbeitszimmer-Hauptrechner (Dachgeschoss)', me: 'Firefox auf dem Besprechungsraum-Notebook', friend: 'Qualitätssicherungs-Tablet Süd',
        apps: 'Freigegebene Anwendungsfenster', code: 'Entwicklungsumgebung Visual Studio Code', desktop: 'Vollständige Arbeitsplatzoberfläche',
        projects: 'Projektunterlagen', reports: 'Geschäftsberichte-Archiv', file: 'Quartalsabschlussbesprechung-Protokoll-Endfassung.docx' }
    : { host: 'Studio PC', me: 'Chrome on Linux', friend: 'Review iPad', apps: 'Shared applications', code: 'Visual Studio Code', desktop: 'Full workstation desktop',
        projects: 'Projects', reports: 'Reports', file: 'Quarterly review.docx' };
  const later = (run, ms = 5) => setTimeout(run, ms);
  const viewer = state === 'viewer';
  const audience = [
    { id: 'm1', name: words.me, role: 'controller', path: 'lan' },
    { id: 'm2', name: words.friend, role: 'viewer', path: 'wan', presentation: 'apps' },
    { id: 'm3', name: long ? 'Vertretungsnotebook' : 'Mira’s laptop', role: 'viewer', path: 'lan', presentation: 'apps' },
  ];
  const watched = ['people', 'share', 'viewer'].includes(state);
  const shares = state === 'files-none' ? [] : [
    { id: 1, name: words.projects, read_only: false }, { id: 2, name: words.reports, read_only: true },
  ];
  const all = !viewer;
  const grant = () => ({
    certificate: 'c'.repeat(64), grant_token: 'shot', expires_at_ms: Date.now() + (state === 'expired' ? 1500 : 3 * 3_600_000), host_name: words.host, generation: 7, role: viewer ? 'viewer' : 'controller',
    device_name: words.me, path: 'lan',
    ...(state === 'approving' ? { approval_pending: true, approval_expires_at_ms: Date.now() + 84_000 } : {}),
    permissions: { control: all, clipboard_read: all, clipboard_write: all, clipboard_image: all, files_read: all, files_write: all, playback: all,
      microphone: false, handoff: true, manage_audience: all, restart_workstation: all, end_workstation: all },
    displays: [{ id: 'd1', label: long ? 'Arbeitsplatzbildschirm' : 'Work display', width: 1920, height: 1080, scale_percent: 125, orientation: 0, primary: true }],
    presentations: [{ id: 'apps', kind: 'apps', label: words.apps }, { id: 'code', kind: 'single_app', label: words.code },
      { id: 'desktop', kind: 'desktop', label: words.desktop }],
    active_display_id: 'd1', active_presentation_id: 'apps', audience: watched ? audience : audience.slice(0, 1),
    affected_apps: ['Code.exe', 'WindowsTerminal.exe', 'msedge.exe'], shared_folders: shares,
  });

  const reply = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
  const realFetch = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const path = new URL(typeof input === 'string' ? input : input.url ?? String(input), location.href).pathname;
    if (path === '/work/auth') {
      return state === 'denied'
        ? reply({ code: 'permission-denied', error: long ? 'Dieser Zugangscode wurde bereits verwendet oder ist abgelaufen.' : 'This code was already used or has expired.' }, 403)
        : reply(grant());
    }
    return realFetch(input, init);
  };

  /** The desktop on the PC: a wallpaper, an editor, a browser and a taskbar. */
  function desktop() {
    const canvas = Object.assign(document.createElement('canvas'), { width: 1920, height: 1080 });
    const c = canvas.getContext('2d');
    const wall = c.createLinearGradient(0, 0, 1920, 1080);
    for (const [at, colour] of [[0, '#1b3a5c'], [0.55, '#3c6e8f'], [1, '#d9a679']]) wall.addColorStop(at, colour);
    c.fillStyle = wall;
    c.fillRect(0, 0, 1920, 1080);
    const box = (x, y, w, h, colour, r = 10) => { c.fillStyle = colour; c.beginPath(); c.roundRect(x, y, w, h, r); c.fill(); };
    const text = (line, x, y, colour, font = '20px "Segoe UI", sans-serif') => { c.fillStyle = colour; c.font = font; c.fillText(line, x, y); };
    box(90, 70, 1130, 850, '#1e2128');
    box(90, 70, 1130, 44, '#2a2e37');
    text('render.ts - site - Visual Studio Code', 118, 99, '#c5cad3', '17px "Segoe UI", sans-serif');
    box(90, 114, 240, 806, '#23262e', 0);
    ['src', '  layout', '  render.ts', '  theme.ts', 'tests', 'package.json'].forEach((name, i) => text(name.trimStart(), 116 + (name.length - name.trimStart().length) * 9, 154 + i * 36, i === 2 ? '#ffffff' : '#9aa1ad', '18px "Segoe UI", sans-serif'));
    ['#c792ea', '#82aaff', '#7f8796', '#c3e88d', '#82aaff', '#f78c6c', '#7f8796', '#c792ea', '#82aaff', '#c3e88d', '#82aaff', '#c792ea', '#7f8796', '#f78c6c', '#82aaff', '#c3e88d', '#7f8796', '#82aaff'].forEach((colour, i) => {
      text(String(i + 1), 358, 160 + i * 40, '#5b6270', '17px monospace');
      box(410 + (i % 5 ? 36 * ((i % 3) + (i % 2)) : 0), 147 + i * 40, 150 + ((i * 137) % 260), 13, colour, 6);
      box(600 + (i % 5 ? 36 * ((i % 3) + (i % 2)) : 0) + ((i * 137) % 260), 147 + i * 40, 60 + ((i * 91) % 170), 13, '#aab2c0', 6);
    });
    box(1010, 230, 820, 640, '#ffffff');
    box(1010, 230, 820, 52, '#e9edf2');
    text(words.file, 1040, 263, '#2b313b', '18px "Segoe UI", sans-serif');
    text('Third quarter at a glance', 1064, 356, '#1c222b', '600 36px "Segoe UI", sans-serif');
    [720, 640, 690, 420].forEach((w, i) => box(1064, 392 + i * 30, w, 11, '#ccd3dc', 5));
    [150, 210, 180, 270, 235, 310].forEach((h, i) => box(1074 + i * 118, 838 - h, 78, h, i === 5 ? '#2f7fd3' : '#a9c8ea', 6));
    box(0, 1024, 1920, 56, '#e6ecf3', 0);
    ['#2f7fd3', '#f2b84b', '#3aa675', '#c4524f', '#6b6fd6'].forEach((colour, i) => box(820 + i * 58, 1036, 32, 32, colour, 8));
    text('14:03', 1840, 1059, '#2b313b', '18px "Segoe UI", sans-serif');
    return canvas;
  }

  let control;
  const tell = message => control?.onmessage?.({ data: JSON.stringify(message) });
  const picture = () => {
    const canvas = Object.assign(document.createElement('canvas'), { width: 480, height: 270 });
    canvas.getContext('2d').drawImage(desktop(), 0, 0, 480, 270);
    return canvas.toDataURL('image/png').split(',')[1];
  };
  class FakeChannel extends EventTarget {
    constructor(label) {
      super();
      Object.assign(this, { label, ordered: true, maxRetransmits: null, maxPacketLifeTime: null, readyState: 'open', bufferedAmount: 0 });
    }
    send(data) {
      if (this.label !== 'work-control') return;
      const message = JSON.parse(data);
      if (message.type === 'clipboard_read') later(() => tell({ type: 'clipboard-text', text: 'npm run build\nvite v7.3 building for production…\n✓ 214 modules transformed.' }));
      if (message.type === 'clipboard_read_image') later(() => tell({ type: 'clipboard-image', mime: 'image/png', data: picture() }));
      if (message.type === 'files_list_shares') later(() => tell({ type: 'files-shares', policy_revision: 1, shared_folders: shares }));
      if (message.type === 'files_list') {
        const entry = (name, size) => ({ name, path: name, kind: size ? 'file' : 'directory', size: size ?? 0 });
        later(() => tell({ type: 'files-list', share_id: message.share_id, path: message.path || '', next_cursor: 'more',
          entries: [entry(long ? 'Besprechungsunterlagen' : 'Design'), entry('Invoices'), entry(words.file, 184_320), entry('release-notes.md', 6_210), entry('site-preview.png', 2_340_000)] }));
      }
      if (message.type === 'file_transfer_start') this.name = message.name;
    }
    close() { this.readyState = 'closed'; }
  }
  window.WebSocket = class {
    constructor(_url, protocols) {
      this.protocol = [].concat(protocols)[0] ?? '';
      this.readyState = 1;
      window.__shotSocket = this;
      later(() => this.onopen?.());
      this.say({ type: 'work-challenge', certificate: 'c'.repeat(64), nonce: 'b'.repeat(64) });
    }
    say(message) { later(() => this.onmessage?.({ data: JSON.stringify({ version: 2, ...message }) })); }
    send(raw) {
      const message = JSON.parse(raw);
      if (message.type === 'work-authenticate') {
        this.say({ type: 'work-authenticated', generation: message.generation, visit: 1, approval_pending: state === 'approving', audience: grant().audience });
      }
      if (message.type === 'work-attach' && !['connecting', 'approving'].includes(state)) this.say({ type: 'offer', sdp: 'v=0\r\n' });
      if (message.type === 'work-end-session' && state === 'ended') this.say({ type: 'workstation-ended' });
    }
    close() { this.readyState = 3; this.onclose?.({ reason: '' }); }
  };
  window.RTCPeerConnection = class {
    constructor() { this.connectionState = this.iceConnectionState = 'connected'; window.__shotPeer = this; }
    createDataChannel(label) { return new FakeChannel(label); }
    async setRemoteDescription() {
      const canvas = desktop();
      const media = canvas.captureStream(5);
      setInterval(() => canvas.getContext('2d').fillRect(1919, 1079, 1, 1), 250);
      this.ontrack?.({ track: media.getVideoTracks()[0], streams: [media] });
      control = new FakeChannel('work-control');
      this.ondatachannel?.({ channel: control });
      tell({ type: 'work-ready' });
    }
    async createAnswer() { return { type: 'answer', sdp: 'v=0\r\n' }; }
    async setLocalDescription() {}
    async addIceCandidate() {}
    async getStats() {
      const s = performance.now() / 1000;
      return new Map([
        ['v', { type: 'inbound-rtp', kind: 'video', codecId: 'c', bytesReceived: Math.round(s * 1_150_000), framesDecoded: Math.round(s * 60), frameWidth: 1920, frameHeight: 1080,
          packetsLost: 0, packetsReceived: Math.round(s * 900), framesDropped: 0, totalDecodeTime: s * 0.19, jitter: 0.0012 }],
        ['c', { type: 'codec', id: 'c', mimeType: 'video/H264' }],
        ['p', { type: 'candidate-pair', state: 'succeeded', nominated: true, currentRoundTripTime: 0.004 }],
      ]);
    }
    close() { this.connectionState = this.iceConnectionState = 'closed'; }
  };
  if (state === 'blocked') HTMLMediaElement.prototype.play = async () => { throw new DOMException('blocked', 'NotAllowedError'); };

  // The page's own controls, by what they are called.
  const shown = el => el.getClientRects().length > 0;
  const button = name => [...document.querySelectorAll('button')].find(b => shown(b) && !b.disabled && (b.getAttribute('aria-label') || b.textContent).trim().startsWith(name));
  async function until(find) {
    for (let i = 0; i < 200; i++) {
      const found = find();
      if (found) return found;
      await new Promise(done => later(done, 20));
    }
    throw new Error(`the ${state} screenshot is stuck`);
  }
  const press = async name => (await until(() => button(name))).click();
  /** A control in the bar, or behind More where the bar has no room for it. */
  async function open(name) {
    if (!button(name)) await press('More');
    await press(name);
  }
  async function type(field, value) {
    const input = await until(() => document.querySelector(field));
    input.value = value;
    input.dispatchEvent(new Event('input', { bubbles: true }));
  }
  /** Asks for the whole desktop instead of the shared apps. */
  async function showDesktop() {
    const find = () => [...document.querySelectorAll('select')].find(s => shown(s) && [...s.options].some(o => o.value === 'desktop'));
    if (!find()) await press('More');
    const select = await until(find);
    select.value = 'desktop';
    select.dispatchEvent(new Event('change', { bubbles: true }));
  }
  async function run() {
    await until(() => document.querySelector('form'));
    await new Promise(done => later(done, 60));
    if (state === 'signin') return;
    if (state === 'check') return press('Diagnostics');
    await type('form input', state === 'short-code' ? 'WORK-9988-7766' : 'c4f1'.repeat(16));
    if (state === 'short-code') return;
    if (viewer) (await until(() => document.querySelector('input[type="radio"][value="viewer"]'))).click();
    await new Promise(done => later(done, 40));
    (await until(() => document.querySelector('form button[type="submit"]:not(:disabled)'))).click();
    if (['denied', 'approving', 'connecting'].includes(state)) return;
    await until(() => document.querySelector('video'));
    await new Promise(done => later(done, 120));
    // Nobody moves a pointer here: a shot either keeps the bar or lets it go.
    await until(() => document.querySelector('video').videoWidth > 0 || state === 'blocked');
    if (state === 'bare') return new Promise(done => later(done, 4300));
    const bar = document.querySelector('[role="toolbar"]');
    bar?.dispatchEvent(new PointerEvent('pointerenter'));
    const act = {
      menu: () => press('More'),
      people: () => open('People'),
      diagnostics: async () => { await open('Diagnostics'); await new Promise(done => later(done, 2200)); },
      display: () => open('Display'),
      files: async () => {
        await open('Files');
        await until(() => document.body.textContent.includes('release-notes.md'));
        tell({ type: 'file_offer', transfer_id: 'offer-1', total_bytes: 48_200, files: [{ name: long ? 'Reisekostenabrechnung.pdf' : 'invoice-0412.pdf', size: 48_200 }] });
      },
      'files-none': () => open('Files'),
      'files-upload': async () => {
        await open('Files');
        const input = await until(() => document.querySelector('aside input[type="file"]'));
        const bag = new DataTransfer();
        bag.items.add(new File([new Uint8Array(900_000)], long ? 'Präsentationsentwurf-Überarbeitung.pdf' : 'slides-draft.pdf', { type: 'application/pdf' }));
        input.files = bag.files;
        input.dispatchEvent(new Event('change', { bubbles: true }));
        await new Promise(done => later(done, 500));
        document.querySelector('aside .content')?.scrollTo(0, 9999);
      },
      clipboard: async () => {
        await open('Clipboard');
        await press('Get text');
        await new Promise(done => later(done, 60));
        await press('Get picture');
      },
      restart: () => open('Restart'),
      end: () => open('End'),
      ended: async () => { await open('End'); await until(() => document.querySelector('dialog[open]')); [...document.querySelectorAll('dialog[open] button')].at(-1).click(); },
      unconfirmed: async () => { await open('End'); await until(() => document.querySelector('dialog[open]')); [...document.querySelectorAll('dialog[open] button')].at(-1).click(); later(() => window.__shotSocket.close(), 60); },
      choose: showDesktop,
      share: showDesktop,
      lost: () => { const peer = window.__shotPeer; peer.iceConnectionState = 'disconnected'; peer.oniceconnectionstatechange?.(); },
      notice: () => tell({ type: 'clipboard-text', text: 'x' }),
      disconnected: () => press('Disconnect'),
      revoked: () => window.__shotSocket.say({ type: 'revoked' }),
      expired: () => until(() => !document.querySelector('video')),
    }[state];
    await act?.();
  }
  addEventListener('DOMContentLoaded', () => void run().then(() => { document.documentElement.dataset.shot = 'ready'; }, error => {
    document.documentElement.dataset.shot = String(error.message);
  }));
}

module.exports = { install, address };
