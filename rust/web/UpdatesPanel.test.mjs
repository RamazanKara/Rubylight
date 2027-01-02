import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { isPlaying, updateButtonsMode, driverWarningSummary, driverRepairChecks } = await server.ssrLoadModule('/src/components/maintenance/updates.ts');
const { api } = await server.ssrLoadModule('/src/lib/api.ts');

const baseUpdate = {
  update_available: true,
  install_supported: true,
  phase: 'idle',
  busy: false,
};

test('isPlaying reflects either host busy status or active streams/apps', () => {
  assert.equal(isPlaying({ busy: false }, null), false);
  assert.equal(isPlaying({ busy: false }, { streams: 0, app: null, sessions: [] }), false);
  assert.equal(isPlaying({ busy: true }, null), true);
  assert.equal(isPlaying({ busy: false }, { streams: 1, app: null, sessions: [] }), true);
  assert.equal(isPlaying({ busy: false }, { streams: 0, app: 'Hades II', sessions: [] }), true);
});

test('updateButtonsMode picks one clear button layout per state', () => {
  assert.equal(updateButtonsMode(null, null), 'none');
  assert.equal(updateButtonsMode({ ...baseUpdate, update_available: false }, null), 'none');
  assert.equal(updateButtonsMode({ ...baseUpdate, install_supported: false }, null), 'none');
  assert.equal(updateButtonsMode(baseUpdate, null), 'idle');
  assert.equal(updateButtonsMode({ ...baseUpdate, busy: true }, null), 'playing');
  assert.equal(updateButtonsMode(baseUpdate, { streams: 1, app: null, sessions: [] }), 'playing');
  for (const phase of ['waiting', 'downloading', 'ready', 'installing']) {
    assert.equal(updateButtonsMode({ ...baseUpdate, phase }, null), 'queued', phase);
  }
});

test('driverWarningSummary and driverRepairChecks offer in-app Repair with zero release-page detours', () => {
  const displayOnly = { phase: 'installed', version: 'v0.7.0', drivers_failed: { display: true, gamepad: false } };
  const displaySummary = driverWarningSummary(displayOnly);
  assert.match(displaySummary, /v0\.7\.0 is installed, but the virtual display driver is not set up/);
  assert.doesNotMatch(displaySummary, /release page|github|download/i);
  const [displayCheck] = driverRepairChecks(displayOnly);
  assert.deepEqual(displayCheck.fix, { kind: 'driver', driver: 'display', label: 'Repair' });

  const gamepadOnly = { phase: 'installed', version: 'v0.7.0', drivers_failed: { display: false, gamepad: true } };
  const gamepadSummary = driverWarningSummary(gamepadOnly);
  assert.match(gamepadSummary, /virtual gamepad driver is not set up/);
  assert.doesNotMatch(gamepadSummary, /release page|github|download/i);
  const [gamepadCheck] = driverRepairChecks(gamepadOnly);
  assert.deepEqual(gamepadCheck.fix, { kind: 'driver', driver: 'gamepad', label: 'Repair' });

  const both = { phase: 'installed', version: 'v0.7.0', drivers_failed: { display: true, gamepad: true } };
  const bothSummary = driverWarningSummary(both);
  assert.match(bothSummary, /virtual display and gamepad drivers are not set up/);
  assert.deepEqual(driverRepairChecks(both).map((c) => c.fix), [
    { kind: 'driver', driver: 'display', label: 'Repair display driver' },
    { kind: 'driver', driver: 'gamepad', label: 'Repair gamepad driver' },
  ]);

  assert.deepEqual(driverRepairChecks(null), []);
  assert.deepEqual(driverRepairChecks({ phase: 'installed', version: 'v0.7.0', drivers_failed: null }), []);
  assert.deepEqual(driverRepairChecks({ phase: 'failed', version: 'v0.7.0', drivers_failed: { display: true, gamepad: false } }), []);
});

test('api.updates.installNow forwards if_idle only when requested', async () => {
  const realFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init = {}) => {
    const path = String(url);
    if (path === '/api/csrf-token') {
      return new Response(JSON.stringify({ csrf_token: 'tok' }), { status: 200, headers: { 'content-type': 'application/json' } });
    }
    calls.push({ url: path, method: init.method ?? 'GET', body: init.body ? JSON.parse(String(init.body)) : undefined });
    return new Response(JSON.stringify({ status: true, queued: true }), { status: 200, headers: { 'content-type': 'application/json' } });
  };
  try {
    await api.updates.installNow({ ifIdle: true });
    await api.updates.installNow();
  } finally {
    globalThis.fetch = realFetch;
  }
  assert.deepEqual(calls, [
    { url: '/api/updates/install_now', method: 'POST', body: { if_idle: true } },
    { url: '/api/updates/install_now', method: 'POST', body: {} },
  ]);
});

test('UpdatesPanel matches the owner-approved button labels and copy for idle, playing, and driver warnings', () => {
  const source = readFileSync(new URL('./src/components/maintenance/UpdatesPanel.svelte', import.meta.url), 'utf8');
  assert.match(source, /Update now<\/Button>/);
  assert.match(source, /Nobody is playing\. Takes about 15 seconds\./);
  assert.match(source, /Update when nobody plays<\/Button>/);
  assert.match(source, /Update now and end the game<\/Button>/);
  assert.match(source, /ifIdle: true/);
  assert.match(source, /<ReviewFix check=\{repairCheck\} primary/);
  // Never send players to the release page inside the driver warning.
  const driverSection = source.slice(source.indexOf('{#if lastInstall}'), source.indexOf('{/if}', source.indexOf('{#if lastInstall}') + 300));
  assert.doesNotMatch(driverSection, /release page|github/i);
});
