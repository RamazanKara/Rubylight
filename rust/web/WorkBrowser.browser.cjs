// Playwright browser tests for standalone Browser Workstation (/work/) live UX (Wave 19B + 19B-Fix).
// Verifies auth validation & isolation (M8), immediate pre-mount & real native Chromium WebRTC track
// binding (B1), generation-boundary clipboard/upload isolation (B2), production CSP image copy &
// JPEG/WebP->PNG transcode (H3), blur key-release (H4), revocation modal clearing (H6), authoritative
// display/presentation sync (H7/H8), pagination (M4), and 390px/768px toolbar & toast clearance (M7).
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { before, after, test } = require('node:test');
const { startViteServer, warmUp } = require('./browser-warmup.cjs');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

const VALID_AUTH_CODE = 'w'.repeat(64);
// Exact production CSP from rust/host/web/src/web/webrtc_routes.rs:370 (used by work_browser.rs:78).
const PRODUCTION_WORK_CSP =
  "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

let server, browser, base;

before(async () => {
  ({ server, base } = await startViteServer(__dirname));
  browser = await chromium.launch({
    headless: true,
    args: ['--disable-gpu'],
    ...(process.env.CHROMIUM_EXECUTABLE ? { executablePath: process.env.CHROMIUM_EXECUTABLE } : {}),
  });
  await warmUp(browser, base, ['/work/']);
});

after(async () => {
  await browser?.close();
  await server?.close();
});

async function setupWorkMock(page, options = {}) {
  await page.addInitScript((opts) => {
    window.__workMock = {
      wsSent: [],
      controlSentByGen: {},
      inputSent: [],
      controlSent: [],
      audioTracks: [],
      clipboardReads: 0,
      clipboardWrites: [],
      clipboardImageBlobs: [],
      deferClipboardRead: false,
      resolveDeferredClipboardRead: null,
      deferUploadComplete: false,
      pendingUploads: [],
      deliverSignal: null,
      deliverControl: null,
      pc: null,
      ws: null,
      withholdEndAck: Boolean(opts.withholdEndAck),
      sendAudienceOnEnd: Boolean(opts.sendAudienceOnEnd),
      offerPayloads: {},
      currentGen: opts.generation || 7,
      cspViolations: [],
    };

    window.addEventListener('securitypolicyviolation', (ev) => {
      window.__workMock.cspViolations.push({
        blockedURI: ev.blockedURI,
        violatedDirective: ev.violatedDirective,
      });
    });

    // Spy on navigator.clipboard to verify zero silent background reads & direct Blob writes.
    const clip = {
      readText: async () => {
        window.__workMock.clipboardReads += 1;
        if (window.__workMock.deferClipboardRead) {
          return await new Promise((resolve) => {
            window.__workMock.resolveDeferredClipboardRead = resolve;
          });
        }
        return 'Browser clipboard snippet';
      },
      writeText: async (text) => {
        window.__workMock.clipboardWrites.push(text);
      },
      read: async () => {
        window.__workMock.clipboardReads += 1;
        return [];
      },
      write: async (items) => {
        for (const item of items || []) {
          if (item && typeof item.getType === 'function' && item.types?.includes('image/png')) {
            const blob = await item.getType('image/png');
            window.__workMock.clipboardImageBlobs.push({ type: blob.type, size: blob.size });
          }
        }
      },
    };
    try {
      Object.defineProperty(navigator, 'clipboard', { value: clip, configurable: true });
    } catch {
      // Ignore if non-configurable.
    }
    if (typeof window.ClipboardItem === 'undefined') {
      window.ClipboardItem = class MockClipboardItem {
        constructor(items) {
          this._items = items;
          this.types = Object.keys(items);
        }
        async getType(type) {
          return this._items[type];
        }
      };
    }

    async function sha256Hex(bytes) {
      const digest = await crypto.subtle.digest('SHA-256', bytes);
      return Array.from(new Uint8Array(digest))
        .map((b) => b.toString(16).padStart(2, '0'))
        .join('');
    }

    class MockDataChannel extends EventTarget {
      constructor(label, init, gen) {
        super();
        this.label = label;
        this.options = init || {};
        this.ordered = this.options.ordered ?? true;
        this.maxRetransmits = this.options.maxRetransmits ?? null;
        this.maxPacketLifeTime = this.options.maxPacketLifeTime ?? null;
        this.readyState = 'open';
        this.bufferedAmount = 0;
        this.bufferedAmountLowThreshold = 0;
        this.onmessage = null;
        this.onclose = null;
        this.onerror = null;
        this.gen = gen;
        this.uploadBuffers = new Map();
      }
      send(data) {
        if (this.label === 'input') {
          window.__workMock.inputSent.push(JSON.parse(data));
          return;
        }
        if (this.label === 'work-control') {
          const parsed = JSON.parse(data);
          if (parsed.rpc_id !== undefined) this.lastRpcId = parsed.rpc_id;
          window.__workMock.controlSent.push(parsed);
          if (!window.__workMock.controlSentByGen[this.gen]) {
            window.__workMock.controlSentByGen[this.gen] = [];
          }
          window.__workMock.controlSentByGen[this.gen].push(parsed);

          if (parsed.type === 'clipboard_write' || parsed.type === 'clipboard_write_image') {
            setTimeout(() => this.deliver({ type: 'clipboard_written' }), 5);
          } else if (parsed.type === 'clipboard_read') {
            if (window.__workMock.breakRead !== undefined) throw new DOMException(window.__workMock.breakRead, 'OperationError');
            if (window.__workMock.holdRead) return;
            if (window.__workMock.refuseNextRead) {
              window.__workMock.refuseNextRead = false;
              setTimeout(() => this.deliver({ type: 'work_error', message: 'Clipboard quota exceeded' }), 5);
              return;
            }
            setTimeout(() => this.deliver({ type: 'clipboard-text', text: 'Workstation copied text' }), 5);
          } else if (parsed.type === 'clipboard_read_image') {
            const tinyPng = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=';
            setTimeout(() => this.deliver({ type: 'clipboard-image', mime: 'image/png', data: tinyPng }), 5);
          } else if (parsed.type === 'files_list_shares') {
            if (window.__workMock.holdShares) return;
            if (window.__workMock.refuseNextListing) {
              window.__workMock.refuseNextListing = false;
              setTimeout(() => this.deliver({ type: 'work_error', message: 'Folder listing refused' }), 5);
              return;
            }
            setTimeout(
              () =>
                this.deliver({
                  type: 'files-shares',
                  policy_revision: window.__workMock.newRoot ? 2 : 1,
                  shared_folders: [
                    { id: 1, name: window.__workMock.newRoot ? 'Archive' : 'Projects', read_only: false },
                    { id: 2, name: 'Reports', read_only: true },
                  ],
                }),
              5,
            );
          } else if (parsed.type === 'files_list') {
            if (window.__workMock.policyChanged) {
              window.__workMock.policyChanged = false;
              setTimeout(() => this.deliver({ type: 'work_error', message: 'Shared folders changed', last_rpc_id: parsed.rpc_id }), 5);
              return;
            }
            let entries;
            let next_cursor;
            if (parsed.path === 'docs') {
              entries = [{ name: 'spec.txt', path: 'docs/spec.txt', kind: 'file', size: 11 }];
            } else if (parsed.cursor === 'cursor-2') {
              entries = [{ name: 'changelog.md', path: 'changelog.md', kind: 'file', size: 24 }];
            } else {
              entries = [
                { name: 'docs', path: 'docs', kind: 'directory', size: 0 },
                { name: 'readme.txt', path: 'readme.txt', kind: 'file', size: 12 },
                ...Array.from({ length: opts.folderFiles || 0 }, (_, i) => ({ name: `file-${i}.txt`, path: `file-${i}.txt`, kind: 'file', size: 9 })),
              ];
              next_cursor = 'cursor-2';
            }
            setTimeout(
              () =>
                this.deliver({
                  type: 'files-list',
                  share_id: parsed.share_id,
                  path: parsed.path || '',
                  entries,
                  ...(next_cursor ? { next_cursor } : {}),
                }),
              5,
            );
          } else if (parsed.type === 'file_download_request') {
            const tid = parsed.transfer_id;
            if (window.__workMock.holdDownloads) return;
            if (window.__workMock.refuseNextDownload) {
              window.__workMock.refuseNextDownload = false;
              setTimeout(() => this.deliver({ type: 'work_error', transfer_id: tid, message: 'File unavailable' }), 5);
              return;
            }
            const rawText = 'hello work!';
            const bytes = new TextEncoder().encode(rawText);
            const b64 = btoa(rawText);
            void sha256Hex(bytes).then((sha256) => {
              this.deliver({
                type: 'file_download_start',
                transfer_id: tid,
                name: parsed.name || 'file.txt',
                mime: 'text/plain',
                size: bytes.byteLength,
                chunk_size: 16384,
                sha256,
              });
              this.deliver({
                type: 'file_download_chunk',
                transfer_id: tid,
                seq: 0,
                offset: 0,
                byte_length: bytes.byteLength,
                data: b64,
              });
              this.deliver({
                type: 'file_download_end',
                transfer_id: tid,
                total_bytes: bytes.byteLength,
                total_chunks: 1,
                sha256,
              });
            });
          } else if (parsed.type === 'file_offer_accept') {
            const tid = parsed.transfer_id;
            const offerMeta = window.__workMock.offerPayloads[tid] || { name: 'offered.txt', text: 'offered work' };
            const bytes = new TextEncoder().encode(offerMeta.text);
            const b64 = btoa(offerMeta.text);
            void sha256Hex(bytes).then((sha256) => {
              this.deliver({
                type: 'file_download_start',
                transfer_id: tid,
                name: offerMeta.name,
                size: bytes.byteLength,
                chunk_size: 16384,
                sha256,
              });
              this.deliver({
                type: 'file_download_chunk',
                transfer_id: tid,
                seq: 0,
                offset: 0,
                byte_length: bytes.byteLength,
                data: b64,
              });
              this.deliver({
                type: 'file_download_end',
                transfer_id: tid,
                total_bytes: bytes.byteLength,
                total_chunks: 1,
                sha256,
              });
            });
          } else if (parsed.type === 'file_transfer_start') {
            this.uploadBuffers.set(parsed.transfer_id, { size: parsed.size });
          } else if (parsed.type === 'file_transfer_end') {
            const finish = () => {
              if (window.__workMock.refuseNextUpload || window.__workMock.refuseUploads) {
                window.__workMock.refuseNextUpload = false;
                this.deliver({ type: 'work_error', transfer_id: parsed.transfer_id, message: 'Folder full' });
                return;
              }
              this.deliver({
                type: 'file_transfer_complete',
                transfer_id: parsed.transfer_id,
                total_bytes: parsed.total_bytes,
                sha256: parsed.sha256,
              });
            };
            if (window.__workMock.deferUploadComplete) {
              window.__workMock.pendingUploads.push({ transferId: parsed.transfer_id, finish });
            } else {
              setTimeout(finish, 5);
            }
          }
        }
      }
      close() {
        if (this.readyState === 'closed') return;
        this.readyState = 'closed';
        this.onclose?.();
        this.dispatchEvent(new Event('close'));
      }
      deliver(msg) {
        if (this.readyState !== 'open') return;
        this.onmessage?.({ data: JSON.stringify(msg) });
      }
    }

    class MockWebSocket {
      constructor(url, protocols) {
        this.url = url;
        this.protocols = Array.isArray(protocols) ? protocols : [protocols];
        this.protocol = this.protocols[0] || '';
        this.readyState = 1;
        this.gen = window.__workMock.currentGen;
        window.__workMock.ws = this;
        window.__workMock.deliverSignal = (msg) => {
          this.onmessage?.({ data: JSON.stringify({ version: 2, ...msg }) });
        };
        setTimeout(() => {
          this.onopen?.();
          this.onmessage?.({ data: JSON.stringify({ version: 2, type: 'work-challenge', nonce: 'b'.repeat(64), certificate: 'c'.repeat(64) }) });
        }, 5);
      }
      send(raw) {
        const msg = JSON.parse(raw);
        window.__workMock.wsSent.push(msg);
        if (msg.type === 'work-authenticate') {
          if (window.__workMock.drop === true) return this.close();
          if (opts.ended) return this.close(4000, 'visit-ended');
          if (window.__workMock.decline) {
            window.__workMock.deliverSignal({ type: 'approval-declined',
              code: window.__workMock.timeout ? 'approval-expired' : 'approval-declined',
              retry_after_ms: window.__workMock.pause ?? 60_000 });
            return this.close();
          }
          this.gen = msg.generation;
          window.__workMock.currentGen = msg.generation;
          setTimeout(() => {
            this.onmessage?.({
              data: JSON.stringify({
                version: 2,
                type: 'work-authenticated',
                generation: msg.generation,
                visit: 42,
                active_presentation_id: opts.currentPresentationId,
                audience: opts.audience || [],
              }),
            });
          }, 5);
        } else if (msg.type === 'work-attach') {
          setTimeout(() => {
            this.onmessage?.({
              data: JSON.stringify({ version: 2, type: 'offer', sdp: 'v=0\r\ns=mock-work\r\n' }),
            });
          }, 5);
        } else if (msg.type === 'work-switch-presentation') {
          setTimeout(() => {
            this.onmessage?.({
              data: JSON.stringify({
                version: 2,
                type: 'presentation-changed',
                generation: msg.generation,
                presentation_id: msg.presentation_id,
              }),
            });
          }, 5);
        } else if (msg.type === 'work-configure-display') {
          if (window.__workMock.refuseDisplay) {
            setTimeout(() => this.onmessage?.({ data: JSON.stringify({
              version: 2, type: 'work-error', generation: msg.generation, message: 'Scale rejected',
            }) }), 5);
            return;
          }
          setTimeout(() => {
            this.onmessage?.({
              data: JSON.stringify({
                version: 2,
                type: 'display-changed',
                display_id: msg.display_id,
                displays: [
                  {
                    id: msg.display_id,
                    label: 'Primary Work',
                    width: msg.width,
                    height: msg.height,
                    scale_percent: msg.scale_percent,
                    orientation: msg.orientation,
                    primary: true,
                  },
                ],
              }),
            });
          }, 5);
        } else if (msg.type === 'work-end-session') {
          if (window.__workMock.sendAudienceOnEnd) {
            setTimeout(() => {
              this.onmessage?.({ data: JSON.stringify({ version: 2, type: 'audience-updated', audience: [] }) });
            }, 10);
          }
          if (!window.__workMock.withholdEndAck) {
            setTimeout(() => {
              this.onmessage?.({ data: JSON.stringify({ version: 2, type: 'workstation-ended' }) });
            }, 5);
          } else {
            setTimeout(() => {
              this.close();
            }, 60);
          }
        } else if (msg.type === 'work-restart-session') {
          setTimeout(() => {
            this.onmessage?.({ data: JSON.stringify({ version: 2, type: 'workstation-restarting' }) });
          }, 5);
        }
      }
      close(code, reason = '') {
        this.readyState = 3;
        this.onclose?.({ code, reason });
      }
    }

    class MockPeerConnection {
      constructor() {
        this.connectionState = 'connected';
        this.iceConnectionState = 'connected';
        this.channels = [];
        window.__workMock.pc = this;
      }
      createDataChannel(label, init) {
        const ch = new MockDataChannel(label, init, window.__workMock.currentGen);
        this.channels.push(ch);
        return ch;
      }
      async setRemoteDescription() {
        // B1: Deliver BOTH video track AND work-audio track SYNCHRONOUSLY before connect() resolves
        // and BEFORE <video>/<audio> mount (zero artificial 15ms delay!).
        const canvas = document.createElement('canvas');
        canvas.width = 640;
        canvas.height = 360;
        const ctx = canvas.getContext('2d');
        if (ctx) {
          ctx.fillStyle = '#182230';
          ctx.fillRect(0, 0, 640, 360);
          ctx.fillStyle = '#ce1e49';
          ctx.fillRect(24, 24, 240, 32);
        }
        const vStream = canvas.captureStream ? canvas.captureStream(1) : null;
        const vTrack = vStream?.getVideoTracks?.()[0];
        if (vTrack) this.ontrack?.({ track: vTrack, streams: [vStream] });

        try {
          const ac = new AudioContext();
          const dest = ac.createMediaStreamDestination();
          const realAudioTrack = dest.stream.getAudioTracks()[0];
          if (realAudioTrack) {
            window.__workMock.audioTracks.push(realAudioTrack);
            this.ontrack?.({ track: realAudioTrack, streams: [{ id: 'work-audio' }] });
          }
        } catch {
          // AudioContext unavailable.
        }

        // Host opens single ordered work-control datachannel and sends work-ready.
        const hostControl = new MockDataChannel('work-control', { ordered: true }, window.__workMock.currentGen);
        window.__workMock.deliverControl = (msg) => hostControl.deliver(msg);
        window.__workMock.policyNotice = () => ({
          type: 'work-error', message: 'Shared folders changed. Refresh files and restart affected transfers.',
          last_rpc_id: hostControl.lastRpcId,
        });
        this.ondatachannel?.({ channel: hostControl });
        hostControl.deliver({ type: 'work-ready', policy_request_ids: true });
      }
      async createAnswer() {
        return { type: 'answer', sdp: 'v=0\r\ns=mock-answer\r\n' };
      }
      async setLocalDescription() {}
      async addIceCandidate() {}
      async getStats() {
        return new Map();
      }
      close() {
        this.connectionState = 'closed';
        this.iceConnectionState = 'closed';
      }
    }

    window.WebSocket = MockWebSocket;
    window.RTCPeerConnection = MockPeerConnection;
  }, options);

  let authCount = 0;
  await page.route('**/*', async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    assert.equal(url.origin, base, 'must never contact external host');
    if (url.pathname === '/work/auth') {
      assert.equal(req.method(), 'POST');
      assert.match(req.postDataJSON().public_key ?? '', /^04[0-9a-f]{128}$/);
      const generation = (options.generation || 7) + authCount;
      authCount += 1;
      return route.fulfill({
        status: 200,
        json: {
          certificate: 'c'.repeat(64), grant_token: `work-grant-live-${generation}`,
          expires_at_ms: Date.now() + (options.expiresInMs || 600_000),
          host_name: 'Studio PC',
          generation,
          role: 'controller',
          device_name: 'Browser Workstation',
          path: 'lan',
          permissions: {
            control: true,
            clipboard_read: true,
            clipboard_write: true,
            clipboard_image: true,
            files_read: true,
            files_write: true,
            playback: true,
            microphone: false,
            handoff: true,
            manage_audience: true,
            restart_workstation: true,
            end_workstation: true,
          },
          displays: [
            { id: 'd1', label: 'Primary Work', width: 2560, height: 1440, scale_percent: 125, orientation: 0, primary: true },
          ],
          presentations: [
            { id: 'apps', kind: 'apps', label: 'Shared applications' },
            { id: 'app-1', kind: 'single_app', label: 'Visual Studio Code' },
            { id: 'desktop', kind: 'desktop', label: 'Full desktop' },
          ],
          active_display_id: 'd1',
          active_presentation_id: options.initialPresentationId || 'apps',
          audience: options.audience || [],
          affected_apps: ['Code.exe', 'WindowsTerminal.exe'],
          shared_folders: [
            { id: 1, name: 'Projects', read_only: false },
            { id: 2, name: 'Reports', read_only: true },
          ],
        },
      });
    }
    if (options.applyProductionCsp && (url.pathname === '/work/' || url.pathname === '/work/index.html')) {
      const response = await route.fetch();
      const headers = { ...response.headers(), 'content-security-policy': PRODUCTION_WORK_CSP };
      return route.fulfill({ response, headers });
    }
    return route.continue();
  });
}

test('Browser /work/ binds pre-mount video & audio tracks, enforces auth/clipboard/files/display/presentation contracts, and clears dialogs on revoke', async (t) => {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });

  await setupWorkMock(page, {
    audience: [
      { id: 'm1', name: 'Browser Workstation', role: 'controller', path: 'lan' },
      { id: 'm2', name: 'Review iPad', role: 'viewer', path: 'wan', presentation: 'apps' },
    ],
  });

  await page.goto(`${base}/work/`);
  await page.getByRole('heading', { name: 'Open Work' }).waitFor();

  // M8: Short authorization code shows inline validation and keeps submit disabled.
  await page.getByLabel('Code', { exact: true }).fill('WORK-9988-7766');
  await page.getByText('A code has 64 characters. This one has 14.').waitFor();
  assert.equal(await page.getByRole('button', { name: 'Connect', exact: true }).isDisabled(), true);

  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();

  const toolbar = page.getByRole('toolbar', { name: 'Work controls' });
  await toolbar.waitFor();

  // B1: Pre-mount synchronous tracks MUST be bound to BOTH <video>.srcObject AND <audio>.srcObject!
  const mediaBound = await page.evaluate(() => {
    const v = document.querySelector('video');
    const a = document.querySelector('audio');
    return {
      videoBound: Boolean(v && v.srcObject && v.srcObject.getVideoTracks().length > 0),
      audioBound: Boolean(a && a.srcObject && a.srcObject.getAudioTracks().length > 0),
    };
  });
  assert.equal(mediaBound.videoBound, true, '<video>.srcObject must have live video track even when ontrack fired pre-mount');
  assert.equal(mediaBound.audioBound, true, '<audio>.srcObject must have live work-audio track even when ontrack fired pre-mount');

  // Verify zero backdrop-filter blur anywhere on /work/.
  const hasBlur = await page.evaluate(() =>
    [...document.querySelectorAll('*')].some((el) => getComputedStyle(el).backdropFilter !== 'none'),
  );
  assert.equal(hasBlur, false, 'zero stream-time backdrop-filter blur on /work/');

  // H4: Surface starts focused -> the bar says where the keyboard goes, and Release keyboard brings it back.
  await toolbar.getByText('Keyboard on the PC').waitFor();
  await toolbar.getByRole('button', { name: 'Release keyboard' }).click();
  await toolbar.getByText('Keyboard stays here').waitFor();

  const volSlider = toolbar.getByRole('slider', { name: 'Volume' });
  await volSlider.fill('40');
  await toolbar.getByText('40%').waitFor();

  // H8: Switching presentation waits for authoritative presentation-changed; desktop confirmation sends disconnect_viewers: true.
  const presSelect = toolbar.getByLabel('What to show');
  await presSelect.selectOption('app-1');
  await page.waitForFunction(() => document.querySelector('select[aria-label="What to show"]')?.value === 'app-1');
  await presSelect.selectOption('desktop');
  const dialog = page.getByRole('dialog');
  await dialog.getByText('Show the whole desktop?').waitFor();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  assert.equal(await presSelect.inputValue(), 'app-1', 'cancelling reverts select to app-1');

  await presSelect.selectOption('desktop');
  await dialog.getByRole('button', { name: 'Show it without them' }).click();
  await toolbar.getByText('Sharing desktop').waitFor();
  const desktopSwitchMsg = await page.evaluate(() =>
    window.__workMock.wsSent.find((m) => m.type === 'work-switch-presentation' && m.presentation_id === 'desktop'),
  );
  assert.equal(desktopSwitchMsg.disconnect_viewers, true);

  // H7: Single-panel Display settings drawer supports 1% scale increments, auto-swaps orientation dims, and awaits display-changed.
  assert.equal(await toolbar.getByRole('button', { name: /Microphone/ }).count(), 0);
  const displayTool = toolbar.getByRole('button', { name: 'Display' });
  assert.equal(await displayTool.evaluate((el) => document.getElementById(el.getAttribute('aria-describedby'))?.textContent), '2560 × 1440 · 125%');
  await displayTool.click();
  const displayDrawer = page.getByRole('complementary', { name: 'Display' });
  await displayDrawer.waitFor();
  assert.equal(await displayDrawer.getByRole('button', { name: 'Apply' }).count(), 0, 'nothing to apply before a change');
  await displayDrawer.getByRole('radio', { name: '150%' }).check();
  await displayDrawer.getByRole('button', { name: 'Apply' }).click();
  await displayDrawer.waitFor({ state: 'detached' });
  const displayMsg = await page.evaluate(() =>
    window.__workMock.wsSent.find((m) => m.type === 'work-configure-display'),
  );
  assert.equal(displayMsg.scale_percent, 150);

  // Clipboard drawer: zero silent background reads on open; explicit send & fetch text + image.
  await toolbar.getByRole('button', { name: /Clipboard/ }).click();
  const clipDrawer = page.getByRole('complementary', { name: 'Clipboard' });
  await clipDrawer.waitFor();
  assert.equal(await page.evaluate(() => window.__workMock.clipboardReads), 0, 'zero silent clipboard reads');

  await clipDrawer.getByLabel('Text to send').fill('Hello isolated desktop');
  await clipDrawer.getByRole('button', { name: 'Send text' }).click();
  await clipDrawer.getByText(/Sent 22 characters/).waitFor();
  await clipDrawer.getByRole('button', { name: 'Get text' }).click();
  await clipDrawer.getByText('Workstation copied text').waitFor();
  await clipDrawer.getByRole('button', { name: 'Get picture' }).click();
  await clipDrawer.getByAltText('On the private desktop’s clipboard').waitFor();

  // M4 + H1: Files drawer browse, pagination via Load more, subdir download, verified upload, and read-only lock.
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const filesDrawer = page.getByRole('complementary', { name: 'Files' });
  await filesDrawer.waitFor();
  await filesDrawer.getByText('readme.txt').waitFor();
  await filesDrawer.getByRole('button', { name: 'Load more' }).click();
  await filesDrawer.getByText('changelog.md').waitFor();

  await filesDrawer.getByRole('button', { name: /docs/ }).click();
  await filesDrawer.getByText('spec.txt').waitFor();
  await filesDrawer.getByRole('button', { name: 'Download spec.txt' }).click();
  await filesDrawer.getByText(/^Downloaded · /).waitFor();
  await filesDrawer.getByRole('link', { name: 'Save again' }).waitFor();

  await filesDrawer.locator('input[type="file"]').setInputFiles({
    name: 'notes.md',
    mimeType: 'text/markdown',
    buffer: Buffer.from('# Workstation notes'),
  });
  await filesDrawer.getByText('notes.md').waitFor();
  await filesDrawer.getByText(/^Saved on the private desktop · /).waitFor();
  assert.equal(await page.locator('.live-notice').count(), 0, 'the open panel says it, not a notice too');

  const folders = filesDrawer.getByRole('group', { name: 'Choose a folder' });
  await folders.getByRole('button', { name: 'Projects', pressed: true }).waitFor();
  await folders.getByRole('button', { name: /Reports/, pressed: false }).click();
  await folders.getByRole('button', { name: /Reports/, pressed: true }).waitFor();
  await filesDrawer.getByText(/Reports is read-only/i).waitFor();

  // H6: Open End workstation confirmation dialog, then revoke -> dialog & notice MUST clear immediately!
  await toolbar.getByRole('button', { name: 'More' }).click();
  await toolbar.getByRole('button', { name: 'End Work' }).click();
  await dialog.getByText('End Work?').waitFor();
  await dialog.getByText('Open now: Code, WindowsTerminal').waitFor();

  await page.evaluate(() => window.__workMock.deliverSignal({ type: 'revoked', message: 'Access revoked by owner.' }));
  await page.getByRole('heading', { name: 'Access was removed' }).waitFor();
  await page.getByText('Access revoked by owner.').waitFor();
  assert.equal(await page.locator('video').count(), 0);
  assert.equal(await page.getByRole('dialog').count(), 0, 'open End dialog must clear immediately on revocation');
  assert.equal(await page.locator('.live-notice').count(), 0, 'stale notices must clear immediately on revocation');
});

test('B1: Real native Chromium WebRTC loopback binds BOTH <video>.srcObject and <audio>.srcObject', async (t) => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(12000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });

  // Uses Chromium's REAL native RTCPeerConnection (NOT mocked!) paired with a local peer over an in-page bridge WebSocket.
  await page.addInitScript(() => {
    class NativeLoopbackWebSocket {
      constructor(url, protocols) {
        this.url = url;
        this.protocols = Array.isArray(protocols) ? protocols : [protocols];
        this.protocol = this.protocols[0] || '';
        this.readyState = 1;
        this.hostPc = null;
        setTimeout(() => {
          this.onopen?.();
          this.onmessage?.({ data: JSON.stringify({ version: 2, type: 'work-challenge', nonce: 'b'.repeat(64), certificate: 'c'.repeat(64) }) });
        }, 5);
      }
      send(raw) {
        const msg = JSON.parse(raw);
        if (msg.type === 'work-authenticate') {
          setTimeout(() => {
            this.onmessage?.({
              data: JSON.stringify({ version: 2, type: 'work-authenticated', generation: msg.generation, visit: 99, audience: [] }),
            });
          }, 5);
        } else if (msg.type === 'work-attach') {
          void this.createNativeHostOffer();
        } else if (msg.type === 'answer' && this.hostPc) {
          void this.hostPc.setRemoteDescription({ type: 'answer', sdp: msg.sdp });
        } else if (msg.type === 'ice-candidate' && this.hostPc && msg.candidate) {
          void this.hostPc.addIceCandidate(msg.candidate).catch(() => {});
        }
      }
      async createNativeHostOffer() {
        const hostPc = new RTCPeerConnection();
        this.hostPc = hostPc;
        hostPc.onicecandidate = (ev) => {
          if (ev.candidate) {
            this.onmessage?.({ data: JSON.stringify({ version: 2, type: 'ice-candidate', candidate: ev.candidate }) });
          }
        };

        const canvas = document.createElement('canvas');
        canvas.width = 320;
        canvas.height = 180;
        const ctx = canvas.getContext('2d');
        if (ctx) {
          ctx.fillStyle = '#204060';
          ctx.fillRect(0, 0, 320, 180);
        }
        const videoStream = canvas.captureStream(5);
        for (const track of videoStream.getVideoTracks()) {
          hostPc.addTrack(track, videoStream);
        }

        const ac = new AudioContext();
        const osc = ac.createOscillator();
        const dest = ac.createMediaStreamDestination();
        osc.connect(dest);
        osc.start();
        for (const track of dest.stream.getAudioTracks()) {
          hostPc.addTrack(track, dest.stream);
        }

        const dc = hostPc.createDataChannel('work-control', { ordered: true });
        dc.onopen = () => dc.send(JSON.stringify({ type: 'work-ready' }));

        const offer = await hostPc.createOffer();
        await hostPc.setLocalDescription(offer);
        // Rewrite audio msid to exact host `work-audio` identity (`rust/host/webrtc/src/workstation.rs`).
        const lines = offer.sdp.split('\r\n');
        let inAudio = false;
        const rewritten = lines.map((line) => {
          if (line.startsWith('m=')) inAudio = line.startsWith('m=audio ');
          if (inAudio && line.startsWith('a=msid:')) return 'a=msid:work-audio work-audio';
          return line;
        }).join('\r\n');
        this.onmessage?.({ data: JSON.stringify({ version: 2, type: 'offer', sdp: rewritten }) });
      }
      close() {
        this.readyState = 3;
        this.hostPc?.close();
        this.onclose?.({ reason: '' });
      }
    }
    window.WebSocket = NativeLoopbackWebSocket;
  });

  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname === '/work/auth') {
      return route.fulfill({
        status: 200,
        json: {
          certificate: 'c'.repeat(64), grant_token: 'native-webrtc-grant',
          expires_at_ms: Date.now() + 600_000,
          host_name: 'Native WebRTC Host',
          generation: 11,
          role: 'controller',
          device_name: 'Chromium Native',
          path: 'lan',
          permissions: { control: true, playback: true },
          displays: [{ id: 'd1', label: 'Primary', width: 1280, height: 720, primary: true }],
          presentations: [{ id: 'apps', kind: 'apps', label: 'Shared applications' }],
          active_display_id: 'd1',
          active_presentation_id: 'apps',
        },
      });
    }
    return route.continue();
  });

  await page.goto(`${base}/work/`);
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await page.getByRole('toolbar', { name: 'Work controls' }).waitFor();

  await page.waitForFunction(() => {
    const v = document.querySelector('video');
    const a = document.querySelector('audio');
    return Boolean(
      v && v.srcObject && v.srcObject.getVideoTracks().length > 0 &&
      a && a.srcObject && a.srcObject.getAudioTracks().length > 0,
    );
  });
  const state = await page.evaluate(() => {
    const v = document.querySelector('video');
    const a = document.querySelector('audio');
    return {
      videoTracks: v?.srcObject?.getVideoTracks().length ?? 0,
      audioTracks: a?.srcObject?.getAudioTracks().length ?? 0,
    };
  });
  assert.ok(state.videoTracks >= 1, 'native Chromium WebRTC video track must bind to <video>.srcObject');
  assert.ok(state.audioTracks >= 1, 'native Chromium WebRTC work-audio track must bind to <audio>.srcObject');
});

test('B2: Generation 7 -> disconnect -> Generation 8 blocks in-flight clipboard read and multi-file upload from leaking', async (t) => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });

  await setupWorkMock(page, { generation: 7 });
  await page.goto(`${base}/work/`);
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  const toolbar = page.getByRole('toolbar', { name: 'Work controls' });
  await page.locator('[role="toolbar"][data-generation="7"]').waitFor();

  // Defer clipboard readText AND upload completion on Gen 7.
  await page.evaluate(() => {
    window.__workMock.deferClipboardRead = true;
    window.__workMock.deferUploadComplete = true;
  });

  // Start in-flight browser clipboard read on Gen 7.
  await toolbar.getByRole('button', { name: /Clipboard/ }).click();
  const clipDrawer = page.getByRole('complementary', { name: 'Clipboard' });
  await clipDrawer.getByRole('button', { name: 'Send copied text' }).click();
  await page.waitForFunction(() => typeof window.__workMock.resolveDeferredClipboardRead === 'function');

  // Start in-flight multi-file upload on Gen 7 (file1 waits on host complete, file2 queued in loop).
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const filesDrawer = page.getByRole('complementary', { name: 'Files' });
  await filesDrawer.locator('input[type="file"]').setInputFiles([
    { name: 'gen7-secret-1.txt', mimeType: 'text/plain', buffer: Buffer.from('GEN7_SECRET_ONE') },
    { name: 'gen7-secret-2.txt', mimeType: 'text/plain', buffer: Buffer.from('GEN7_SECRET_TWO') },
  ]);
  await page.waitForFunction(() => window.__workMock.pendingUploads.length >= 1);

  // Leave Gen 7 and attach Gen 8 BEFORE Gen 7 promises resolve!
  await toolbar.getByRole('button', { name: 'Leave' }).click();
  await page.getByRole('button', { name: 'Enter a code' }).click();
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await page.locator('[role="toolbar"][data-generation="8"]').waitFor();

  // Now resolve Gen 7's stale clipboard promise and upload completion!
  await page.evaluate(() => {
    window.__workMock.resolveDeferredClipboardRead?.('GEN7_SECRET_CLIPBOARD');
    for (const u of window.__workMock.pendingUploads) u.finish();
  });
  await page.waitForTimeout(80);

  // Assert ZERO Gen 7 bytes, clipboard writes, or file2 uploads leaked into Gen 8!
  const gen8Sent = await page.evaluate(() => window.__workMock.controlSentByGen[8] || []);
  assert.equal(
    gen8Sent.some((m) => m.type === 'clipboard_write' || JSON.stringify(m).includes('GEN7_SECRET')),
    false,
    'zero Gen 7 clipboard bytes or file payloads may leak into Gen 8 control channel',
  );
  assert.equal(
    gen8Sent.some((m) => m.type === 'file_transfer_start' && /gen7-secret/i.test(m.name || '')),
    false,
    'Gen 7 multi-file batch must NEVER upload remaining files into Gen 8',
  );
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const filesText = await page.getByRole('complementary', { name: 'Files' }).innerText();
  assert.equal(/gen7-secret/i.test(filesText), false, 'zero Gen 7 filenames may appear in Gen 8 Files UI');
});

test('H3: Production CSP allows Copy image without fetch(data:) violation and transcodes JPEG to PNG', async (t) => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });

  await setupWorkMock(page, { applyProductionCsp: true });
  await page.goto(`${base}/work/`);
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();

  const toolbar = page.getByRole('toolbar', { name: 'Work controls' });
  await toolbar.getByRole('button', { name: /Clipboard/ }).click();
  const clipDrawer = page.getByRole('complementary', { name: 'Clipboard' });

  // Fetch PNG image from host and click Copy image under real production CSP!
  await clipDrawer.getByRole('button', { name: 'Get picture' }).click();
  await clipDrawer.getByAltText('On the private desktop’s clipboard').waitFor();
  await clipDrawer.getByRole('button', { name: 'Copy picture' }).click();
  await clipDrawer.getByText('Copied to this device.').waitFor();

  const copyResult = await page.evaluate(() => ({
    blobs: window.__workMock.clipboardImageBlobs,
    violations: window.__workMock.cspViolations,
  }));
  assert.equal(copyResult.violations.length, 0, 'Copy image must trigger ZERO CSP violations under production GUEST_POLICY');
  assert.equal(copyResult.blobs.length, 1);
  assert.equal(copyResult.blobs[0].type, 'image/png');
  assert.ok(copyResult.blobs[0].size >= 24);

  // Generate a real JPEG in browser, upload it via image input, and assert wire frame is transcoded to image/png!
  const jpegBase64 = await page.evaluate(async () => {
    const c = document.createElement('canvas');
    c.width = 4;
    c.height = 4;
    const ctx = c.getContext('2d');
    ctx.fillStyle = '#c81942';
    ctx.fillRect(0, 0, 4, 4);
    const blob = await new Promise((r) => c.toBlob(r, 'image/jpeg', 0.9));
    const buf = new Uint8Array(await blob.arrayBuffer());
    let bin = '';
    for (const b of buf) bin += String.fromCharCode(b);
    return btoa(bin);
  });
  await clipDrawer.locator('input[type="file"]').setInputFiles({
    name: 'photo.jpg',
    mimeType: 'image/jpeg',
    buffer: Buffer.from(jpegBase64, 'base64'),
  });
  await clipDrawer.getByText(/^Sent the picture \(/).waitFor();

  const sentImgMsg = await page.evaluate(() =>
    window.__workMock.controlSent.find((m) => m.type === 'clipboard_write_image'),
  );
  assert.ok(sentImgMsg);
  assert.equal(sentImgMsg.mime, 'image/png', 'JPEG upload must transcode to image/png before sending to host');
  const rawPng = Buffer.from(sentImgMsg.data, 'base64');
  assert.deepEqual([...rawPng.subarray(0, 4)], [0x89, 0x50, 0x4e, 0x47], 'transcoded bytes must start with PNG magic');
});

test('H4: Window blur immediately releases all held keys and says the keyboard stays here', async (t) => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });

  await setupWorkMock(page);
  await page.goto(`${base}/work/`);
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  const toolbar = page.getByRole('toolbar', { name: 'Work controls' });
  await toolbar.getByText('Keyboard on the PC').waitFor();

  // Hold KeyA and ShiftLeft on the focused video surface.
  await page.keyboard.down('ShiftLeft');
  await page.keyboard.down('KeyA');
  await page.waitForFunction(() => window.__workMock.inputSent.filter((m) => m.type === 'key' && m.down === true).length >= 2);

  // Trigger window blur: all held keys must release immediately!
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await toolbar.getByText('Keyboard stays here').waitFor();

  const releaseState = await page.evaluate(() => ({
    keyUps: window.__workMock.inputSent.filter((m) => m.type === 'key' && m.down === false),
    releaseControl: window.__workMock.controlSent.some((m) => m.type === 'release-input'),
  }));
  assert.ok(releaseState.keyUps.length >= 2, 'blur must send key-up for every held key');
  assert.equal(releaseState.releaseControl, true, 'blur must send release-input on work-control');
});

test('M7: 768x1024 and 390x844 keep Release input & Leave on-screen without clipping and keep toasts clear of open drawer buttons', async (t) => {
  for (const vp of [
    { name: 'tablet-768', width: 768, height: 1024 },
    { name: 'phone-390', width: 390, height: 844 },
  ]) {
    const page = await browser.newPage({ viewport: { width: vp.width, height: vp.height } });
    page.setDefaultTimeout(10000);
    const errors = [];
    page.on('pageerror', (err) => errors.push(err.message));
    try {
      await setupWorkMock(page, { initialPresentationId: 'desktop' });
      await page.goto(`${base}/work/`);
      await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
      await page.getByRole('button', { name: 'Connect', exact: true }).click();

      const toolbar = page.getByRole('toolbar', { name: 'Work controls' });
      await toolbar.waitFor();
      // H8: Initial attachment directly onto "desktop" must show Sharing desktop immediately!
      await toolbar.getByText('Sharing desktop').waitFor();

      const releaseBtn = toolbar.getByRole('button', { name: 'Release keyboard' });
      const disconnectBtn = toolbar.getByRole('button', { name: 'Leave' });
      const moreBtn = toolbar.getByRole('button', { name: 'More' });
      await releaseBtn.waitFor();
      await disconnectBtn.waitFor();
      await moreBtn.waitFor();

      const geom = await page.evaluate(() => {
        const tb = document.querySelector('[role="toolbar"]');
        const rel = [...tb.querySelectorAll('button')].find((b) => /Release keyboard/i.test(b.textContent || ''));
        const disc = [...tb.querySelectorAll('button')].find((b) => /Leave/i.test(b.textContent || ''));
        return {
          pageOverflow: document.documentElement.scrollWidth > window.innerWidth,
          tbOverflow: tb.scrollWidth > tb.clientWidth + 1,
          relRect: rel.getBoundingClientRect().toJSON(),
          discRect: disc.getBoundingClientRect().toJSON(),
          vw: window.innerWidth,
          vh: window.innerHeight,
        };
      });
      assert.equal(geom.pageOverflow, false, `${vp.name}: zero page horizontal overflow`);
      assert.equal(geom.tbOverflow, false, `${vp.name}: zero toolbar horizontal scroll clipping`);
      assert.ok(geom.relRect.left >= 0 && geom.relRect.right <= geom.vw, `${vp.name}: Release keyboard 100% on-screen`);
      assert.ok(geom.discRect.left >= 0 && geom.discRect.right <= geom.vw, `${vp.name}: Leave 100% on-screen`);

      // Secondary controls are cleanly reachable via More overflow menu.
      await moreBtn.click();
      const moreRegion = page.getByRole('region', { name: 'More controls' });
      await moreRegion.waitFor();
      await moreRegion.getByRole('button', { name: /People/ }).waitFor();
      await moreRegion.getByRole('button', { name: /Diagnostics/ }).waitFor();
      await moreRegion.getByRole('button', { name: /Display/ }).waitFor();
      // Picking what to show closes the menu, so a question about it stands alone.
      await moreRegion.getByLabel('What to show').selectOption('app-1');
      await moreRegion.waitFor({ state: 'detached' });

      // Open Clipboard drawer and trigger BOTH a live notice toast AND Copy image / Save buttons!
      await toolbar.getByRole('button', { name: /Clipboard/ }).click();
      const clipDrawer = page.getByRole('complementary', { name: 'Clipboard' });
      await clipDrawer.waitFor();
      await clipDrawer.getByRole('button', { name: 'Get picture' }).click();
      await clipDrawer.getByRole('button', { name: 'Copy picture' }).waitFor();
      assert.equal(await page.locator('.live-notice').count(), 0, `${vp.name}: the panel shows what came, not a notice too`);
      await releaseBtn.click();
      await page.locator('.live-notice').waitFor();
      await page.waitForTimeout(400);

      const clearance = await page.evaluate(() => {
        const rect = (selector) => document.querySelector(selector)?.getBoundingClientRect().toJSON();
        return { toast: rect('.live-notice'), sheet: rect('.drawer > aside'), bar: rect('[role="toolbar"]') };
      });
      const apart = (a, b) => a.bottom <= b.top + 1 || b.bottom <= a.top + 1 || a.right <= b.left + 1 || b.right <= a.left + 1;
      assert.ok(clearance.toast && clearance.sheet && clearance.bar);
      assert.ok(apart(clearance.toast, clearance.sheet), `${vp.name}: notice and panel must not overlap: ${JSON.stringify(clearance)}`);
      assert.ok(apart(clearance.sheet, clearance.bar), `${vp.name}: panel and bar must not overlap: ${JSON.stringify(clearance)}`);
      assert.ok(apart(clearance.toast, clearance.bar), `${vp.name}: notice and bar must not overlap: ${JSON.stringify(clearance)}`);
      assert.deepEqual(errors, []);
    } finally {
      await page.close();
    }
  }
});

test('Wave 19B-Fix2 H4, M4, M6: ICE disconnect/recovery focus consistency, real file_offer download + unsolicited files_entries rejection, unconfirmed End copy', async (t) => {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });

  await setupWorkMock(page, { withholdEndAck: true, sendAudienceOnEnd: true });
  await page.goto(`${base}/work/`);
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();

  const toolbar = page.getByRole('toolbar', { name: 'Work controls' });
  await toolbar.getByText('Keyboard on the PC').waitFor();

  // H4: Simulate ICE disconnect -> recovery -> press KeyX!
  await page.evaluate(() => {
    window.__workMock.inputSent = [];
    window.__workMock.pc.iceConnectionState = 'disconnected';
    window.__workMock.pc.oniceconnectionstatechange?.();
  });
  await toolbar.getByText('Keyboard stays here').waitFor();
  await page.getByText('Reconnecting…').waitFor();

  await page.evaluate(() => {
    window.__workMock.pc.iceConnectionState = 'connected';
    window.__workMock.pc.connectionState = 'connected';
    window.__workMock.pc.oniceconnectionstatechange?.();
  });
  await page.getByText('You’re connected again.').waitFor();

  // After recovery, toolbar MUST match actual forwarding: the bar says the keyboard stays here -> KeyX MUST send ZERO key events!
  await toolbar.getByText('Keyboard stays here').waitFor();
  await page.keyboard.press('KeyX');
  await page.waitForTimeout(30);
  const sentWhileLocal = await page.evaluate(() =>
    window.__workMock.inputSent.filter((m) => m.type === 'key' && m.code === 'KeyX'),
  );
  assert.equal(sentWhileLocal.length, 0, 'H4: A bar that says the keyboard stays here after ICE recovery must forward zero KeyX events');

  // Clicking the surface recaptures focus: the bar says so and KeyX forwards cleanly.
  await page.locator('.video-surface').click();
  await toolbar.getByText('Keyboard on the PC').waitFor();
  await page.keyboard.press('KeyX');
  await page.waitForFunction(() =>
    window.__workMock.inputSent.some((m) => m.type === 'key' && m.code === 'KeyX' && m.down === true),
  );

  // M4: Open Files drawer, accept a real host-format file_offer, verify end-to-end download,
  // AND inject unsolicited files_entries asserting it does NOT replace the current folder view!
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const filesDrawer = page.getByRole('complementary', { name: 'Files' });
  await filesDrawer.getByText('readme.txt').waitFor();

  await page.evaluate(() => {
    window.__workMock.offerPayloads['offer-live-1'] = { name: 'invoice.txt', text: 'invoice-1234' };
    window.__workMock.deliverControl({
      type: 'file_offer',
      transfer_id: 'offer-live-1',
      total_bytes: 12,
      files: [{ name: 'invoice.txt', size: 12 }],
    });
    // Unsolicited files_entries must be ignored completely!
    window.__workMock.deliverControl({
      type: 'files_entries',
      share_id: 2,
      path: 'injected',
      entries: [{ name: 'spoofed.txt', path: 'injected/spoofed.txt', kind: 'file', size: 99 }],
    });
  });

  await filesDrawer.getByText('invoice.txt').waitFor();
  assert.equal(await filesDrawer.getByText('spoofed.txt').count(), 0, 'unsolicited files_entries must never replace current folder view');
  await filesDrawer.getByText('readme.txt').waitFor();

  await filesDrawer.locator('section', { hasText: 'Offered by the PC' }).getByRole('button', { name: 'Download' }).click();
  await filesDrawer.getByText(/^Downloaded · /).waitFor();
  await filesDrawer.getByRole('link', { name: 'Save again' }).waitFor();

  // M6: End workstation with withheld ack + unrelated audience-updated MUST display unconfirmed copy
  // and NEVER render that the workstation ended or its apps closed!
  await toolbar.getByRole('button', { name: 'More' }).click();
  await toolbar.getByRole('button', { name: 'End Work' }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByText('End Work?').waitFor();
  await dialog.getByRole('button', { name: 'End Work' }).click();

  await page.getByRole('heading', { name: 'Not confirmed yet' }).waitFor();
  await page.waitForTimeout(120);
  const bodyText = await page.locator('main').innerText();
  assert.match(bodyText, /You asked to end Work\. .*the PC has not answered/);
  assert.equal(/The private desktop ended/i.test(bodyText), false, 'M6: must never claim the private desktop ended without explicit host ack');
  assert.equal(/its apps are closed/i.test(bodyText), false, 'M6: must never say its apps are closed without explicit host ack');
});


/** The names of what someone can press in `where` that is not wholly inside the window. */
const outside = (where) => where.evaluate((root) => [...root.querySelectorAll('button, select, input')]
  .filter((el) => el.checkVisibility())
  .filter((el) => {
    const box = el.getBoundingClientRect();
    return box.left < -0.5 || box.top < -0.5 || box.right > innerWidth + 0.5 || box.bottom > innerHeight + 0.5;
  })
  .map((el) => el.getAttribute('aria-label') || el.textContent.trim() || el.tagName));

/** Signs in and waits for the live desktop. */
async function openDesktop(t, viewport, { prepare, ...mock } = {}) {
  const page = await browser.newPage({ viewport });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  await setupWorkMock(page, mock);
  await prepare?.(page);
  await page.goto(`${base}/work/`);
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  const toolbar = page.getByRole('toolbar', { name: 'Work controls' });
  await toolbar.waitFor();
  return { page, toolbar };
}

test('More and Leave stay in the window with the host\u2019s longest names and the last minutes counting', async (t) => {
  for (const width of [1440, 1200, 1199, 1116, 1080, 1025, 1024, 768]) {
    const { page, toolbar } = await openDesktop(t, { width, height: 900 }, {
      initialPresentationId: 'desktop', expiresInMs: 170_000, audience: [{ id: 'v1', name: 'Tablet', role: 'viewer', path: 'lan' }],
    });
    await toolbar.getByText('Sharing desktop').waitFor();
    await toolbar.getByText(/left$/).waitFor();
    assert.deepEqual(await outside(toolbar), [], `${width}: every button is inside the window`);
    await page.close();
  }
});

test('On a phone every panel ends in the window and its content scrolls to the last button', async (t) => {
  for (const viewport of [{ width: 390, height: 844 }, { width: 375, height: 600 }]) {
    const { page, toolbar } = await openDesktop(t, viewport, { folderFiles: 40 });
    for (const name of ['Diagnostics', 'Display', 'Files']) {
      if (name === 'Files') await toolbar.getByRole('button', { name: 'Files' }).click();
      else {
        await toolbar.getByRole('button', { name: 'More' }).click();
        await page.getByRole('region', { name: 'More controls' }).getByRole('button', { name: new RegExp(name) }).click();
      }
      const panel = page.getByRole('complementary', { name });
      await panel.waitFor();
      if (name === 'Files') await panel.getByText('file-39.txt').waitFor();
      await page.waitForTimeout(350);
      const at = `${name} at ${viewport.width}x${viewport.height}`;
      const box = await panel.boundingBox();
      assert.ok(box.y >= 0 && box.y + box.height <= viewport.height + 0.5, `${at}: ${JSON.stringify(box)}`);
      const last = panel.locator('button').last();
      await last.scrollIntoViewIfNeeded();
      const end = await last.boundingBox();
      assert.ok(end.y >= box.y && end.y + end.height <= viewport.height + 0.5, `${at}: the last button is out of reach: ${JSON.stringify(end)}`);
      await page.keyboard.press('Escape');
      await panel.waitFor({ state: 'detached' });
      // It was opened from More, so More has the keyboard again.
      if (name !== 'Files') assert.equal(await page.evaluate(() => document.activeElement.textContent.trim()), 'More', at);
    }
    await page.close();
  }
});

test('The bar says its names, walks with the arrow keys and stays in one row; a panel takes the keyboard and Escape gives it back', async (t) => {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  await setupWorkMock(page);
  await page.goto(`${base}/work/`);
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  const toolbar = page.getByRole('toolbar', { name: 'Work controls' });
  await toolbar.getByText('Keyboard on the PC').waitFor();
  await page.getByText('Ctrl+Alt+Shift+R gives the keyboard back to this page').waitFor();

  for (const width of [1440, 1200, 1199, 1025, 600]) {
    await page.setViewportSize({ width, height: 900 });
    await page.waitForTimeout(60);
    const box = await toolbar.boundingBox();
    assert.ok(box.height <= 56 && box.x >= 0 && box.x + box.width <= width, `${width}: one row inside the window, got ${JSON.stringify(box)}`);
    assert.deepEqual(await outside(toolbar), [], `${width}: every button is inside the window`);
  }
  await page.setViewportSize({ width: 1440, height: 900 });

  // Every button has a name, is big enough for a finger, and shows the name on keyboard focus.
  for (const button of await toolbar.getByRole('button').all()) {
    const box = await button.boundingBox();
    assert.ok((await button.innerText()).trim() && box.width >= 44 && box.height >= 44, await button.innerHTML());
  }
  await toolbar.getByRole('button', { name: 'Clipboard' }).focus();
  await page.keyboard.press('ArrowRight');
  assert.equal(await page.evaluate(() => document.activeElement.textContent.trim()), 'Files');
  await toolbar.locator('.tip', { hasText: 'Files' }).waitFor({ state: 'visible' });

  // Enter opens the panel with the keyboard in it. Escape closes it and returns to its button.
  await page.keyboard.press('Enter');
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.waitFor();
  assert.equal(await files.evaluate((el) => el.contains(document.activeElement)), true);
  await page.keyboard.press('Escape');
  await files.waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => document.activeElement.textContent.trim()), 'Files');

  // The menu closes the same way, and nothing typed meanwhile reached the PC.
  await toolbar.getByRole('button', { name: 'More' }).press('Enter');
  await page.getByRole('region', { name: 'More controls' }).waitFor();
  await page.keyboard.press('Escape');
  await page.getByRole('region', { name: 'More controls' }).waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => document.activeElement.textContent.trim()), 'More');
  assert.equal(await page.evaluate(() => window.__workMock.inputSent.filter((m) => m.type === 'key' && m.down).length), 0);
});

async function assertRecoveryVisible(alert) {
  assert.equal(await alert.getByRole('button').evaluate(el => {
    const r = el.getBoundingClientRect();
    const area = el.closest('.content').getBoundingClientRect();
    return r.top >= Math.max(0, area.top) && r.bottom <= Math.min(innerHeight, area.bottom)
      && r.left >= 0 && r.right <= innerWidth && el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  }), true, 'the recovery button is visible and reachable without scrolling');
}

test('a refused display setting keeps the edit without automatically applying it again', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await page.evaluate(() => { window.__workMock.refuseDisplay = true; });
  await toolbar.getByRole('button', { name: 'Display' }).click();
  const display = page.getByRole('complementary', { name: 'Display' });
  const scale = display.getByRole('radio', { name: '150%' });
  await scale.check();
  await page.setViewportSize({ width: 740, height: 360 });
  await display.locator('.content').evaluate(el => { el.scrollTop = el.scrollHeight; });
  await display.getByRole('button', { name: 'Apply' }).click();
  const alert = display.getByRole('alert');
  await alert.getByText('Work couldn’t change the display.').waitFor();
  await assertRecoveryVisible(alert);
  assert.equal(await alert.getByText('Scale rejected').isVisible(), false);
  await alert.locator('summary').click();
  await alert.getByText('Scale rejected').waitFor();
  await alert.getByRole('button', { name: 'Dismiss' }).click();
  assert.equal(await scale.isChecked(), true);
  assert.equal(await page.evaluate(() => window.__workMock.wsSent.filter(m => m.type === 'work-configure-display').length), 1);
});

test('clipboard refusals preserve the draft and require an explicit recovery action', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 390, height: 844 });
  await toolbar.getByRole('button', { name: /Clipboard/ }).click();
  const clip = page.getByRole('complementary', { name: 'Clipboard' });
  const draft = clip.getByLabel('Text to send');
  await draft.fill('My unsent draft');
  await page.evaluate(() => {
    navigator.clipboard.readText = async () => {
      window.__workMock.clipboardReads++;
      throw new Error('test-clipboard-refusal');
    };
    navigator.clipboard.writeText = async () => { throw new Error('test-copy-refusal'); };
    window.__workMock.refuseNextRead = true;
  });
  const alert = clip.getByRole('alert');
  await clip.getByRole('button', { name: 'Send copied text' }).click();
  await alert.getByText('This browser couldn’t read the clipboard.').waitFor();
  assert.equal(await clip.evaluate(el => el.scrollWidth <= el.clientWidth), true);
  assert.equal(await alert.getByRole('button').count(), 1);
  assert.equal(await alert.getByText('test-clipboard-refusal').isVisible(), false);
  await alert.locator('summary').click();
  await alert.getByText('test-clipboard-refusal').waitFor();
  await alert.getByRole('button', { name: 'Edit text' }).click();
  assert.equal(await draft.evaluate(el => document.activeElement === el), true);
  assert.equal(await draft.inputValue(), 'My unsent draft');
  assert.equal(await page.evaluate(() => window.__workMock.clipboardReads), 1);
  assert.equal(await page.evaluate(() => window.__workMock.controlSent.some(m => m.type === 'clipboard_write')), false);

  await page.setViewportSize({ width: 740, height: 360 });
  await clip.getByRole('button', { name: 'Get text' }).click();
  await alert.getByText('Work couldn’t get the text.').waitFor();
  await assertRecoveryVisible(alert);
  assert.equal(await page.locator('.live-notice').count(), 0);
  assert.equal(await alert.getByRole('button').count(), 1);
  assert.equal(await alert.getByText('Clipboard quota exceeded').isVisible(), false);
  await alert.locator('summary').click();
  await alert.getByText('Clipboard quota exceeded').waitFor();
  const reads = () => page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'clipboard_read').length);
  assert.equal(await reads(), 1);
  await alert.getByRole('button', { name: 'Try again' }).click();
  await clip.getByText('Workstation copied text').waitFor();
  assert.equal(await reads(), 2);
  await clip.getByRole('button', { name: 'Copy text' }).click();
  await alert.getByText('This browser couldn’t copy the text.').waitFor();
  await alert.getByRole('button', { name: 'Select text' }).click();
  assert.equal(await page.evaluate(() => window.getSelection().toString()), 'Workstation copied text');
  assert.equal(await draft.inputValue(), 'My unsent draft');
  assert.equal(await clip.evaluate(el => el.scrollWidth <= el.clientWidth), true);
});

test('a clipboard refusal after reopening the panel reports once and preserves the new draft', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  const open = toolbar.getByRole('button', { name: /Clipboard/ });
  const clip = page.getByRole('complementary', { name: 'Clipboard' });
  await open.click();
  await page.evaluate(() => { window.__workMock.holdRead = true; });
  await clip.getByRole('button', { name: 'Get text' }).click();
  await clip.getByRole('button', { name: 'Close clipboard' }).click();
  await clip.waitFor({ state: 'detached' });
  await open.click();
  await clip.getByLabel('Text to send').fill('Current draft');
  await page.evaluate(() => window.__workMock.deliverControl({ type: 'work_error', message: 'Late refusal' }));
  const alert = page.getByRole('alert');
  await alert.getByText('Work couldn’t get the text.').waitFor();
  assert.equal(await alert.count(), 1);
  assert.equal(await alert.getByText('Late refusal').isVisible(), false);
  await alert.getByRole('button', { name: 'Dismiss' }).click();
  assert.equal(await clip.getByLabel('Text to send').inputValue(), 'Current draft');
  assert.equal(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'clipboard_read').length), 1);
});

test('a failed control send offers no clipboard retry on the lost channel', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Clipboard/ }).click();
  const clip = page.getByRole('complementary', { name: 'Clipboard' });
  await clip.getByRole('button', { name: 'Get text' }).click();
  await clip.getByText('Workstation copied text').waitFor();
  await page.evaluate(() => { window.__workMock.breakRead = 'Queue full'; });
  await clip.getByRole('button', { name: 'Get text' }).click();
  const alert = clip.getByRole('alert');
  await alert.getByText('Reconnect to Work to use the clipboard again.').waitFor();
  assert.equal(await alert.getByRole('button').count(), 1);
  await alert.locator('summary').click();
  await alert.getByText('Queue full').waitFor();
  await clip.getByRole('button', { name: 'Copy text' }).click();
  assert.deepEqual(await page.evaluate(() => window.__workMock.clipboardWrites), ['Workstation copied text']);
  await alert.getByRole('button', { name: 'Close clipboard' }).click();
  await clip.waitFor({ state: 'detached' });
  await page.locator('.video-surface').click();
  assert.equal(await toolbar.getByText('Keyboard on the PC').count(), 0);
  assert.equal(await page.getByText('Connection lost', { exact: true }).isVisible(), true);
  await toolbar.getByRole('button', { name: /Clipboard/ }).click();
  await alert.getByText('Reconnect to Work to use the clipboard again.').waitFor();
  assert.equal(await clip.getByRole('button', { name: /^(Get|Send|Choose)/, disabled: false }).count(), 0);
  assert.equal(await page.evaluate(() => window.__workMock.clipboardReads), 0);
  await page.evaluate(() => { delete window.__workMock.breakRead; });
  await alert.getByRole('button', { name: 'Close clipboard' }).click();
  await page.locator('.live-notice').getByRole('button', { name: 'Reconnect' }).click();
  await page.waitForFunction(() => window.__workMock.wsSent.filter(m => m.type === 'work-authenticate').length === 2);
  await toolbar.getByText('Keyboard on the PC').waitFor();
  await toolbar.getByRole('button', { name: /Clipboard/ }).click();
  assert.equal(await clip.getByRole('button', { name: 'Get text' }).isEnabled(), true);
});

test('a control failure without detail preserves the local draft and picture but releases input', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Clipboard/ }).click();
  const clip = page.getByRole('complementary', { name: 'Clipboard' });
  const draft = clip.getByLabel('Text to send');
  await draft.fill('Still local');
  await clip.getByRole('button', { name: 'Get picture' }).click();
  await clip.getByRole('button', { name: 'Save' }).waitFor();
  await page.evaluate(() => { window.__workMock.breakRead = ''; });
  await clip.getByRole('button', { name: 'Get text' }).click();
  const alert = clip.getByRole('alert');
  await alert.getByText('Reconnect to Work to use the clipboard again.').waitFor();
  assert.equal(await alert.locator('summary').count(), 0);
  assert.equal(await draft.inputValue(), 'Still local');
  assert.equal(await draft.isEditable(), false);
  assert.equal(await clip.getByRole('button', { name: /^(Get|Send|Choose)/, disabled: false }).count(), 0);
  const download = page.waitForEvent('download');
  await clip.getByRole('button', { name: 'Save' }).click();
  assert.equal((await download).suggestedFilename(), 'work-clipboard.png');
  await clip.getByText('Saved as work-clipboard.png.').waitFor();
  await alert.getByRole('button', { name: 'Close clipboard' }).click();
  const surface = page.getByRole('application', { name: 'Work, view only' });
  const sent = await page.evaluate(() => window.__workMock.inputSent.length);
  await surface.click();
  await surface.press('a');
  assert.equal(await page.evaluate(() => window.__workMock.inputSent.length), sent);
  await toolbar.getByRole('button', { name: /Files/ }).click();
  await page.getByRole('alert').getByText('Reconnect to Work to use files again.').waitFor();
  assert.equal(await page.locator('.live-notice').count(), 0);
  assert.equal(await page.evaluate(() => window.__workMock.clipboardReads), 0);
});

test('changing a share during refresh stops the batch until the destination is known again', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  await page.evaluate(() => { window.__workMock.deferUploadComplete = window.__workMock.holdShares = true; });
  const picker = files.locator('input[type="file"]');
  await picker.setInputFiles(['first.txt', 'second.txt'].map(name => ({ name, mimeType: 'text/plain', buffer: Buffer.from('abc') })));
  await page.waitForFunction(() => window.__workMock.pendingUploads.length === 1);
  await files.getByRole('button', { name: 'Look again' }).click();
  await page.waitForFunction(() => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length === 2);
  await page.evaluate(() => {
    window.__workMock.deliverControl(window.__workMock.policyNotice());
  });
  const retry = files.getByRole('alert').getByRole('button', { name: 'Look again' });
  await retry.waitFor();
  assert.equal(await picker.count(), 0);
  assert.equal(await files.getByText(/Projects|put them on the private desktop/).count(), 0);
  assert.equal(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length), 2);
  await page.evaluate(() => {
    window.__workMock.newRoot = true;
    window.__workMock.deferUploadComplete = window.__workMock.holdShares = false;
  });
  await retry.click();
  await files.getByText('Drop files here to put them in Archive.').waitFor();
  await picker.setInputFiles({ name: 'selected-again.txt', mimeType: 'text/plain', buffer: Buffer.from('abc') });
  await files.getByText(/^Saved on the private desktop/).waitFor();
  assert.deepEqual(await page.evaluate(() => window.__workMock.controlSent
    .filter(m => m.type === 'file_transfer_start').map(m => [m.name, m.share_id])), [['first.txt', 1], ['selected-again.txt', 1]]);
});

async function holdFirstUploadRead(page) {
  await page.evaluate(() => {
    const read = File.prototype.arrayBuffer;
    File.prototype.arrayBuffer = function () {
      File.prototype.arrayBuffer = read;
      return new Promise(resolve => { window.__workMock.finishRead = () => resolve(read.call(this)); });
    };
  });
}

test('a share refresh retires the old read before the host can reply about a replacement with the same ID', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('Drop files here to put them in Projects.').waitFor();
  await holdFirstUploadRead(page);
  const picker = files.locator('input[type="file"]');
  await picker.setInputFiles(['reading.txt', 'queued.txt'].map(name => ({ name, mimeType: 'text/plain', buffer: Buffer.from('abc') })));
  await page.waitForFunction(() => !!window.__workMock.finishRead);
  await page.evaluate(() => {
    // The host changes the root before it handles the list request. Delay every reply.
    const mock = window.__workMock;
    mock.newRoot = mock.holdShares = mock.deferUploadComplete = true;
  });
  await files.getByRole('button', { name: 'Look again' }).click();
  await page.waitForFunction(() => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length === 2);
  await page.evaluate(() => window.__workMock.finishRead());
  await page.waitForFunction(() => window.__workMock.pendingUploads.length || document.body.innerText.includes('Cancelled'));
  const starts = () => page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'file_transfer_start').map(m => m.name));
  assert.deepEqual(await starts(), []);
  await page.evaluate(() => {
    const mock = window.__workMock;
    const changed = mock.policyNotice();
    mock.deliverControl(changed);
    mock.deliverControl(changed);
    mock.deliverControl({ type: 'files-shares', policy_revision: 2, shared_folders: [{ id: 1, name: 'Archive', read_only: false }] });
    mock.holdShares = mock.deferUploadComplete = false;
  });
  const retry = files.getByRole('alert').getByRole('button', { name: 'Look again' });
  await retry.waitFor();
  assert.equal(await picker.count(), 0);
  assert.equal(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length), 2);
  await retry.click();
  await files.getByText('Drop files here to put them in Archive.').waitFor();
  await picker.setInputFiles({ name: 'explicit.txt', mimeType: 'text/plain', buffer: Buffer.from('ok') });
  await files.getByText(/^Saved on the private desktop/).waitFor();
  assert.deepEqual(await starts(), ['explicit.txt']);
});

test('looking again leaves an explicit clipboard batch and an already sent share transfer alone', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  const picker = files.locator('input[type="file"]');
  const file = name => ({ name, mimeType: 'text/plain', buffer: Buffer.from('abc') });
  await page.evaluate(() => { window.__workMock.deferUploadComplete = window.__workMock.holdShares = true; });
  await picker.setInputFiles([file('sent.txt'), file('later.txt')]);
  await page.waitForFunction(() => window.__workMock.pendingUploads.length === 1);
  await files.getByRole('button', { name: 'Look again' }).click();
  await page.evaluate(() => {
    const mock = window.__workMock;
    mock.pendingUploads[0].finish();
    mock.deferUploadComplete = false;
  });
  await files.getByText(/^Saved on the private desktop/).waitFor();
  await page.evaluate(() => window.__workMock.deliverControl({ type: 'files-shares', policy_revision: 2, shared_folders: [] }));
  await files.getByText(/Drop files here to put them on the private desktop/).waitFor();
  await holdFirstUploadRead(page);
  await picker.setInputFiles([file('copy.txt'), file('more.txt')]);
  await page.waitForFunction(() => !!window.__workMock.finishRead);
  await files.getByRole('button', { name: 'Look again' }).click();
  await page.evaluate(() => window.__workMock.finishRead());
  await files.getByRole('listitem').filter({ hasText: 'more.txt' }).getByText(/^Saved on the private desktop/).waitFor();
  assert.deepEqual(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'file_transfer_cancel')), []);
  assert.deepEqual(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'file_transfer_start')
    .map(m => [m.name, m.share_id ?? null])), [['sent.txt', 1], ['copy.txt', null], ['more.txt', null]]);
});

test('a policy change retires a drop still being read and never redirects it to the clipboard', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  await holdFirstUploadRead(page);
  await files.locator('.dropzone').evaluate(zone => {
    const mock = window.__workMock;
    mock.holdShares = true;
    const picker = zone.querySelector('input');
    const dataTransfer = new DataTransfer();
    for (const name of ['reading.txt', 'queued.txt']) dataTransfer.items.add(new File(['abc'], name));
    mock.drop = () => zone.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer }));
    mock.pick = () => {
      picker.files = dataTransfer.files;
      picker.dispatchEvent(new Event('change', { bubbles: true }));
    };
    mock.drop();
  });
  await page.waitForFunction(() => !!window.__workMock.finishRead);
  await page.evaluate(() => window.__workMock.deliverControl(window.__workMock.policyNotice()));
  await files.getByText('Checking shared folders…').waitFor();
  assert.equal(await files.locator('input[type="file"], .dropzone').count(), 0);
  await page.evaluate(() => {
    const mock = window.__workMock;
    mock.drop();
    mock.pick();
    mock.deliverControl({ type: 'files-shares', policy_revision: 2, shared_folders: [] });
  });
  await files.getByText(/Drop files here to put them on the private desktop/).waitFor();
  await page.evaluate(() => {
    window.__workMock.pick();
    window.__workMock.finishRead();
  });
  await files.getByText('Cancelled').waitFor();
  await files.locator('input[type="file"]').setInputFiles({ name: 'explicit.txt', mimeType: 'text/plain', buffer: Buffer.from('ok') });
  await files.getByText(/^Saved on the private desktop/).waitFor();
  assert.deepEqual(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'file_transfer_start')
    .map(m => [m.name, 'share_id' in m])), [['explicit.txt', false]]);
});

test('a policy notice crossing a share refresh keeps the one arriving list and its new destination', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  const before = await page.evaluate(() => {
    const mock = window.__workMock;
    mock.holdShares = true;
    return mock.policyNotice();
  });
  await files.getByRole('button', { name: 'Look again' }).click();
  await page.waitForFunction(() => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length === 2);
  await page.evaluate(notice => window.__workMock.deliverControl(notice), before);
  await files.getByText('Checking shared folders…').waitFor();
  await page.evaluate(() => window.__workMock.deliverControl({
    type: 'files_shares', policy_revision: 2, shared_folders: [{ id: 1, name: 'Archive', read_only: false }],
  }));
  await files.getByText('Drop files here to put them in Archive.').waitFor();
  await files.getByText('readme.txt').waitFor();
  assert.equal(await files.getByRole('alert').count(), 0);
  assert.equal(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length), 2);
});

test('a policy notification frees the one queued share refresh when the host discards a clipboard read', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 }, { prepare: p => p.clock.install() });
  await toolbar.getByRole('button', { name: /Clipboard/ }).click();
  await page.evaluate(() => { window.__workMock.holdRead = true; });
  await page.getByRole('button', { name: 'Get text' }).click();
  const open = toolbar.getByRole('button', { name: /Files/ });
  await open.click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('Checking shared folders…').waitFor();
  await open.click();
  await open.click();
  await page.evaluate(() => {
    const mock = window.__workMock;
    mock.newRoot = true;
    mock.deliverControl(mock.policyNotice());
  });
  assert.equal(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length), 1);
  await files.getByText('Drop files here to put them in Archive.').waitFor();
  await files.getByText('readme.txt').waitFor();
  await page.clock.fastForward(16_000);
  assert.equal(await files.getByRole('alert').count(), 0);
  assert.equal(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length), 1);
  assert.equal(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'clipboard_read').length), 1);
  await files.getByRole('button', { name: 'Close files' }).click();
  await page.locator('.video-surface').click();
  await toolbar.getByText('Keyboard on the PC').waitFor();
});

test('Enter on Look again keeps focus in Files so Escape works while the list is pending', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  const open = toolbar.getByRole('button', { name: /Files/ });
  await open.click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  await page.evaluate(() => { window.__workMock.holdShares = true; });
  await files.getByRole('button', { name: 'Look again' }).press('Enter');
  await files.getByText('Checking shared folders…').waitFor();
  assert.equal(await files.evaluate(el => el.contains(document.activeElement)), true);
  await page.keyboard.press('Escape');
  await files.waitFor({ state: 'detached' });
  assert.equal(await open.evaluate(el => el === document.activeElement), true);
});

test('a long upload batch keeps undismissed failures in view', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  await page.evaluate(() => { window.__workMock.refuseNextUpload = true; });
  await files.locator('input[type="file"]').setInputFiles(Array.from({ length: 25 }, (_, i) =>
    ({ name: `file-${i}.txt`, mimeType: 'text/plain', buffer: Buffer.from('abc') })));
  await files.getByRole('listitem').filter({ hasText: 'file-24.txt' }).getByText(/^Saved on the private desktop/).waitFor();
  assert.equal(await files.getByText('"file-0.txt" could not be moved.').isVisible(), true);
  await files.getByRole('button', { name: 'Show all 24' }).click();
  await page.evaluate(() => { window.__workMock.refuseUploads = true; });
  await files.locator('input[type="file"]').setInputFiles(Array.from({ length: 25 }, (_, i) =>
    ({ name: `failed-${i}.txt`, mimeType: 'text/plain', buffer: Buffer.from('abc') })));
  await files.getByText('"failed-24.txt" could not be moved.').waitFor();
  const transfers = files.getByRole('region', { name: 'Transfers' });
  assert.equal(await transfers.getByRole('listitem').count(), 24);
  await transfers.getByText('Earlier transfers that failed: 2').waitFor();
  await transfers.getByRole('button', { name: 'Dismiss earlier failures' }).click();
  assert.equal(await transfers.getByText(/Earlier transfers/).count(), 0);
  assert.equal(await transfers.getByRole('listitem').count(), 24);
});

test('a full transfer history keeps all active files cancellable and bounds simultaneous drops', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  await files.locator('.dropzone').evaluate(zone => {
    window.__workMock.deferUploadComplete = true;
    for (let i = 0; i < 25; ++i) {
      const dataTransfer = new DataTransfer();
      dataTransfer.items.add(new File(['abc'], `drop-${i}.txt`));
      zone.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer }));
    }
  });
  await page.waitForFunction(() => window.__workMock.pendingUploads.length >= 24);
  assert.equal(await files.getByRole('progressbar').count(), 24);
  const picker = files.getByRole('button', { name: 'Choose files…' });
  assert.equal(await picker.isEnabled(), false);
  await files.getByRole('button', { name: 'Cancel' }).first().click();
  assert.equal(await picker.isEnabled(), true);
});

test('a Files timeout keeps reconnect visible over late notices and offers a single recovery action', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 }, { prepare: p => p.clock.install() });
  const open = toolbar.getByRole('button', { name: /Files/ });
  await open.click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  await page.evaluate(() => { window.__workMock.holdShares = true; });
  await files.getByRole('button', { name: 'Look again' }).click();
  await files.getByRole('button', { name: 'Close files' }).click();
  await page.clock.fastForward(16_000);
  const notice = page.locator('.live-notice');
  await notice.getByText('Connection lost', { exact: true }).waitFor();
  await page.evaluate(() => window.__workMock.deliverControl({ type: 'work_error', message: 'Late folder refusal' }));
  await notice.getByRole('button', { name: 'Reconnect' }).waitFor();
  assert.equal(await notice.getByRole('button').count(), 1);
  await open.click();
  await files.getByRole('alert').getByText('Reconnect to Work to use files again.').waitFor();
  assert.equal(await page.getByRole('alert').count(), 1);
  await page.evaluate(() => window.__workMock.deliverControl({ type: 'work-error', message: 'Late folder refusal' }));
  assert.equal(await page.locator('.live-notice').count(), 0);
});

test('Files refreshes once per policy change and stops offering a retry after a timeout', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 }, { prepare: p => p.clock.install() });
  const open = toolbar.getByRole('button', { name: /Files/ });
  await open.click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  const listings = () => page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length);
  const start = await listings();
  await page.evaluate(() => { window.__workMock.policyChanged = true; });
  await files.getByRole('button', { name: /docs/ }).click();
  await page.waitForFunction(n => window.__workMock.controlSent.filter(m => m.type === 'files_list_shares').length > n, start);
  await files.getByText('readme.txt').waitFor();
  assert.equal(await listings(), start + 1);
  assert.equal(await page.locator('.live-notice').count(), 0);

  await page.evaluate(() => { window.__workMock.holdShares = true; });
  await files.getByRole('button', { name: 'Look again' }).click();
  await page.clock.fastForward(16_000);
  const alert = files.getByRole('alert');
  await alert.getByText('Reconnect to Work to use files again.').waitFor();
  assert.equal(await files.getByRole('button', { name: 'Look again' }).count(), 0);
  await alert.getByRole('button', { name: 'Close files' }).click();
  await files.waitFor({ state: 'detached' });
  await open.click();
  await alert.getByRole('button', { name: 'Close files' }).waitFor();
  assert.equal(await listings(), start + 2);
});

test('folder and transfer refusals stay in Files and never repeat a download', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 });
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await files.getByText('readme.txt').waitFor();
  await page.evaluate(() => {
    window.__workMock.refuseNextListing = true;
    window.__workMock.refuseNextDownload = true;
  });
  await files.getByRole('button', { name: 'Look again' }).click();
  const alert = files.getByRole('alert');
  await alert.getByText('Could not load shared folders.').waitFor();
  assert.equal(await files.getByRole('button', { name: 'Look again' }).count(), 1);
  assert.equal(await alert.getByText('Folder listing refused').isVisible(), false);
  assert.equal(await page.locator('.live-notice').count(), 0);
  await alert.getByRole('button', { name: 'Look again' }).click();
  await alert.waitFor({ state: 'detached' });
  await files.getByRole('button', { name: 'Download readme.txt' }).click();
  const row = files.getByRole('listitem').filter({ hasText: 'could not be moved.' });
  await row.waitFor();
  assert.equal(await page.locator('.live-notice').count(), 0);
  assert.equal(await row.getByText('File unavailable').isVisible(), false);
  await row.locator('summary').click();
  await row.getByText('File unavailable').waitFor();
  await row.getByRole('button', { name: 'Dismiss' }).click();
  await row.waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => window.__workMock.controlSent.filter(m => m.type === 'file_download_request').length), 1);
});

test('the oldest of four downloads remains visible after it fails', async (t) => {
  const { page, toolbar } = await openDesktop(t, { width: 1280, height: 800 }, { folderFiles: 4 });
  await toolbar.getByRole('button', { name: /Files/ }).click();
  const files = page.getByRole('complementary', { name: 'Files' });
  await page.evaluate(() => { window.__workMock.holdDownloads = true; });
  for (let i = 0; i < 4; i++) {
    await files.getByRole('button', { name: `Download file-${i}.txt` }).click();
  }
  await page.evaluate(() => {
    const first = window.__workMock.controlSent.find(m => m.type === 'file_download_request');
    window.__workMock.deliverControl({ type: 'work_error', transfer_id: first.transfer_id, message: 'File unavailable' });
  });
  const row = files.getByRole('listitem').filter({ hasText: 'file-0.txt" could not be moved.' });
  await row.getByRole('button', { name: 'Dismiss' }).click();
  assert.equal(await files.getByRole('progressbar').count(), 3);
});

test('A notice leaves by itself and never says what the open panel shows', async (t) => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(10000);
  t.after(() => page.close());
  await setupWorkMock(page);
  await page.goto(`${base}/work/`);
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await page.getByRole('toolbar', { name: 'Work controls' }).waitFor();
  await page.evaluate(() => window.__workMock.deliverControl({ type: 'clipboard-text', text: 'Hello' }));
  const notice = page.locator('.live-notice');
  await notice.getByText('Text from the private desktop is in Clipboard.').waitFor();
  await page.getByRole('button', { name: 'Clipboard, something new' }).waitFor();
  await notice.waitFor({ state: 'detached' });

  // A failure waits for someone: news in between replaces it, time does not.
  await page.evaluate(() => window.__workMock.deliverControl({ type: 'work-error', message: 'The private desktop could not do that.' }));
  const alert = page.getByRole('alert');
  await alert.getByText('Work couldn’t finish the request.').waitFor();
  assert.equal(await alert.getByRole('button').count(), 1);
  assert.equal(await alert.getByText('The private desktop could not do that.').isVisible(), false);
  await alert.locator('summary').click();
  await alert.getByText('The private desktop could not do that.').waitFor();
  await page.waitForTimeout(8600);
  await page.getByRole('alert').getByRole('button', { name: 'Dismiss' }).click();
  await notice.waitFor({ state: 'detached' });
});

async function visitPage(context, options = {}) {
  const page = await context.newPage();
  page.setDefaultTimeout(5000);
  await setupWorkMock(page, options);
  await page.goto(`${base}/work/`);
  return page;
}

async function startVisit(page) {
  await page.getByRole('heading', { name: 'Open Work' }).waitFor();
  await page.getByLabel('Code', { exact: true }).fill(VALID_AUTH_CODE);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await page.getByRole('toolbar', { name: 'Work controls' }).waitFor();
}

async function savedKey(page) {
  return page.evaluate(async () => {
    const db = await new Promise((resolve, reject) => {
      const open = indexedDB.open('rubylight.work');
      open.onsuccess = () => resolve(open.result);
      open.onerror = () => reject(open.error);
    });
    try {
      if (!db.objectStoreNames.contains('visits')) return null;
      const records = await new Promise(resolve => {
        const get = db.transaction('visits').objectStore('visits').getAll();
        get.onsuccess = () => resolve(get.result);
      });
      if (!records.length) return null;
      const [visit] = records;
      const key = visit.privateKey;
      let readable = true;
      try { await crypto.subtle.exportKey('pkcs8', key); } catch { readable = false; }
      return { readable, curve: key.algorithm.namedCurve, token: JSON.stringify(records).includes('work-grant-live') };
    } finally { db.close(); }
  });
}

test('browser return uses the original key on reload and reopening, and End erases it', async (t) => {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  let exchanges = 0;
  context.on('request', request => { if (new URL(request.url()).pathname === '/work/auth') exchanges++; });
  const page = await visitPage(context);
  await startVisit(page);
  assert.deepEqual(await savedKey(page), { readable: false, curve: 'P-256', token: false });
  await page.reload();
  await page.getByRole('toolbar').waitFor();
  await page.close();
  const next = await visitPage(context);
  const toolbar = next.getByRole('toolbar');
  await toolbar.waitFor();
  assert.equal(exchanges, 1);
  assert.match(await next.evaluate(() => window.__workMock.wsSent[0].signature), /^[0-9a-f]{128}$/);
  await toolbar.getByRole('button', { name: 'More' }).click();
  await toolbar.getByRole('button', { name: 'End Work' }).click();
  await next.getByRole('dialog').getByRole('button', { name: 'End Work' }).click();
  await next.getByText('The private desktop ended').waitFor();
  assert.equal(await savedKey(next), null);
  await next.reload();
  await next.getByRole('heading', { name: 'Open Work' }).waitFor();
});

test('browser return cannot cross a private context, cleared storage or a copied database alone', async (t) => {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  const page = await visitPage(context);
  await startVisit(page);
  assert.ok(await savedKey(page));
  const privateWindow = await browser.newContext({ locale: 'en-US' });
  const privatePage = await visitPage(privateWindow);
  await startVisit(privatePage);
  assert.ok(await savedKey(privatePage));
  await privateWindow.close();
  const other = await browser.newContext({ locale: 'en-US' });
  const fresh = await visitPage(other);
  await fresh.getByRole('heading', { name: 'Open Work' }).waitFor();
  assert.equal(await savedKey(fresh), null);
  await other.close();
  // Only the database remains, exactly what a copy to an empty origin would bring.
  await page.evaluate(() => localStorage.clear());
  await page.reload();
  await page.getByRole('heading', { name: 'Open Work' }).waitFor();
  assert.equal(await page.evaluate(() => window.__workMock.wsSent.length), 0);
  await startVisit(page);
  await page.evaluate(() => new Promise(resolve => {
    indexedDB.deleteDatabase('rubylight.work').onsuccess = resolve;
  }));
  await page.reload();
  await page.getByRole('heading', { name: 'Open Work' }).waitFor();
  assert.equal(await page.evaluate(() => window.__workMock.wsSent.length), 0);
});

test('browser return expires even when the network is down', async (t) => {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  const page = await visitPage(context, { expiresInMs: 2000 });
  await startVisit(page);
  assert.ok(await savedKey(page));
  await page.evaluate(() => { window.__workMock.drop = true; window.__workMock.ws.close(); });
  await page.getByRole('heading', { name: 'Your time is up' }).waitFor();
  assert.equal(await savedKey(page), null);
});

test('browser return lets the newer tab win and stops after increasing retry delays', async (t) => {
  const context = await browser.newContext({ locale: 'en-US', viewport: { width: 1280, height: 800 } });
  t.after(() => context.close());
  const first = await visitPage(context);
  const errors = [];
  first.on('pageerror', err => errors.push(err.message));
  await startVisit(first);
  const next = await visitPage(context);
  next.on('pageerror', err => errors.push(err.message));
  await next.getByRole('toolbar').waitFor();
  await first.getByText('Another tab took over the stream.').waitFor();
  await next.clock.install();
  await next.evaluate(() => { window.__workMock.drop = true; window.__workMock.ws.close(); });
  await next.getByText('Reconnecting…', { exact: true }).waitFor();
  const count = () => next.evaluate(() => window.__workMock.wsSent.filter(m => m.type === 'work-authenticate').length);
  let attempts = 1;
  for (const delay of [500, 1500, 3500, 8000, 16000, 32000, 64000]) {
    assert.equal(await count(), attempts);
    await next.clock.fastForward(delay);
    await next.clock.runFor(50);
    attempts++;
    await next.waitForFunction(n => window.__workMock.wsSent.filter(m => m.type === 'work-authenticate').length === n, attempts);
  }
  await next.getByRole('button', { name: 'Reconnect', exact: true }).waitFor();
  await next.clock.fastForward(120000);
  assert.equal(await count(), attempts);
  assert.equal(await first.evaluate(() => window.__workMock.wsSent.filter(m => m.type === 'work-authenticate').length), 1);
  await next.evaluate(() => { window.__workMock.drop = false; });
  await next.getByRole('button', { name: 'Reconnect', exact: true }).click();
  await next.getByRole('toolbar').waitFor();
  await first.getByRole('button', { name: 'Reconnect', exact: true }).click();
  await first.getByRole('toolbar').waitFor();
  await next.getByText('Another tab took over the stream.').waitFor();
  await next.clock.fastForward(120_000);
  assert.equal(await count(), attempts + 1);
  assert.equal(await first.evaluate(() => window.__workMock.wsSent.filter(m => m.type === 'work-authenticate').length), 2);
  assert.deepEqual(errors, []);
});

test('browser return uses the current presentation, recovers online and stops on a No', async (t) => {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  const page = await visitPage(context, { currentPresentationId: 'desktop' });
  await startVisit(page);
  await page.clock.install();
  const count = () => page.evaluate(() => window.__workMock.wsSent.filter(m => m.type === 'work-authenticate').length);
  for (const delay of [5000, 60_000]) {
    await context.setOffline(true);
    await page.getByText('Reconnecting…', { exact: true }).waitFor();
    await page.clock.fastForward(delay);
    await page.evaluate(decline => { window.__workMock.decline = decline; }, delay > 30_000);
    await context.setOffline(false);
    if (delay === 5000) {
      await page.getByRole('toolbar').waitFor();
      assert.equal(await page.evaluate(() => window.__workMock.wsSent.filter(m => m.type === 'work-attach').at(-1).presentation_id), 'desktop');
    }
  }
  await page.getByRole('button', { name: 'Reconnect', exact: true }).waitFor();
  const retry = page.getByRole('button', { name: 'Reconnect', exact: true });
  await page.getByText('Someone at the PC said no.').waitFor();
  assert.ok(await retry.isDisabled());
  const stopped = await count();
  await page.clock.fastForward(59_000);
  assert.ok(await retry.isDisabled());
  await page.clock.fastForward(1500);
  assert.ok(await retry.isEnabled());
  assert.equal(await count(), stopped);
  assert.ok(await savedKey(page));
  await page.evaluate(() => { window.__workMock.decline = false; });
  await page.getByRole('button', { name: 'Reconnect', exact: true }).click();
  await page.getByRole('toolbar').waitFor();
  assert.equal(await count(), stopped + 1);
});

test('browser return forgets a visit revoked while the page was closed', async (t) => {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  const page = await visitPage(context);
  await startVisit(page);
  await page.close();
  const next = await visitPage(context, { ended: true });
  await next.getByRole('heading', { name: 'Access was removed' }).waitFor();
  assert.equal(await savedKey(next), null);
  assert.equal(await next.evaluate(() => localStorage.getItem('rubylight.work.visit')), null);
  await next.reload();
  await next.getByRole('heading', { name: 'Open Work' }).waitFor();
});

test('browser return distinguishes timeout and disables Reconnect only for the remaining pause', async (t) => {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  const page = await visitPage(context);
  await startVisit(page);
  await page.clock.install();
  await page.evaluate(() => {
    Object.assign(window.__workMock, { timeout: true, decline: true, pause: 7000 });
    window.__workMock.ws.close();
  });
  await page.clock.fastForward(500);
  await page.getByText('Nobody answered', { exact: true }).waitFor();
  const retry = page.getByRole('button', { name: 'Reconnect', exact: true });
  assert.ok(await retry.isDisabled());
  await page.clock.fastForward(6000);
  assert.ok(await retry.isDisabled());
  await page.clock.fastForward(1500);
  assert.ok(await retry.isEnabled());
  assert.equal(await page.evaluate(() => window.__workMock.wsSent.filter(m => m.type === 'work-authenticate').length), 2);
});

test('browser return obeys a host replacement even without a storage event', async (t) => {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  const page = await visitPage(context);
  await startVisit(page);
  await page.clock.install();
  await page.evaluate(() => window.__workMock.ws.close(4000, 'work-replaced'));
  await page.getByText('Another tab took over the stream.').waitFor();
  await page.clock.fastForward(120000);
  assert.equal(await page.evaluate(() => window.__workMock.wsSent.filter(m => m.type === 'work-authenticate').length), 1);
  await page.getByRole('button', { name: 'Reconnect', exact: true }).click();
  await page.getByRole('toolbar').waitFor();
});

test('browser return erases an orphaned key and metadata on the next open', async (t) => {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  const page = await visitPage(context);
  await startVisit(page);
  assert.ok(await savedKey(page));
  await page.evaluate(() => localStorage.clear());
  await page.reload();
  await page.getByRole('heading', { name: 'Open Work' }).waitFor();
  assert.equal(await savedKey(page), null);
});

test('browser return waits for deletion before showing the end of the visit', async (t) => {
  const context = await browser.newContext({ locale: 'en-US' });
  t.after(() => context.close());
  const page = await visitPage(context);
  await startVisit(page);
  await page.evaluate(() => {
    const remove = IDBObjectStore.prototype.delete;
    IDBObjectStore.prototype.delete = function (id) {
      const request = remove.call(this, id);
      window.deleting = true;
      const hold = () => { if (!window.finishDelete) this.count().onsuccess = hold; };
      hold();
      return request;
    };
    window.__workMock.ws.close(4000, 'visit-ended');
  });
  await page.waitForFunction(() => window.deleting);
  const ended = page.getByRole('heading', { name: 'Access was removed' });
  assert.equal(await ended.isVisible(), false);
  await page.evaluate(() => { window.finishDelete = true; });
  await ended.waitFor();
  assert.equal(await savedKey(page), null);
});
