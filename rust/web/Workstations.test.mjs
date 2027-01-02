import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { compile, parse } from 'svelte/compiler';
import ts from 'typescript';
import { installMiniDom } from './test-dom.mjs';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();

const server = await createTestServer();
const { render } = await server.ssrLoadModule('svelte/server');
const { ApiError, api, setCsrfToken } = await server.ssrLoadModule('/src/lib/api.ts');
const workstations = await server.ssrLoadModule('/src/lib/workstations.ts');
const WorkstationsPage = (await server.ssrLoadModule('/src/pages/Workstations.svelte')).default;
const BackgroundGames = (await server.ssrLoadModule('/src/components/workstations/BackgroundGames.svelte')).default;
const ReadinessPanel = (await server.ssrLoadModule('/src/components/workstations/ReadinessPanel.svelte')).default;
const SetupPanel = (await server.ssrLoadModule('/src/components/workstations/SetupPanel.svelte')).default;
const ProfilePanel = (await server.ssrLoadModule('/src/components/workstations/ProfilePanel.svelte')).default;
const DeviceGrantCard = (await server.ssrLoadModule('/src/components/workstations/DeviceGrantCard.svelte')).default;
const ActivityPanel = (await server.ssrLoadModule('/src/components/workstations/ActivityPanel.svelte')).default;
const ActiveSessionPanel = (await server.ssrLoadModule('/src/components/workstations/ActiveSessionPanel.svelte')).default;
const AgentControlPanel = (await server.ssrLoadModule('/src/components/workstations/AgentControlPanel.svelte')).default;
const IdlePolicyPanel = (await server.ssrLoadModule('/src/components/workstations/IdlePolicyPanel.svelte')).default;
const ProcessesPanel = (await server.ssrLoadModule('/src/components/workstations/ProcessesPanel.svelte')).default;
const DisplaysAndPeripheralsPanel = (await server.ssrLoadModule('/src/components/workstations/DisplaysAndPeripheralsPanel.svelte')).default;

const {
  CONTROL_DEPENDENT_KEYS,
  EMPTY_GRANT,
  GRANT_KEYS,
  SENSITIVE_GRANT_KEYS,
  VIEW_ONLY_OPTION_KEYS,
  canToggleGrantField,
  checkStatePill,
  deviceDisplayName,
  diffGrants,
  grantAllowedForDevice,
  hasAnyGrant,
  normalizeGrant,
  requiresGrantConfirmation,
  setGrantField,
  summarizeChecks,
} = workstations;

test('Work presets are exact local grants, with Custom for internet or unattended access', () => {
  const capable = () => true;
  const { presetGrant } = workstations;
  const view = presetGrant('view', capable);
  assert.deepEqual(view, { ...EMPTY_GRANT, view: true, require_approval: true });
  const control = presetGrant('control', capable);
  assert.deepEqual(control, { ...view, control: true });
  const full = presetGrant('full', capable);
  assert.equal(full.wan, false);
  assert.equal(full.require_approval, true);
  assert.equal(requiresGrantConfirmation(diffGrants(control, full)), true);
  assert.equal(grantAllowedForDevice(false, control, full), false);
  for (const key of CONTROL_DEPENDENT_KEYS) assert.equal(full[key], key !== 'whole_desktop');
  assert.equal(full.whole_desktop, false);
  assert.equal(control.whole_desktop, false);
  const extended = setGrantField(control, 'whole_desktop', true);
  assert.equal(extended.whole_desktop, true);
  assert.equal(requiresGrantConfirmation(diffGrants(control, extended)), false);
  assert.equal(requiresGrantConfirmation(diffGrants(control, { ...extended, wan: true })), true);
  assert.equal(requiresGrantConfirmation(diffGrants(control, { ...extended, require_approval: false })), true);
  const waiting = render(DeviceGrantCard, { props: {
    device: { id: '01234567abcdef', name: 'Desk', enabled: true, grant: control },
    draft: extended, open: true, saving: true, duplicate: true,
  } }).body;
  assert.match(waiting, /01234567.*Another device has the same name/s);
  assert.equal(setGrantField(extended, 'control', false).whole_desktop, false);
  const limited = presetGrant('full', key => !['usb', 'microphone', 'require_approval'].includes(key));
  assert.equal(presetGrant('view', () => false, true).require_approval, true);
  assert.equal(limited.usb, false);
  assert.equal(limited.microphone, false);
  assert.equal(requiresGrantConfirmation(diffGrants(EMPTY_GRANT, limited)), true);
  const html = render(DeviceGrantCard, { props: {
    device: { id: 'one', name: 'Desk', enabled: true, grant: control }, draft: control, open: true,
  } }).body;
  assert.equal((html.match(/type="radio"/g) ?? []).length, 4);
  const desktop = { ...full, whole_desktop: true };
  const badge = render(DeviceGrantCard, { props: {
    device: { id: 'one', name: 'Desk', enabled: true, grant: desktop }, draft: desktop, open: false,
  } }).body;
  assert.match(badge, /Full access.*Whole desktop/s);
  assert.match(html, /Control the whole desktop/);
  assert.match(html, /start any program/);
  assert.doesNotMatch(html, /Integrated terminal|Allow over the internet/);
});

test('grant schema includes all 18 required boolean fields', () => {
  assert.deepEqual([...GRANT_KEYS], [
    'view',
    'control',
    'whole_desktop',
    'wan',
    'terminal',
    'clipboard_read',
    'clipboard_write',
    'files_read',
    'files_write',
    'playback',
    'microphone',
    'webcam',
    'printer',
    'usb',
    'tablet',
    'security_key',
    'notifications',
    'require_approval',
  ]);
  assert.equal(Object.keys(EMPTY_GRANT).length, 18);
  for (const key of GRANT_KEYS) {
    assert.equal(EMPTY_GRANT[key], false);
  }
});

test('normalizeGrant enforces view -> control -> optional rights dependencies', () => {
  // Without view, everything must clear.
  const withoutView = normalizeGrant({
    view: false,
    control: true,
    wan: true,
    require_approval: true,
    terminal: true,
    clipboard_read: true,
    playback: true,
  });
  assert.deepEqual(withoutView, EMPTY_GRANT);

  // View-only permits wan and require_approval, but clears control-dependent rights.
  const viewOnly = normalizeGrant({
    view: true,
    control: false,
    wan: true,
    require_approval: true,
    terminal: true,
    clipboard_read: true,
    files_write: true,
    usb: true,
  });
  assert.equal(viewOnly.view, true);
  assert.equal(viewOnly.control, false);
  assert.equal(viewOnly.wan, true);
  assert.equal(viewOnly.require_approval, true);
  for (const key of CONTROL_DEPENDENT_KEYS) {
    assert.equal(viewOnly[key], false, `${key} must be false in view-only mode`);
  }

  // Full control keeps all 16 booleans.
  const full = normalizeGrant(Object.fromEntries(GRANT_KEYS.map((key) => [key, true])));
  for (const key of GRANT_KEYS) {
    assert.equal(full[key], true);
  }
});

test('setGrantField requires explicit prerequisites and cascades revocations', () => {
  // Cannot enable control, wan, require_approval, or terminal without view.
  for (const key of ['control', ...VIEW_ONLY_OPTION_KEYS, ...CONTROL_DEPENDENT_KEYS]) {
    assert.deepEqual(setGrantField(EMPTY_GRANT, key, true), EMPTY_GRANT, `${key} needs prerequisites`);
  }

  // Enable view, then view-only options work while control-dependent rights remain blocked.
  let grant = setGrantField(EMPTY_GRANT, 'view', true);
  grant = setGrantField(grant, 'wan', true);
  grant = setGrantField(grant, 'require_approval', true);
  assert.equal(grant.view, true);
  assert.equal(grant.wan, true);
  assert.equal(grant.require_approval, true);
  assert.equal(setGrantField(grant, 'terminal', true).terminal, false);
  assert.equal(setGrantField(grant, 'playback', true).playback, false);

  // Enable control, then data/peripheral/terminal rights can be granted.
  grant = setGrantField(grant, 'control', true);
  grant = setGrantField(grant, 'terminal', true);
  grant = setGrantField(grant, 'clipboard_read', true);
  grant = setGrantField(grant, 'usb', true);
  assert.equal(grant.control, true);
  assert.equal(grant.terminal, true);
  assert.equal(grant.clipboard_read, true);
  assert.equal(grant.usb, true);

  // Revoking control clears control-dependent rights but keeps view, wan and require_approval.
  const afterControlRevoke = setGrantField(grant, 'control', false);
  assert.equal(afterControlRevoke.view, true);
  assert.equal(afterControlRevoke.wan, true);
  assert.equal(afterControlRevoke.require_approval, true);
  assert.equal(afterControlRevoke.control, false);
  for (const key of CONTROL_DEPENDENT_KEYS) {
    assert.equal(afterControlRevoke[key], false);
  }

  // Revoking view clears everything including wan and require_approval.
  const afterViewRevoke = setGrantField(grant, 'view', false);
  assert.deepEqual(afterViewRevoke, EMPTY_GRANT);
  assert.equal(hasAnyGrant(afterViewRevoke), false);
});

test('disabled devices cannot acquire rights but can revoke existing saved rights', () => {
  for (const key of GRANT_KEYS) {
    assert.equal(canToggleGrantField(false, EMPTY_GRANT, EMPTY_GRANT, key), false);
  }
  assert.equal(grantAllowedForDevice(false, EMPTY_GRANT, { ...EMPTY_GRANT, view: true }), false);

  const saved = normalizeGrant({ view: true, control: true, playback: true });
  // Cannot acquire new rights while disabled.
  assert.equal(canToggleGrantField(false, saved, saved, 'wan'), false);
  assert.equal(canToggleGrantField(false, saved, saved, 'terminal'), false);
  assert.equal(grantAllowedForDevice(false, saved, { ...saved, wan: true }), false);

  // Can revoke existing saved rights while disabled.
  assert.equal(canToggleGrantField(false, saved, saved, 'playback'), true);
  assert.equal(canToggleGrantField(false, saved, saved, 'control'), true);
  assert.equal(canToggleGrantField(false, saved, saved, 'view'), true);
  assert.equal(grantAllowedForDevice(false, saved, EMPTY_GRANT), true);
  assert.equal(grantAllowedForDevice(false, saved, normalizeGrant({ view: true })), true);
});

test('diffGrants and confirmation detection flag newly added sensitive and internet rights', () => {
  const baseControl = normalizeGrant({ view: true, control: true, require_approval: true });
  const basicDiff = diffGrants(EMPTY_GRANT, baseControl);
  assert.deepEqual(basicDiff.added, ['view', 'control']);
  assert.equal(basicDiff.approval, 'required');
  assert.deepEqual(basicDiff.removed, []);
  assert.equal(requiresGrantConfirmation(basicDiff), false);

  // The PC itself confirms whole-desktop control. Other sensitive rights still open the web dialog.
  for (const key of SENSITIVE_GRANT_KEYS) {
    const next = normalizeGrant({ ...baseControl, [key]: true });
    const diff = diffGrants(baseControl, next);
    assert.equal(requiresGrantConfirmation(diff), key !== 'whole_desktop', key);
    assert.ok(diff.sensitiveAdded.includes(key));
  }

  // Keeping an already-saved sensitive right while toggling playback does not re-trigger confirmation.
  const savedWithWan = normalizeGrant({ view: true, control: true, wan: true });
  const withPlayback = normalizeGrant({ view: true, control: true, wan: true, playback: true });
  assert.equal(requiresGrantConfirmation(diffGrants(savedWithWan, withPlayback)), false);

  // Revoking view cascades all removals into diff.removed without requiring sensitive confirmation.
  const revokeAllDiff = diffGrants(savedWithWan, EMPTY_GRANT);
  assert.deepEqual(revokeAllDiff.added, []);
  assert.deepEqual(revokeAllDiff.removed, ['view', 'control', 'wan']);
  assert.equal(requiresGrantConfirmation(revokeAllDiff), false);
});

test('removing approval grants unattended access and needs confirmation unless View is revoked', () => {
  const saved = normalizeGrant({ view: true, require_approval: true });
  const draft = normalizeGrant({ view: true });
  const diff = diffGrants(saved, draft);
  assert.equal(diff.approval, 'unattended');
  assert.deepEqual(diff.removed, []);
  assert.equal(requiresGrantConfirmation(diff), true);
  assert.equal(requiresGrantConfirmation(diffGrants(EMPTY_GRANT, draft)), true);
  assert.equal(requiresGrantConfirmation(diffGrants(saved, EMPTY_GRANT)), false);
  assert.equal(canToggleGrantField(false, saved, saved, 'require_approval'), false);
  assert.equal(grantAllowedForDevice(false, saved, draft), false);
  const { body } = render(DeviceGrantCard, { props: {
    device: { id: 'opaque', enabled: true, name: 'Laptop', grant: saved },
    draft, open: true, ontoggleopen() {}, ondraftchange() {}, onreset() {}, onsave() {},
  } });
  assert.match(body, /Confirmation required/);
  assert.match(body, /connect without approval/);
  assert.doesNotMatch(body, /Revoking/);
});

test('workstations API sends authenticated JSON payloads, accepts access-only POST replies and never replays 409', async (t) => {
  const fetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = fetch; setCsrfToken(''); });
  setCsrfToken('');
  const requests = [];
  const fakeFetch = async (input, init = {}) => {
    const url = String(input);
    const method = init.method ?? 'GET';
    const headers = init.headers ?? {};
    const body = typeof init.body === 'string' ? JSON.parse(init.body) : undefined;
    requests.push({ url, method, credentials: init.credentials, headers, body });

    if (url === '/api/csrf-token') {
      return new Response(JSON.stringify({ csrf_token: 'csrf-1' }), { status: 200 });
    }
    if (url === '/api/workstations' && method === 'GET') {
      return new Response(
        JSON.stringify({
          enabled: false,
          background_mode: 'workstation',
          checks: [
            { id: 'os', state: 'pass', title: 'Windows edition', detail: 'Windows 11 Pro detected.' },
            { id: 'audio', state: 'blocked', title: 'Audio isolation', detail: 'Dedicated virtual route not verified.' },
          ],
          access: {
            revision: 4,
            profile: 'balanced',
            devices: [
              { id: 'a'.repeat(64), name: 'Work Laptop', enabled: true, grant: { ...EMPTY_GRANT } },
            ],
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (url === '/api/workstations' && method === 'POST') {
      if (body.expected_revision === 99) {
        return new Response(JSON.stringify({ error: 'Revision conflict: settings changed elsewhere.' }), {
          status: 409,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (body.op === 'grant') {
        return new Response(
          JSON.stringify({
            revision: 5,
            profile: 'balanced',
            devices: [{ id: body.id, name: 'Work Laptop', enabled: true, grant: body.grant }],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (body.op === 'profile') {
        return new Response(
          JSON.stringify({
            revision: 6,
            profile: body.profile,
            devices: [{ id: 'a'.repeat(64), name: 'Work Laptop', enabled: true, grant: { ...EMPTY_GRANT } }],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (body.op === 'revoke_all') {
        return new Response(
          JSON.stringify({
            revision: 7,
            profile: 'protect_local_gaming',
            devices: [{ id: 'a'.repeat(64), name: 'Work Laptop', enabled: true, grant: { ...EMPTY_GRANT } }],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
    }
    return new Response('unexpected', { status: 500 });
  };

  globalThis.fetch = fakeFetch;
  const client = api.workstations;

  const initial = await client.status();
  assert.equal(initial.enabled, false);
  assert.equal(initial.background_mode, 'workstation');
  assert.equal(initial.checks.length, 2);
  assert.equal(initial.access.revision, 4);
  assert.equal(requests[0].credentials, 'same-origin');

  const granted = await client.saveGrant(4, 'a'.repeat(64), { ...EMPTY_GRANT, view: true, wan: true });
  assert.equal(granted.revision, 5);
  assert.equal(granted.devices[0].grant.view, true);
  assert.equal(granted.devices[0].grant.wan, true);
  const grantReq = requests.find((r) => r.method === 'POST' && r.body?.op === 'grant');
  assert.equal(grantReq.headers['X-CSRF-Token'], 'csrf-1');
  assert.equal(grantReq.headers['Content-Type'], 'application/json');
  assert.equal(grantReq.body.expected_revision, 4);
  assert.equal(Object.keys(grantReq.body.grant).length, 18);

  const profiled = await client.saveProfile(5, 'protect_local_gaming');
  assert.equal(profiled.revision, 6);
  assert.equal(profiled.profile, 'protect_local_gaming');

  const revoked = await client.revokeAll(6);
  assert.equal(revoked.revision, 7);
  assert.deepEqual(revoked.devices[0].grant, EMPTY_GRANT);

  const beforeConflict = requests.length;
  await assert.rejects(
    client.saveProfile(99, 'workstation_priority'),
    (error) => error instanceof ApiError && error.status === 409,
  );
  // Exactly one POST sent; zero auto-replay on 409.
  assert.equal(requests.length, beforeConflict + 1);
});

test('workstations API retries once on stale CSRF 400 and expired session 401', async (t) => {
  const fetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = fetch; setCsrfToken(''); });
  setCsrfToken('');
  let csrfCalls = 0;
  let refreshCalls = 0;
  let postAttempts = 0;

  const fakeFetch = async (input, init = {}) => {
    const url = String(input);
    const headers = init.headers ?? {};
    if (url === '/api/csrf-token') {
      csrfCalls += 1;
      return new Response(JSON.stringify({ csrf_token: `csrf-${csrfCalls}` }), { status: 200 });
    }
    if (url === '/api/auth/refresh') {
      refreshCalls += 1;
      return new Response(JSON.stringify({ csrf_token: 'csrf-refreshed' }), { status: 200 });
    }
    if (url === '/api/workstations' && init.method === 'POST') {
      postAttempts += 1;
      if (postAttempts === 1) {
        return new Response('CSRF token required', { status: 400 });
      }
      if (postAttempts === 2) {
        assert.equal(headers['X-CSRF-Token'], 'csrf-2');
        return new Response(JSON.stringify({ revision: 2, profile: 'balanced', devices: [] }), { status: 200 });
      }
      if (postAttempts === 3) {
        return new Response('Unauthorized', { status: 401 });
      }
      assert.equal(headers['X-CSRF-Token'], 'csrf-refreshed');
      return new Response(JSON.stringify({ revision: 3, profile: 'workstation_priority', devices: [] }), { status: 200 });
    }
    return new Response('unexpected', { status: 500 });
  };

  globalThis.fetch = fakeFetch;
  const client = api.workstations;
  const first = await client.saveProfile(1, 'balanced');
  assert.equal(first.revision, 2);
  assert.equal(csrfCalls, 2);

  const second = await client.saveProfile(2, 'workstation_priority');
  assert.equal(second.revision, 3);
  assert.equal(refreshCalls, 1);
  assert.equal(postAttempts, 4);
});

test('Workstations makes no availability claims or session offers while loading', () => {
  const { body } = render(WorkstationsPage);
  assert.match(body, /<h1[^>]*>Second desktop<\/h1>/);
  assert.match(body, /prepare device access/);
  assert.doesNotMatch(body, /Work streaming is unavailable/);
  assert.doesNotMatch(body, />\s*Start\s*</i);
  assert.doesNotMatch(body, /data-status="streaming"/);
  assert.doesNotMatch(body, /data-status="busy"/);
});

test('Background games explain a blocked launch and show the saved helper choice only when explicit', () => {
  const panel = (mode, enabled = false, background_start = undefined) => {
    const status = workstations.normalizeStatus({
      enabled,
      background_mode: mode,
      background_start,
      access: { revision: 1, profile: 'balanced', devices: [] },
    });
    return render(BackgroundGames, { props: { mode: status.background_mode, start: status.background_start } }).body;
  };
  // Turning Workstation Mode on doesn't change it: background games have a switch of their own.
  for (const blocked of [panel('workstation'), panel('workstation', true)]) {
    assert.match(blocked, /stay closed in this mode until Games in the background is on/);
    assert.match(blocked, /choose Co-op helper and save/);
    assert.match(blocked, /href="[^"]*background_mode"/);
    assert.doesNotMatch(blocked, /You selected Co-op helper/);
  }
  // With the host's answer it gives the host's reason instead.
  const offers = JSON.parse(readFileSync(new URL('../core/session/src/nucleus/offers.json', import.meta.url), 'utf8'));
  for (const { pc, offer } of offers.filter((one) => !one.offer.open && one.mode === 'workstation')) {
    const text = panel('workstation', true, offer);
    assert.ok(text.includes(offer.reason), pc);
    assert.doesNotMatch(text, /stay closed in this mode/, pc);
  }
  const selected = panel('coop_helper');
  assert.match(selected, /You selected Co-op helper/);
  assert.doesNotMatch(selected, /stay closed in this mode|choose Co-op helper and save/);
  assert.match(panel('invalid'), /Choose a valid mode/);
  for (const mode of [undefined, 'auto', 'nucleus', 'unrecognized']) {
    assert.doesNotMatch(panel(mode), /Background game mode|You selected Co-op helper/);
  }
});

test('Background games are off until chosen, survive a save and need isolated sound', () => {
  const { normalizeStatus, cloneProvisioning, serializeProvisioning, provisioningEqual } = workstations;
  const saved = (provisioning) =>
    normalizeStatus({ enabled: true, provisioning, access: { revision: 1, profile: 'balanced', devices: [] } }).provisioning;
  const off = saved({ enabled: true, port: 55421, playback: true });
  assert.equal('background_games' in serializeProvisioning(off), false);
  const on = saved({ enabled: true, port: 55421, playback: true, background_games: true });
  assert.equal(serializeProvisioning(cloneProvisioning(on)).background_games, true);
  assert.equal(provisioningEqual(on, off), false);
  assert.equal('background_games' in serializeProvisioning({ ...on, playback: false }), false);
  assert.equal(saved({ enabled: true, port: 55421, background_games: 'yes' }).background_games, undefined);
});

test('Work has a resolution and a frame rate, 1080p60 until somebody chooses', () => {
  const { normalizeStatus, cloneProvisioning, serializeProvisioning, provisioningEqual, workPicture } = workstations;
  const saved = (picture) =>
    normalizeStatus({
      enabled: true,
      provisioning: { enabled: true, port: 55421, ...(picture && { picture }) },
      access: { revision: 1, profile: 'balanced', devices: [] },
    }).provisioning;
  const usual = saved();
  assert.deepEqual(workPicture(usual), { height: 1080, fps: 60 });
  assert.equal('picture' in serializeProvisioning(usual), false);
  const large = saved({ height: 2160, fps: 120 });
  assert.deepEqual(serializeProvisioning(cloneProvisioning(large)).picture, { height: 2160, fps: 120 });
  assert.equal(provisioningEqual(large, usual), false);
  assert.equal(provisioningEqual(saved({ height: 1080, fps: 60 }), usual), true);
  assert.equal(saved({ height: 1080, fps: 144 }).picture, undefined);
  assert.equal(saved({ fps: 60 }).picture, undefined);
  // The size of the device's screen.
  assert.deepEqual(serializeProvisioning(saved({ height: 0, fps: 60 })).picture, { height: 0, fps: 60 });
});

test('Background games show the PC owner who plays in the separate Windows session, and let them end it', () => {
  const panel = (raw) => {
    const status = workstations.normalizeStatus({
      enabled: true,
      background_mode: 'workstation',
      access: { revision: 1, profile: 'balanced', devices: [] },
      ...raw,
    });
    return render(BackgroundGames, {
      props: {
        mode: status.background_mode,
        isolated: status.background_isolated,
        game: status.background_game,
        onstop: () => {},
      },
    }).body;
  };
  const ready = panel({ background_isolated: true });
  assert.match(ready, /in a Windows session of its own/);
  assert.doesNotMatch(ready, /stay closed in this mode|End game|Quit game/);
  const playing = panel({
    background_isolated: true,
    background_game: { step: 'playing', device: 'Tablet', app: 'Duck' },
  });
  assert.match(playing, /Tablet/);
  assert.match(playing, /Duck/);
  assert.match(playing, /Quit game/);
  const closing = panel({ background_isolated: true, background_game: { step: 'closing', device: 'Tablet', app: null } });
  assert.match(closing, /still closing/);
  assert.doesNotMatch(closing, /null|sign out/);
  const stuck = panel({ background_isolated: true, background_game: { step: 'closing', app: null, stuck: true } });
  assert.match(stuck, /sign out of Windows/);
  // A host that offers no such session can't claim one, whatever else it sends.
  assert.match(panel({ background_isolated: 'yes', background_game: { step: 'dancing' } }), /stay closed in this mode/);
});

test('ReadinessPanel renders host guidance, non-pulsing pills and hides raw check ids', () => {
  const checks = [
    { id: 'internal-check-id-999', state: 'pass', title: 'Windows edition', detail: 'Windows 11 Pro detected.' },
    { id: 'internal-audio-route-888', state: 'blocked', title: 'Audio isolation', detail: 'Dedicated virtual route not verified.' },
    { id: 'internal-input-777', state: 'pending', title: 'Input boundary', detail: 'Awaiting isolated proof run.' },
    { id: 'internal-lock-666', state: 'unknown', title: 'Lock policy', detail: 'Status could not be determined.' },
  ];
  assert.deepEqual(summarizeChecks(checks), { total: 4, pass: 1, blocked: 1, pending: 1, unknown: 1 });
  for (const check of checks) {
    const pill = checkStatePill(check.state);
    assert.notEqual(pill, 'streaming');
    assert.notEqual(pill, 'busy');
  }

  const { body } = render(ReadinessPanel, { props: { checks } });
  assert.match(body, /Windows edition/);
  assert.match(body, /Set up the second desktop/);
  assert.doesNotMatch(body, /This build can.t stream a separate Windows desktop/i);
  assert.doesNotMatch(body, /workstation-windows\.json/i);
  const [lead, more] = body.split('<details');
  assert.match(lead, /Audio isolation/);
  assert.match(lead, /Dedicated virtual route not verified\./);
  assert.match(lead, /Blocked/);
  assert.doesNotMatch(lead, /Windows edition|Input boundary|Lock policy/);
  assert.match(more, /Other PC checks/);
  assert.match(more, /1 unknown · 1 not confirmed yet · 1 passed/);
  assert.doesNotMatch(more, /Audio isolation|1 blocked/);
  assert.doesNotMatch(body, /<details[^>]* open/);
  assert.match(body, /Dedicated virtual route not verified\./);
  assert.match(body, /Passed/);
  assert.match(body, /Blocked/);
  assert.match(body, /Not confirmed yet/);
  assert.match(body, /Unknown/);
  assert.doesNotMatch(body, /internal-check-id-999/);
  assert.doesNotMatch(body, /internal-audio-route-888/);
  assert.doesNotMatch(body, /data-status="streaming"/);
  assert.doesNotMatch(body, /data-status="busy"/);
});

test('Work shows the first applicable remedy once, ahead of the optional checks', () => {
  const report = (checks, options) => render(ReadinessPanel, { props: { checks, ...options } }).body;
  const audio = { id: 'audio', state: 'blocked', title: 'Audio', detail: 'Windows is switching devices.' };
  const encoder = { id: 'encoder', state: 'blocked', title: 'Encoding', detail: 'Check the GPU driver.' };
  const signIn = { id: 'console', state: 'blocked', title: 'Local sign-in', detail: 'Sign in at the PC.' };
  const [lead, more] = report([audio, encoder, signIn]).split('<details');
  assert.match(lead, /Sign in at the PC\./);
  assert.doesNotMatch(lead, /setting=encoder|GPU driver/);
  assert.match(more, /2 blocked/);
  assert.match(more, /setting=encoder/);
  assert.doesNotMatch(more, /Sign in at the PC\./);
  const [encoding, rest] = report([audio, encoder], { enabled: true }).split('<details');
  assert.match(encoding, /Review this PC’s checks/);
  assert.match(encoding, /Check the GPU driver\./);
  assert.match(encoding, /setting=encoder/);
  assert.doesNotMatch(rest, /setting=encoder|GPU driver/);
  const [stale] = report([audio, encoder], { enabled: true, stale: true }).split('<details');
  assert.doesNotMatch(stale, /setting=encoder|GPU driver|Review Work access/);
  const unknown = { ...encoder, state: 'unknown', detail: 'Check again after startup.' };
  const pending = { ...audio, state: 'pending', detail: 'Routing needs verification.' };
  assert.match(report([pending, unknown]).split('<details')[0], /Check again after startup\./);
  const only = report([pending], { enabled: true });
  assert.match(only, /Not confirmed yet/);
  assert.match(only, /Routing needs verification\./);
  assert.doesNotMatch(only, /Review Work access|<details/);
});

test('everything in the way of Work stands on the page at once, and what it opens without stands apart', async (t) => {
  const press = (id, more) => ({ id, label: 'x', summary: 'y', automated: true, ...more });
  const sent = [
    { id: 'child_sessions_off', blocks: true, solver: 'rubylight', detail: 'No second session yet.',
      action: { label: 'Allow a second session', repair: press('enable_child_sessions') } },
    { id: 'encoder', blocks: true, solver: 'person', detail: 'No encoder.', action: { label: 'Open the encoder settings', open: 'encoder' } },
    { id: 'console_sign_in', blocks: true, solver: 'person', detail: 'Nobody is there.', action: { label: 'Sign in at the PC.' } },
    { id: 'sound', blocks: false, solver: 'button', detail: 'No sound.',
      action: { label: 'Use the PC’s speakers again', repair: press('restore_pc_speakers', { speakers: 'Desk speakers' }) } },
    { id: 'folders', blocks: false, solver: 'person', detail: 'Plans is gone.', action: { label: 'Review the setup', open: 'setup' } },
    { id: 'from_a_newer_host', blocks: true, detail: 'Something new.', action: { label: 'Do this.', open: 'elsewhere' } },
    { id: 'broken' }, null,
  ];
  const access = { revision: 1, profile: 'balanced', devices: [] };
  const { obstacles } = workstations.normalizeStatus({ access, obstacles: sent });
  assert.deepEqual(obstacles.map((one) => one.id), ['child_sessions_off', 'encoder', 'console_sign_in', 'sound', 'folders', 'from_a_newer_host']);
  assert.equal(obstacles[5].action.open, undefined);
  assert.equal(workstations.normalizeStatus({ access }).obstacles, undefined, 'an earlier host sends no list');

  const checks = [{ id: 'audio', state: 'blocked', title: 'Audio', detail: 'The check’s own words.' }];
  const panel = (props) => render(ReadinessPanel, {
    props: { checks, obstacles, setupState: 'blocked', setupMessage: 'The first reason.', onrepair() {}, onsetup() {}, ...props },
  }).body;
  const [lead] = panel().split('<details');
  const places = ['In the way on this PC', 'No second session yet', 'No encoder', 'Nobody is there', 'Something new',
    'The second desktop opens without these', 'No sound', 'Plans is gone'].map((text) => lead.indexOf(text));
  assert.ok(places.every((at, i) => at > (places[i - 1] ?? -1)), String(places));
  assert.match(lead, /Go through this list from top to bottom\./);
  assert.doesNotMatch(lead, /The first reason|The check’s own words/);
  assert.match(lead, /setting=encoder/);
  assert.equal(lead.match(/<button/g).length, 3, 'two repairs and the way into the setup');

  // An extra alone never makes Work look broken.
  const extras = panel({ obstacles: obstacles.filter((one) => !one.blocks), setupState: 'ready', enabled: true });
  assert.match(extras, /Second desktop is ready/);
  assert.doesNotMatch(extras, /In the way on this PC/);
  assert.doesNotMatch(panel({ stale: true }), /In the way on this PC|<button/);
  // Windows changed since the check passed.
  const changed = panel({ obstacles: obstacles.slice(0, 1), setupState: 'ready', enabled: true, setupMessage: 'The second desktop is ready.' });
  assert.match(changed, /One thing is in the way\./);
  assert.doesNotMatch(changed, /Second desktop is ready/);
  assert.match(panel({ obstacles: undefined }), /The first reason/);

  // A new look asks for no yes, so its press opens no dialog that could stay open.
  const { readFileSync } = await import('node:fs');
  const page = readFileSync(new URL('./src/pages/Workstations.svelte', import.meta.url), 'utf8');
  assert.match(page, /\['revalidate_policy', 'change_windows', 'ask_for_password'\]\.includes\(action\.id\)\) void confirmRepair\(action\);\s*else pendingRepair = action;/);

  // A yes names the speakers, so the host gets that name back.
  const fetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = fetch; setCsrfToken(''); });
  setCsrfToken('csrf');
  let body;
  globalThis.fetch = async (url, init) => {
    body = JSON.parse(init.body);
    return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { 'Content-Type': 'application/json' } });
  };
  await api.workstations.runRepair(obstacles[3].action.repair).catch(() => {}); // Only the question counts here.
  assert.deepEqual(body, { action: 'repair', repair_id: 'restore_pc_speakers', speakers: 'Desk speakers' });
});

test('one press changes what the list names in Windows, and turning Work off says what comes back', async (t) => {
  const change = (changes) => ({ id: 'change_windows', label: 'Change it', summary: 'All of it comes back.', automated: true, changes });
  const sent = {
    access: { revision: 1, profile: 'balanced', devices: [] },
    obstacles: [
      { id: 'child_sessions_off', blocks: true, detail: 'No second session yet.', action: { label: 'Rubylight allows it.', repair: change(['child_sessions']) } },
      { id: 'clipboard', blocks: true, detail: 'There is a history.', action: { label: 'Rubylight switches it off.', repair: change(['clipboard_history']) } },
      { id: 'encoder', blocks: true, detail: 'No encoder.', action: { label: 'Look for it', repair: { id: 'revalidate_policy', label: 'x', summary: '' } } },
    ],
    one_press: change(['child_sessions', 'clipboard_history', 'from_a_newer_host']),
    changed_in_windows: ['remote_desktop', 'clipboard_sync'],
  };
  const status = workstations.normalizeStatus(sent);
  const panel = (props) => render(ReadinessPanel, {
    props: { checks: [], obstacles: status.obstacles, onePress: status.one_press, setupState: 'blocked', onrepair() {}, ...props },
  }).body;
  const body = panel();
  const places = ['Rubylight can change this in Windows', 'No second session yet', 'Rubylight allows it', 'There is a history',
    'Rubylight switches it off', 'All of it comes back', 'Change it', 'Also in the way on this PC', 'No encoder', 'Look for it'].map((text) => body.indexOf(text));
  assert.ok(places.every((at, i) => at > (places[i - 1] ?? -1)), String(places));
  assert.equal(body.match(/<button/g).length, 2, 'one for all the changes, one for the rest');

  const fetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = fetch; setCsrfToken(''); });
  setCsrfToken('csrf');
  let asked;
  globalThis.fetch = async (url, init) => {
    asked = JSON.parse(init.body);
    return new Response('{}', { status: 200, headers: { 'Content-Type': 'application/json' } });
  };
  await api.workstations.runRepair(status.one_press).catch(() => {}); // Only the question counts here.
  assert.deepEqual(asked, { action: 'repair', repair_id: 'change_windows', changes: ['child_sessions', 'clipboard_history'] });

  assert.match(workstations.putBackNote(status.changed_in_windows), /Remote Desktop and the clipboard sync\.$/);
  assert.equal(workstations.putBackNote([]), '');
  // Turning Work off mostly asks nothing, so it stands beside the button and not in a dialog.
  const setup = readFileSync(new URL('./src/components/workstations/SetupPanel.svelte', import.meta.url), 'utf8');
  const footer = setup.slice(setup.indexOf('onclick={handleRequestTurnOff}'), setup.indexOf('</footer>'));
  assert.match(footer, /putBackNote\(changedInWindows\)/);
  assert.equal(workstations.normalizeStatus({ access: sent.access }).changed_in_windows, undefined);
});

test('a passing inventory cannot enable Work and stale details cannot report readiness', () => {
  const checks = [{ id: 'encoder', state: 'pass', title: 'Hardware encoding', detail: 'Probe passed.' }];
  const panel = (props) => render(ReadinessPanel, { props: { checks, ...props } }).body;
  assert.match(panel({ enabled: false }), /Set up the second desktop/);
  assert.doesNotMatch(panel({ enabled: false }), /Second desktop is ready/);
  assert.match(panel({ enabled: true }), /Second desktop is ready/);
  assert.match(panel({ enabled: true, checks: [] }), /Review this PC’s checks/);
  const stale = panel({ enabled: true, stale: true });
  assert.match(stale, /Second desktop status is out of date/);
  assert.match(stale, /Last known PC checks/);
  assert.doesNotMatch(stale, /Second desktop is ready|Set up the second desktop/);
  assert.doesNotMatch(stale, /<button/, 'an old report offers nothing to press');
  const blocked = panel({ checks: [{ ...checks[0], state: 'blocked' }] });
  assert.match(blocked, /href="[^"]*setting=encoder"/);
});

test('ProfilePanel renders all three profiles as future preferences', () => {
  const { body } = render(ProfilePanel, {
    props: {
      saved: 'balanced',
      draft: 'protect_local_gaming',
      onsave: () => {},
      onreset: () => {},
    },
  });
  assert.match(body, /Balanced/);
  assert.match(body, /Protect local gaming/);
  assert.match(body, /Second desktop priority/);
  assert.match(body, /Unsaved change/);
  assert.match(body, /Save preference/);
});

test('DeviceGrantCard hides raw device ids, shows changes review and locks disabled devices', () => {
  const enabledDevice = {
    id: 'raw-opaque-device-uuid-1234',
    name: 'Studio Laptop',
    enabled: true,
    grant: normalizeGrant({ view: true }),
  };
  const draft = normalizeGrant({ view: true, control: true, wan: true, terminal: true });

  const locked = render(DeviceGrantCard, {
    props: { device: enabledDevice, draft, disabled: true, primary: true },
  }).body;
  assert.match(locked, /Review access/);
  assert.doesNotMatch(locked, /Edit access|button primary/);

  const openHtml = render(DeviceGrantCard, {
    props: {
      device: enabledDevice,
      draft,
      open: true,
      ontoggleopen: () => {},
      ondraftchange: () => {},
      onreset: () => {},
      onsave: () => {},
    },
  }).body;

  assert.match(openHtml, /Studio Laptop/);
  assert.match(openHtml, /No local approval/);
  assert.doesNotMatch(openHtml, /raw-opaque-device-uuid-1234/);
  assert.match(openHtml, /Changes review/);
  assert.match(openHtml, /Confirmation required/);
  assert.match(openHtml, /Integrated terminal/);
  assert.match(openHtml, /Allow over the internet/);
  assert.match(openHtml, /Save access/);

  const disabledDevice = {
    id: 'raw-disabled-uuid-5678',
    name: '',
    enabled: false,
    grant: { ...EMPTY_GRANT },
  };
  assert.equal(deviceDisplayName(disabledDevice.name), 'Unnamed device');
  const disabledHtml = render(DeviceGrantCard, {
    props: {
      device: disabledDevice,
      draft: { ...EMPTY_GRANT },
      open: true,
      ontoggleopen: () => {},
      ondraftchange: () => {},
      onreset: () => {},
      onsave: () => {},
    },
  }).body;

  assert.match(disabledHtml, /Unnamed device/);
  assert.doesNotMatch(disabledHtml, /raw-disabled-uuid-5678/);
  assert.match(disabledHtml, /Device is disabled/);
  assert.match(disabledHtml, /cannot acquire second desktop rights/);

  // View-only device can use internet access and local approval while control-dependent groups explain the prerequisite.
  const viewOnlyHtml = render(DeviceGrantCard, {
    props: {
      device: {
        id: 'view-only-id-777',
        name: 'Conference Display',
        enabled: true,
        grant: normalizeGrant({ view: true, wan: true, require_approval: true }),
      },
      draft: normalizeGrant({ view: true, wan: true, require_approval: true }),
      open: true,
      ontoggleopen: () => {},
      ondraftchange: () => {},
      onreset: () => {},
      onsave: () => {},
    },
  }).body;
  assert.match(viewOnlyHtml, /Conference Display/);
  assert.doesNotMatch(viewOnlyHtml, /view-only-id-777/);
  assert.match(viewOnlyHtml, /View/);
  assert.match(viewOnlyHtml, /Internet/);
  assert.match(viewOnlyHtml, /Approval required/);
  assert.match(viewOnlyHtml, /Internet access allowed\. No data, peripheral or terminal access\./);
  assert.doesNotMatch(viewOnlyHtml, /No local approval/);
  assert.match(viewOnlyHtml, /Control is required to share files/);
  assert.doesNotMatch(viewOnlyHtml, /Read clipboard|Integrated terminal|Microphone/);
  assert.match(openHtml, /<details[^>]*>\s*<summary[^>]*>Data and notifications/);
});

test('malformed settings cannot be used to replace saved permissions', () => {
  const grant = { ...EMPTY_GRANT };
  const entry = { id: 'a'.repeat(64), name: 'Tablet', enabled: true, grant };
  const valid = { revision: 1, profile: 'balanced', devices: [entry] };
  assert.deepEqual(workstations.normalizeAccess(valid), valid);
  for (const patch of [
    { revision: undefined }, { revision: 1.5 }, { revision: 2 ** 53 }, { profile: 'mystery' },
    { devices: [entry, entry] }, { devices: [{ ...entry, enabled: 'false' }] },
    { devices: [{ ...entry, grant: { ...grant, view: 'false' } }] },
    { devices: [{ ...entry, grant: { ...grant, control: true } }] }
  ]) assert.throws(() => workstations.normalizeAccess({ ...valid, ...patch }));
});

test('workstation activity stays optional for old hosts and updates from GET and POST access replies', async (t) => {
  const fetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = fetch; setCsrfToken(''); });
  setCsrfToken('');

  const id = 'b'.repeat(64);
  const olderAccess = {
    revision: 1,
    profile: 'balanced',
    devices: [{ id, name: 'Studio Laptop', enabled: true, grant: { ...EMPTY_GRANT } }],
  };
  const normalizedOlder = workstations.normalizeAccess(olderAccess);
  assert.equal('activity' in normalizedOlder, false);
  assert.equal(render(ActivityPanel, { props: { activity: normalizedOlder.activity } }).body.replace(/<!--[\s\S]*?-->/g, '').trim(), '');

  globalThis.fetch = async (input, init = {}) => {
    const url = String(input);
    const method = init.method ?? 'GET';
    if (url === '/api/csrf-token') {
      return new Response(JSON.stringify({ csrf_token: 'csrf-act' }), { status: 200 });
    }
    if (url === '/api/workstations' && method === 'GET') {
      return new Response(
        JSON.stringify({
          enabled: false,
          checks: [],
          access: {
            ...olderAccess,
            activity: [
              {
                at_ms: 1734360005000,
                kind: 'access_saved',
                path: null,
                device: 'Nucleus Co-op Laptop',
                device_id: id,
                extra_field: 'hidden-extra',
              },
            ],
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (url === '/api/workstations' && method === 'POST') {
      return new Response(
        JSON.stringify({
          revision: 2,
          profile: 'balanced',
          devices: [{ id, name: 'Studio Laptop', enabled: true, grant: { ...EMPTY_GRANT } }],
          activity: [
            { at_ms: 1734360010000, kind: 'revoked_all', path: null, device: 'Should Not Leak' },
            { at_ms: 1734360005000, kind: 'access_saved', path: 'secret_path', device: 'Studio Laptop' },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    return new Response('unexpected', { status: 500 });
  };

  const initial = await api.workstations.status();
  assert.deepEqual(initial.access.activity, [
    { at_ms: 1734360005000, kind: 'access_saved', path: null, device: 'The co-op helper Laptop' },
  ]);

  const updated = await api.workstations.revokeAll(1);
  assert.deepEqual(updated.activity, [
    { at_ms: 1734360010000, kind: 'revoked_all', path: null, device: null },
    { at_ms: 1734360005000, kind: 'access_saved', path: null, device: 'Studio Laptop' },
  ]);

  // Bounded at 32 items in host order.
  const many = Array.from({ length: 40 }, (_, index) => ({
    at_ms: 1734360000000 - index * 1000,
    kind: 'started',
    path: 'lan',
    device: `Device ${index}`,
  }));
  const capped = workstations.normalizeActivity(many);
  assert.equal(capped.length, 32);
  assert.equal(capped[0].device, 'Device 0');
  assert.equal(capped[31].device, 'Device 31');
});

test('ActivityPanel renders truthful empty state, all event variants, paths and bounded preview', () => {
  const emptyHtml = render(ActivityPanel, { props: { activity: [] } }).body;
  assert.match(emptyHtml, /Recent activity/);
  assert.match(emptyHtml, /No events/);
  assert.match(emptyHtml, /No second desktop activity since Rubylight started\./);
  assert.doesNotMatch(emptyHtml, /<ol\b/);

  const baseMs = Date.UTC(2026, 11, 16, 14, 30, 0);
  const allEvents = [
    { at_ms: baseMs + 10_000, kind: 'started', path: 'lan', device: 'Desk Laptop' },
    { at_ms: baseMs + 9_000, kind: 'resumed', path: 'wan', device: 'Travel Tablet' },
    { at_ms: baseMs + 8_000, kind: 'handoff', path: 'lan', device: 'Studio Desktop' },
    { at_ms: baseMs + 7_000, kind: 'viewer_joined', path: 'wan', device: 'Meeting Display' },
    { at_ms: baseMs + 6_000, kind: 'declined', path: 'lan', device: 'Guest Laptop' },
    { at_ms: baseMs + 5_000, kind: 'cancelled', path: 'wan', device: 'Field Laptop' },
    { at_ms: baseMs + 4_000, kind: 'expired', path: 'lan', device: 'Remote Phone' },
    { at_ms: baseMs + 3_000, kind: 'failed', path: 'wan', device: 'Blocked Tablet' },
    { at_ms: baseMs + 2_000, kind: 'access_saved', path: null, device: 'Office Laptop' },
    { at_ms: baseMs + 1_000, kind: 'revoked', path: null, device: 'Old Laptop' },
    { at_ms: baseMs, kind: 'revoked_all', path: null, device: null },
  ];

  // Bounded preview shows the first 6 events and lets the user expand the rest.
  const previewHtml = render(ActivityPanel, { props: { activity: allEvents } }).body;
  assert.match(previewHtml, /11 events/);
  assert.match(previewHtml, /Showing 6 of 11 events\./);
  assert.match(previewHtml, /Show all 11 events/);
  assert.ok(previewHtml.indexOf('Show all 11 events') < previewHtml.indexOf('<ol'),
    'the disclosure control stays above the list as it expands');
  assert.match(previewHtml, /aria-expanded="false"/);
  assert.match(previewHtml, /Desk Laptop/);
  assert.match(previewHtml, /Field Laptop/);
  assert.doesNotMatch(previewHtml, /Remote Phone/);
  assert.doesNotMatch(previewHtml, /All access revoked/);

  // Expanded view renders every variant with scoped copy, path labels, safe local time and no pulsing badges.
  const expandedHtml = render(ActivityPanel, { props: { activity: allEvents, expanded: true } }).body;
  assert.match(expandedHtml, /Show fewer/);
  assert.match(expandedHtml, /aria-expanded="true"/);
  for (const label of [
    'Started',
    'Resumed',
    'Control transferred',
    'Viewer joined',
    'Declined',
    'Cancelled',
    'Expired',
    'Failed',
    'Access saved',
    'Access revoked',
    'All access revoked',
    'Local network',
    'Internet',
  ]) {
    assert.ok(expandedHtml.includes(label), `expected ${label}`);
  }
  assert.match(expandedHtml, /declined the request or could not confirm approval/i);
  assert.match(expandedHtml, /cancelled or interrupted/i);
  assert.match(expandedHtml, /timed out before the connection was ready/i);
  assert.match(expandedHtml, /could not connect to the private desktop/i);
  assert.match(expandedHtml, /<time[^>]*datetime="2026-12-16T14:30:10\.000Z"/);
  assert.equal(expandedHtml.includes(String(baseMs + 10_000)), false);
  assert.doesNotMatch(expandedHtml, /Former device/);
  assert.doesNotMatch(expandedHtml, /badge live/);
  assert.doesNotMatch(expandedHtml, /data-status="streaming"/);
  assert.doesNotMatch(expandedHtml, /data-status="busy"/);
});

test('ActivityPanel hides unknown kinds/fields, uses Former device for null names, omits device on revoked_all and escapes labels', () => {
  const rawEvents = [
    {
      at_ms: Date.UTC(2026, 11, 16, 15, 0, 0),
      kind: 'future_secret_kind',
      path: 'internal_relay_path',
      device: 'Nucleus Co-op <script>alert("x") & 1</script>',
      id: 'raw-event-id-999',
      device_id: 'c'.repeat(64),
      reason: 'INTERNAL_SECRET_REASON',
    },
    {
      at_ms: Date.UTC(2026, 11, 16, 14, 59, 0),
      kind: 'started',
      path: 'lan',
      device: null,
      machine_name: 'WORKSTATION-HOSTNAME-01',
    },
    {
      at_ms: 0,
      kind: 'revoked_all',
      path: null,
      device: 'Should Not Render',
    },
  ];

  const { body } = render(ActivityPanel, { props: { activity: rawEvents } });
  assert.match(body, /Other activity/);
  assert.match(body, /Recorded second desktop event\./);
  assert.match(body, /The co-op helper &lt;script(?:>|&gt;)alert\("x"\) &amp; 1&lt;\/script(?:>|&gt;)/);
  assert.match(body, /Former device/);
  assert.match(body, /All access revoked/);
  assert.match(body, /Time unavailable/);

  for (const forbidden of [
    'future_secret_kind',
    'internal_relay_path',
    'raw-event-id-999',
    'c'.repeat(64),
    'INTERNAL_SECRET_REASON',
    'WORKSTATION-HOSTNAME-01',
    'Should Not Render',
    'Nucleus',
    '<script>',
  ]) {
    assert.equal(body.includes(forbidden), false, `must not echo ${forbidden}`);
  }
});

test('emergency disconnect has no device or network label and preserves saved grants', () => {
  for (const emergency of ['disconnecting', 'approval_required']) {
    const status = workstations.normalizeAccess({
      revision: 1, profile: 'balanced', devices: [], emergency,
      activity: [{ at_ms: 5, kind: 'emergency_disconnect', device: 'private', path: 'lan' }],
    });
    assert.equal(status.emergency, emergency);
    assert.deepEqual(status.activity, [{ at_ms: 5, kind: 'emergency_disconnect', device: null, path: null }]);
    assert.equal(workstations.activityDeviceLabel('emergency_disconnect', 'private'), null);
  }
});

test('ProfilePanel supports Custom profile and only renders provider-supported GPU limit controls', () => {
  const withoutGpu = render(ProfilePanel, {
    props: {
      saved: 'balanced',
      draft: 'custom',
      customDraft: { cpu_percent: 60, bandwidth_mbps: 35, max_fps: 60, gpu_limit_percent: null },
      capabilities: {
        cpu_percent: { min: 15, max: 100, step: 5, default: 60 },
        bandwidth_mbps: { min: 5, max: 150, step: 5, default: 30 },
        max_fps: { min: 15, max: 120, step: 5, default: 60 },
        gpu_limit_percent: null,
        gpu_limit_supported: false,
        gpu_limit_reason: 'Provider does not expose a per-session GPU cap.',
      },
      onsave: () => {},
      onreset: () => {},
    },
  }).body;
  assert.match(withoutGpu, /Custom/);
  assert.match(withoutGpu, /CPU budget/);
  assert.match(withoutGpu, /Bandwidth ceiling/);
  assert.match(withoutGpu, /Maximum frame rate/);
  assert.match(withoutGpu, /GPU cap unavailable/);
  assert.match(withoutGpu, /Leave a field empty to let Rubylight decide\./);
  assert.doesNotMatch(withoutGpu, /Second desktop GPU budget/);

  const withGpu = render(ProfilePanel, {
    props: {
      saved: 'custom',
      draft: 'custom',
      savedCustom: { cpu_percent: 50, bandwidth_mbps: 40, max_fps: 60, gpu_limit_percent: 45 },
      customDraft: { cpu_percent: 50, bandwidth_mbps: 40, max_fps: 60, gpu_limit_percent: 45 },
      capabilities: {
        cpu_percent: { min: 15, max: 100, step: 5, default: 60 },
        bandwidth_mbps: { min: 5, max: 150, step: 5, default: 30 },
        max_fps: { min: 15, max: 120, step: 5, default: 60 },
        gpu_limit_percent: { min: 20, max: 90, step: 5, default: 50 },
        gpu_limit_supported: true,
        gpu_limit_reason: null,
      },
      onsave: () => {},
      onreset: () => {},
    },
  }).body;
  assert.match(withGpu, /Second desktop GPU budget/);
  assert.doesNotMatch(withGpu, /GPU cap unavailable/);
});

test('ActiveSessionPanel renders generation, phase, controller, viewers, telemetry scopes and never offers Start', () => {
  const session = workstations.normalizeSession({
    generation: 7,
    phase: 'active',
    started_at_ms: Date.UTC(2026, 11, 17, 10, 0, 0),
    presentation: 'apps',
    presentation_label: 'VS Code and Terminal',
    controller: {
      id: 'visit-ctrl-secret-1',
      name: 'Studio Laptop',
      role: 'controller',
      path: 'lan',
      connected_at_ms: Date.UTC(2026, 11, 17, 10, 1, 0),
    },
    viewers: [
      {
        id: 'visit-view-secret-2',
        name: 'Conference Tablet',
        role: 'viewer',
        path: 'wan',
        presentation: 'single_app',
        presentation_label: 'Design Review',
      },
    ],
    affected_apps: ['Code.exe', 'Terminal'],
    telemetry: {
      cpu: { value: 24, unit: '%', scope: 'Work session', limit: 60 },
      gpu: { value: 18, unit: '%', scope: 'Work encoder' },
      vram: { value: 1.4, unit: 'GiB', scope: 'Work surfaces' },
      ram: { value: 2048, unit: 'MiB', scope: 'Work processes' },
      bandwidth: { value: 18.5, unit: 'Mbps', scope: 'Work stream', limit: 40 },
      throttled: true,
      throttle_reason: 'Local game active on physical display',
    },
  });
  const { body } = render(ActiveSessionPanel, {
    props: {
      session,
      ondisconnectcontroller: () => {},
      onremoveviewer: () => {},
      onrevokeviewer: () => {},
      onemergencydisconnect: () => {},
      onrestart: () => {},
      onend: () => {},
    },
  });
  assert.doesNotMatch(body, /Generation/);
  assert.match(body, /Active/);
  assert.match(body, /VS Code and Terminal/);
  assert.match(body, /Studio Laptop/);
  assert.match(body, /Conference Tablet/);
  assert.match(body, /Local network/);
  assert.match(body, /Internet/);
  assert.match(body, /Remove/);
  assert.match(body, /Revoke/);
  assert.match(body, /Remove device/);
  assert.match(body, /Emergency disconnect/);
  assert.match(body, /Restart second desktop/);
  assert.match(body, /End second desktop/);
  assert.match(body, /Scope: Work session/);
  assert.match(body, /Scope: Work stream/);
  assert.match(body, /Local game active on physical display/);
  assert.doesNotMatch(body, /visit-ctrl-secret-1|visit-view-secret-2/);
  assert.doesNotMatch(body, />\s*Start\s*</i);
  assert.doesNotMatch(body, /data-status="streaming"/);
});

test('IdlePolicyPanel defaults to preserve indefinitely and renders timeout and lock controls', () => {
  const preserved = render(IdlePolicyPanel, {
    props: {
      saved: workstations.DEFAULT_IDLE_POLICY,
      draft: workstations.DEFAULT_IDLE_POLICY,
      onsave: () => {},
      onreset: () => {},
    },
  }).body;
  assert.match(preserved, /Preserve indefinitely/);
  assert.match(preserved, /Disconnect on PC lock/);
  assert.doesNotMatch(preserved, /Detach idle attachments after/);

  const timeoutDraft = { mode: 'auto_detach', timeout_minutes: 45, disconnect_on_lock: true };
  const autoDetach = render(IdlePolicyPanel, {
    props: {
      saved: workstations.DEFAULT_IDLE_POLICY,
      draft: timeoutDraft,
      onsave: () => {},
      onreset: () => {},
    },
  }).body;
  assert.match(autoDetach, /Detach idle attachments after \(minutes\)/);
  assert.match(autoDetach, /Auto-detach after 45 min · Disconnect on lock/);
  assert.match(autoDetach, /Save idle policy/);
  assert.match(autoDetach, /min="1"[^>]*max="1440"[^>]*step="1"/);
});

test('ProcessesPanel renders workstation-scoped PID + start time and enforces verified termination payload', async (t) => {
  const processes = workstations.normalizeProcesses([
    { pid: 4120, start_time_ms: 1734400001000, name: 'code.exe', title: 'Rubylight — VS Code', cpu_percent: 4.2, memory_mib: 612 },
    { pid: 4001, start_time_ms: 1734400000000, name: 'workstation-worker.exe', protected: true },
    // Missing start_time_ms must be dropped so unverified PIDs can never be rendered/terminated.
    { pid: 9999, name: 'unverified.exe' },
  ]);
  assert.equal(processes.length, 2);
  const { body } = render(ProcessesPanel, {
    props: {
      processes,
      generation: 3,
      onterminate: () => {},
    },
  });
  assert.match(body, /code\.exe/);
  assert.match(body, /4120/);
  assert.match(body, /Protected/);
  assert.doesNotMatch(body, /unverified\.exe/);

  const fetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = fetch; setCsrfToken(''); });
  setCsrfToken('csrf-proc');
  let sentBody = null;
  globalThis.fetch = async (input, init = {}) => {
    if (String(input) === '/api/workstations') {
      sentBody = JSON.parse(init.body);
      return new Response(JSON.stringify({ revision: 9, profile: 'balanced', devices: [] }), { status: 200 });
    }
    return new Response('unexpected', { status: 500 });
  };
  await assert.rejects(api.workstations.terminateProcess(8, 3, 4120, 0), /start time/);
  await api.workstations.terminateProcess(8, 3, 4120, 1734400001000);
  assert.deepEqual(sentBody, {
    op: 'terminate_process',
    expected_revision: 8,
    generation: 3,
    pid: 4120,
    start_time_ms: 1734400001000,
  });
});

test('workstation actions include only the revision, generation and IDs each operation accepts', async () => {
  const calls = [];
  const client = workstations.workstationsEndpoints(async (_method, _path, body) => calls.push(body));
  await client.revokeViewer(7, 3, 'visit');
  await client.detachPeripheral(7, 3, 'printer', 'attachment');
  await client.revokePeripheral(7, 3, 'printer', 'device');
  await client.emergencyDisconnect(7);
  assert.deepEqual(calls, [
    { op: 'revoke_viewer', expected_revision: 7, generation: 3, visit_id: 'visit' },
    { op: 'detach_peripheral', expected_revision: 7, generation: 3, kind: 'printer', attachment_id: 'attachment' },
    { op: 'revoke_peripheral', expected_revision: 7, generation: 3, kind: 'printer', device_id: 'device' },
    { op: 'emergency_disconnect', expected_revision: 7 },
  ]);
});

test('DisplaysAndPeripheralsPanel renders display layout and per-class detach/revoke controls without leaking raw ids', () => {
  const displays = workstations.normalizeDisplays([
    { id: 'internal-slot-id-1', label: 'Work Monitor 1', width: 2560, height: 1440, refresh_hz: 60, scale_percent: 125, orientation: 'landscape', primary: true, virtual: true },
  ]);
  const peripherals = workstations.normalizePeripherals([
    { id: 'attach-mic-secret', kind: 'microphone', label: 'Headset Mic', device_name: 'Studio Laptop', active: true, direction: 'input' },
    { id: 'attach-usb-secret', kind: 'usb', label: 'Hardware Security Key', device_name: 'Studio Laptop', active: false, direction: 'bidirectional' },
  ]);
  const { body } = render(DisplaysAndPeripheralsPanel, {
    props: {
      displays,
      peripherals,
      generation: 4,
      ondetach: () => {},
      onrevoke: () => {},
    },
  });
  assert.match(body, /Work Monitor 1/);
  assert.match(body, /2560 × 1440/);
  assert.match(body, /125% scale/);
  assert.match(body, /Headset Mic/);
  assert.match(body, /Recording \/ live/);
  assert.match(body, /Hardware Security Key/);
  assert.match(body, /Detach/);
  assert.match(body, /Revoke access/);
  assert.doesNotMatch(body, /internal-slot-id-1|attach-mic-secret|attach-usb-secret/);
});

test('extractWorkstationOverview stays null for legacy hosts and parses additive live summary cleanly', () => {
  assert.equal(workstations.extractWorkstationOverview({ host_name: 'PC' }, { appRunning: false }), null);
  const summary = workstations.extractWorkstationOverview(
    {
      host_name: 'PC',
      workstation: {
        enabled: true,
        readiness: 'ready',
        phase: 'active',
        controller: 'Work Laptop',
        viewers: ['Tablet A'],
        viewer_count: 1,
        next_action: { label: 'Manage session', href: '/workstations' },
      },
    },
    null,
  );
  assert.equal(summary.enabled, true);
  assert.equal(summary.phase, 'active');
  assert.equal(summary.controller, 'Work Laptop');
  assert.deepEqual(summary.viewers, ['Tablet A']);
  assert.equal(summary.viewer_count, 1);
  assert.equal(summary.next_action.href, '/workstations');
});

test('ReadinessPanel renders optional owned repair action with elevation/restart notice', () => {
  const { body } = render(ReadinessPanel, {
    props: {
      enabled: false,
      checks: [{ id: 'audio', state: 'blocked', title: 'Audio isolation', detail: 'Needs repair.' }],
      repair: {
        id: 'restore-virtual-audio',
        label: 'Restore virtual speaker route',
        summary: 'Reverts only Rubylight-owned speaker changes.',
        requires_elevation: true,
        requires_restart: true,
      },
      onrepair: () => {},
    },
  });
  assert.match(body, /Restore virtual speaker route/);
  assert.match(body, /Needs administrator confirmation and a Windows restart\./);
  assert.match(body, /Review repair/);
});

test('security_key grant defaults off, requires control, stays separate from usb, and renders plain-language copy', () => {
  assert.equal(EMPTY_GRANT.security_key, false);

  // Enabling USB never implicitly enables security_key.
  const usbOnly = normalizeGrant({ view: true, control: true, usb: true });
  assert.equal(usbOnly.usb, true);
  assert.equal(usbOnly.security_key, false);

  // View-only clears security_key; control permits toggling it on.
  const viewOnly = normalizeGrant({ view: true, control: false, security_key: true });
  assert.equal(viewOnly.security_key, false);
  const ctrl = setGrantField(setGrantField(EMPTY_GRANT, 'view', true), 'control', true);
  const withKey = setGrantField(ctrl, 'security_key', true);
  assert.equal(withKey.security_key, true);
  assert.equal(requiresGrantConfirmation(diffGrants(ctrl, withKey)), true);

  // Legacy 16-field host payloads (without security_key) normalize cleanly with security_key = false.
  const { security_key: _omitted, ...legacyGrant } = { ...EMPTY_GRANT, view: true, control: true, usb: true };
  const legacyAccess = workstations.normalizeAccess({
    revision: 3,
    profile: 'balanced',
    devices: [{ id: 'b'.repeat(64), name: 'Legacy Laptop', enabled: true, grant: legacyGrant }],
  });
  assert.equal(legacyAccess.devices[0].grant.security_key, false);

  // DeviceGrantCard renders plain-language "Security keys (WebAuthn)" copy without internal DVC names or Experimental.
  const { body } = render(DeviceGrantCard, {
    props: {
      device: { id: 'c'.repeat(64), name: 'Work Laptop', enabled: true, grant: ctrl },
      draft: ctrl,
      open: true,
      ontoggleopen: () => {},
      ondraftchange: () => {},
      onreset: () => {},
      onsave: () => {},
    },
  });
  assert.match(body, /Security keys \(WebAuthn\)/);
  assert.match(body, /Requires control and is separate from USB forwarding/);
  assert.doesNotMatch(body, /WebAuthN_Channel|MS-RDPEWA|webauthn\.dll|Experimental/i);
});

test('guided setup validation enforces port span, local .exe paths, non-root shared folders and desktop capability', () => {
  // Default provisioning has port 55421 and requires at least 1 app when enabling in apps mode.
  const emptyEnabled = workstations.validateProvisioning(workstations.DEFAULT_WORKSTATION_PROVISIONING, {
    targetEnabled: true,
    desktopPresentationVerified: false,
  });
  assert.equal(emptyEnabled.valid, false);
  assert.match(emptyEnabled.applicationsBanner, /at least one approved application/i);

  // Port span 47984..=48010 collides with Rubylight game streaming ports.
  for (const colliding of [47984, 47989, 47991, 48010]) {
    const res = workstations.validateProvisioning({
      ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
      port: colliding,
      applications: [{ id: 1, name: 'Code', path: 'C:\\Program Files\\VS Code\\Code.exe' }],
    }, { targetEnabled: true });
    assert.equal(res.valid, false, `port ${colliding} must fail`);
    assert.match(res.port, /47984–48010/);
  }

  // Ports right outside span pass.
  for (const okPort of [47983, 48011, 55421]) {
    const res = workstations.validateProvisioning({
      ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
      port: okPort,
      applications: [{ id: 1, name: 'Code', path: 'C:\\Program Files\\VS Code\\Code.exe' }],
    }, { targetEnabled: true });
    assert.equal(res.valid, true, `port ${okPort} must pass`);
  }

  // Reject non-.exe apps, UNC paths, forward slashes, traversal, reserved names, and drive roots.
  for (const badApp of [
    'C:\\Windows\\System32\\cmd.bat',
    '\\\\server\\share\\app.exe',
    'C:/Program Files/App/app.exe',
    'C:\\App\\..\\evil.exe',
    'C:\\CON\\app.exe',
    'C:\\',
    'relative\\app.exe',
  ]) {
    assert.equal(workstations.validateWindowsDrivePath(badApp, true).ok, false, `${badApp} must fail`);
  }

  // Shared folders reject drive roots with an explicit safety hint and reject duplicate names (case-insensitive).
  const driveRootCheck = workstations.validateWindowsDrivePath('C:\\', false);
  assert.equal(driveRootCheck.ok, false);
  assert.match(driveRootCheck.reason, /Drive roots like C:\\ are blocked for safety/i);

  const dupFolder = workstations.validateProvisioning({
    ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
    applications: [{ id: 1, name: 'Code', path: 'C:\\Apps\\Code.exe' }],
    shared_folders: [
      { id: 1, name: 'Projects', path: 'D:\\Work\\Projects', read_only: true },
      { id: 2, name: 'projects', path: 'D:\\Work\\Other', read_only: false },
    ],
  }, { targetEnabled: true });
  assert.equal(dupFolder.valid, false);
  assert.match(dupFolder.sharedFolderErrors[2].name, /already listed/i);

  // Desktop presentation requires verified desktop_presentation capability.
  const desktopUnverified = workstations.validateProvisioning({
    ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
    presentation_default: 'desktop',
  }, { targetEnabled: true, desktopPresentationVerified: false });
  assert.equal(desktopUnverified.valid, false);
  assert.match(desktopUnverified.presentation, /not been verified/i);

  const desktopVerified = workstations.validateProvisioning({
    ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
    presentation_default: 'desktop',
  }, { targetEnabled: true, desktopPresentationVerified: true });
  assert.equal(desktopVerified.valid, true);

  // Library executable extraction picks valid local .exe paths and ignores URLs/desktop entries.
  assert.equal(
    workstations.extractLibraryExecutable('"C:\\Program Files\\Editor\\editor.exe" --new-window'),
    'C:\\Program Files\\Editor\\editor.exe',
  );
  assert.equal(workstations.extractLibraryExecutable('C:\\Tools\\notepad.exe'), 'C:\\Tools\\notepad.exe');
  assert.equal(workstations.extractLibraryExecutable('steam://open/bigpicture'), null);
  assert.equal(workstations.extractLibraryExecutable(''), null);

  // Server 400 error parsing maps backend SetupError messages onto inline fields.
  const draft = {
    ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
    port: 47991,
    applications: [{ id: 2, name: 'Bad', path: 'C:\\bad.txt' }],
    shared_folders: [{ id: 3, name: 'Root', path: 'C:\\', read_only: true }],
  };
  assert.match(
    workstations.parseServerSetupErrors('Work port 47991 conflicts with a host port', draft).port,
    /47991/,
  );
  assert.match(
    workstations.parseServerSetupErrors('application path for id 2 must be an absolute local Windows .exe path', draft).applicationErrors[2].path,
    /\.exe/,
  );
  assert.match(
    workstations.parseServerSetupErrors('shared folder path for id 3 must be an absolute local Windows subdirectory path', draft).sharedFolderErrors[3].path,
    /subdirectory/,
  );
});

test('workstations API saveSetup and runRepair match Wave 19A action contract and accept direct or wrapped replies', async (t) => {
  const fetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = fetch; setCsrfToken(''); });
  setCsrfToken('csrf-setup');
  const sent = [];

  const fullStatus = {
    enabled: true,
    background_mode: 'workstation',
    setup_state: 'ready',
    setup_message: 'Work is verified and ready.',
    capabilities: {
      security_key: true,
      wheel_input: true,
      pen_input: true,
      clipboard_image: true,
      files_download: true,
      multi_app: true,
      microphone: true,
      desktop_presentation: false,
    },
    provisioning: {
      enabled: true,
      port: 55421,
      playback: true,
      microphone: false,
      presentation_default: 'apps',
      applications: [{ id: 1, name: 'VS Code', path: 'C:\\Program Files\\VS Code\\Code.exe' }],
      shared_folders: [{ id: 1, name: 'Work', path: 'C:\\Users\\Alex\\Work', read_only: true }],
    },
    checks: [
      {
        id: 'provider',
        state: 'blocked',
        title: 'Child sessions',
        detail: 'Child sessions are off.',
        repair: {
          id: 'enable_child_sessions',
          label: 'Enable child sessions',
          summary: 'Enables Windows child sessions.',
          requires_elevation: true,
          automated: true,
        },
      },
    ],
    access: { revision: 2, profile: 'balanced', devices: [] },
  };

  globalThis.fetch = async (input, init = {}) => {
    const body = typeof init.body === 'string' ? JSON.parse(init.body) : undefined;
    sent.push({ url: String(input), method: init.method ?? 'GET', body });
    if (body?.action === 'save_setup') {
      // Top-level WorkstationStatus response shape.
      return new Response(JSON.stringify(fullStatus), { status: 200, headers: { 'Content-Type': 'application/json' } });
    }
    if (body?.action === 'repair') {
      // Wrapped { status, message, requires_restart } response shape.
      return new Response(
        JSON.stringify({
          status: { ...fullStatus, setup_state: 'needs_restart' },
          message: 'Child sessions enabled. Restart to activate.',
          requires_restart: true,
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    return new Response('unexpected', { status: 500 });
  };

  const saved = await api.workstations.saveSetup(fullStatus.provisioning);
  assert.equal(sent[0].body.action, 'save_setup');
  assert.equal(sent[0].body.provisioning.port, 55421);
  assert.equal(saved.status.setup_state, 'ready');
  assert.equal(saved.status.capabilities.clipboard_image, true);
  assert.equal(saved.status.capabilities.desktop_presentation, false);
  assert.equal(saved.status.provisioning.applications.length, 1);
  assert.equal(saved.status.provisioning.shared_folders[0].read_only, true);
  assert.equal(saved.status.checks[0].repair.requires_elevation, true);
  assert.equal(saved.status.checks[0].repair.automated, true);

  const repaired = await api.workstations.runRepair({ id: 'enable_child_sessions' });
  assert.deepEqual(sent[1].body, { action: 'repair', repair_id: 'enable_child_sessions' });
  assert.equal(repaired.requires_restart, true);
  assert.match(repaired.message, /Restart to activate/);
  assert.equal(repaired.status.setup_state, 'needs_restart');
});

test('a missing Windows password is one press, and the page follows the question at the PC', () => {
  const press = { id: 'ask_for_password', label: 'Enter the password', summary: 'x', automated: true };
  const password = (detail) => ({ id: 'password', blocks: true, solver: 'button', detail, action: { label: 'Enter the password', repair: press } });
  const access = { revision: 1, profile: 'balanced', devices: [] };
  const panel = (status) => {
    const { setup_state, setup_message, asking, obstacles } = workstations.normalizeStatus({ access, ...status });
    return render(ReadinessPanel, {
      props: { checks: [], setupState: setup_state, setupMessage: setup_message, asking, obstacles, onrepair() {} },
    }).body;
  };
  for (const why of ['Windows needs it.', 'The window was closed.', 'Nobody typed it.']) {
    const body = panel({ setup_state: 'blocked', setup_message: why, obstacles: [password(why)] });
    assert.match(body, /Windows needs your password/);
    assert.match(body, /A small window opens on the PC’s screen, and from there Windows asks for your password\./);
    assert.ok(body.includes(why));
    assert.equal(body.match(/<button/g).length, 1);
    assert.doesNotMatch(body, /needs attention|Blocked|sign out/i);
  }
  const elsewhere = panel({ setup_state: 'blocked', obstacles: [{
    id: 'password', blocks: true, solver: 'person', detail: 'Windows needs your password before the second desktop can open.',
    action: { label: 'Open Second desktop in the Rubylight console on this PC.' },
  }] });
  assert.match(elsewhere, /Open Second desktop in the Rubylight console on this PC/);
  assert.doesNotMatch(elsewhere, /<button|A small window opens/);
  // With more in the way the list leads, and the password is one of its rows.
  const encoder = { id: 'encoder', blocks: true, detail: 'No encoder.', action: { label: 'Open the encoder settings', open: 'encoder' } };
  assert.match(panel({ setup_state: 'blocked', obstacles: [password('Windows needs it.'), encoder] }), /Second desktop setup needs attention/);

  const said = { button: /Press the button on the PC’s screen/, windows: /Type your password into the window from Windows/,
    again: /Windows did not accept that password/, signing_in: /Second desktop is opening…/ };
  for (const [asking, heading] of Object.entries(said)) {
    const body = panel({ setup_state: 'checking', setup_message: 'Checks.', asking, obstacles: [] });
    assert.match(body, heading);
    if (asking === 'windows') assert.match(body, /If Windows offers to remember your password, you decide/);
    assert.doesNotMatch(body, /Checking|Checks\.|<button/, asking);
  }
  assert.match(panel({ setup_state: 'checking', setup_message: 'Checks.', asking: 'from_a_newer_host' }), /Checks\./);
});

test('SetupPanel renders all 4 guided steps, safety hints, impact badges and never mentions workstation-windows.json', () => {
  const { body } = render(SetupPanel, {
    props: {
      saved: workstations.DEFAULT_WORKSTATION_PROVISIONING,
      draft: {
        ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
        applications: [{ id: 1, name: 'Code', path: 'C:\\Program Files\\VS Code\\Code.exe' }],
        shared_folders: [{ id: 1, name: 'Docs', path: 'C:\\Users\\Alex\\Docs', read_only: true }],
      },
      checks: [
        { id: 'windows', state: 'pass', title: 'Windows Pro/Enterprise', detail: 'Windows 11 Pro detected.' },
        {
          id: 'provider',
          state: 'blocked',
          title: 'Child sessions',
          detail: 'Child sessions are disabled.',
          repair: {
            id: 'enable_child_sessions',
            label: 'Enable child sessions',
            summary: 'Enable Windows child-session support.',
            requires_elevation: true,
            requires_restart: true,
            automated: true,
          },
        },
      ],
      capabilities: {
        ...workstations.DEFAULT_WORKSTATION_CAPABILITIES,
        desktop_presentation: false,
      },
      setupState: 'needs_restart',
      setupMessage: 'Restart to activate child sessions.',
      open: true,
      onsave: () => {},
      onreset: () => {},
      onrepair: () => {},
    },
  });

  const steps = [...body.replace(/<!--[\s\S]*?-->/g, '').matchAll(/<h3 id="[^"]*-step-\d"[^>]*>([^<]*)<\/h3>/g)].map((match) => match[1]);
  assert.deepEqual(steps, ['PC checks', 'Approved applications', 'Shared folders', 'Picture and sound']);
  assert.match(body, /Match device[^<]*Automatic matching requires Nightjar\./);
  assert.match(body, /Drive roots like C:\\ are blocked for safety/);
  assert.match(body, /Enable child sessions/);
  assert.match(body, /Needs administrator confirmation and a Windows restart\./);
  assert.match(body, /Import from Games/);
  assert.match(body, /Not verified on this host/);
  assert.match(body, /Enable &amp; verify second desktop/);
  assert.match(body, /Restart to activate child sessions/);
  assert.doesNotMatch(body, /workstation-windows\.json/i);
  assert.doesNotMatch(body, /This build can.t stream/i);
  assert.doesNotMatch(body, /Experimental/i);
});


const PAINT = 'C:\\Program Files\\WindowsApps\\Microsoft.Paint_11.2508.361.0_x64__8wekyb3d8bbwe\\PaintApp\\mspaint.exe';

test('a Microsoft Store app stays the same app in every version, and other paths are none', () => {
  const { executableKey, storePackage } = workstations;
  const updated = PAINT.replace('11.2508.361.0_x64', '12.0.1.0_arm64').toUpperCase();
  assert.equal(storePackage(PAINT), 'Microsoft.Paint');
  assert.equal(executableKey(PAINT), executableKey(updated));
  assert.notEqual(executableKey(PAINT), executableKey(PAINT.replace('8wekyb3d8bbwe', '1234567890abc')));
  assert.notEqual(executableKey(PAINT), executableKey(PAINT.replace('mspaint', 'other')));
  for (const path of ['C:\\Windows\\notepad.exe', 'C:\\Users\\me\\WindowsApps\\Microsoft.Paint_1.0.0.0_x64__8wekyb3d8bbwe\\a.exe', '']) {
    assert.equal(storePackage(path), null);
    assert.equal(executableKey(path), path.toLowerCase());
  }
});

test('the list of Microsoft Store apps keeps only what can be approved or explained', () => {
  const icon = 'data:image/png;base64,iVBORw==';
  assert.deepEqual(
    workstations.normalizeStoreApps({
      apps: [
        { name: ' Paint ', path: PAINT, icon, unsupported: null },
        { name: 'Calculator', path: null, icon: 'https://example.com/a.png', unsupported: 'shared_window' },
        { name: 'Elsewhere', path: 'C:\\Windows\\notepad.exe', icon: null, unsupported: null },
        { name: 'New reason', path: null, icon: null, unsupported: 'toString' },
        { name: '', path: PAINT },
        null,
      ],
    }),
    [{ name: 'Paint', path: PAINT, icon }, { name: 'Calculator', unsupported: 'shared_window' }],
  );
  assert.deepEqual(workstations.normalizeStoreApps(null), []);
  const status = workstations.normalizeStatus({
    access: { revision: 1, profile: 'balanced', devices: [] },
    left_out: [{ id: 3, reason: 'missing' }, { id: 4, reason: null }, { id: 5, reason: 'not_started' }, { id: 'x', reason: 'missing' }],
  });
  assert.deepEqual(status.left_out, { 3: 'missing', 5: 'not_started' });
});

test('Microsoft Store apps are chosen by name, and those that can’t open say why once', async () => {
  const StoreApps = (await server.ssrLoadModule('/src/components/workstations/StoreApps.svelte')).default;
  const { body } = render(StoreApps, {
    props: {
      id: 'store',
      approved: new Set([workstations.executableKey(PAINT.replace('11.2508.361.0', '10.0.0.0'))]),
      full: false,
      initial: [
        { name: 'Calculator', unsupported: 'shared_window' },
        { name: 'Notepad', path: PAINT.replace('Microsoft.Paint', 'Microsoft.WindowsNotepad') },
        { name: 'Paint', path: PAINT, icon: 'data:image/png;base64,iVBORw==' },
        { name: 'Settings', unsupported: 'shared_window' },
      ],
      onadd: () => {},
    },
  });
  // Approved in an older version: it is the same app.
  assert.equal([...body.matchAll(/Added/g)].length, 1);
  assert.match(body, /src="data:image\/png;base64,iVBORw=="/);
  assert.equal([...body.matchAll(/a window that belongs to another program/g)].length, 1);
  assert.doesNotMatch(body, /WindowsApps/);
});

test('an approved Microsoft Store app shows its package instead of a path, and why it did not open', () => {
  const entry = { id: 7, name: 'Paint', path: PAINT };
  const provisioning = { ...workstations.DEFAULT_WORKSTATION_PROVISIONING, enabled: true, applications: [entry] };
  const panel = (draft) =>
    render(SetupPanel, {
      props: {
        saved: provisioning,
        draft,
        checks: [],
        setupState: 'ready',
        leftOut: { 7: 'missing' },
        open: true,
        onsave: () => {},
        onreset: () => {},
      },
    }).body;
  const body = panel(provisioning);
  assert.match(body, /Microsoft Store app<\/span>/);
  assert.match(body, /Microsoft\.Paint<\/p>/);
  assert.doesNotMatch(body, /WindowsApps/);
  assert.match(body, /an update moved its program/);
  // Another program under the same number has not been tried yet.
  const changed = panel({ ...provisioning, applications: [{ ...entry, path: PAINT.replace('Paint_', 'Photos_') }] });
  assert.doesNotMatch(changed, /an update moved its program/);
});


test('Wave 19B-Fix H10: saved unsupported microphone value is shown honestly and blocked until cleared', () => {
  const savedWithMic = {
    ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
    enabled: true,
    microphone: true,
    applications: [{ id: 1, name: 'Code', path: 'C:\\Program Files\\VS Code\\Code.exe' }],
  };
  const invalid = workstations.validateProvisioning(savedWithMic, {
    microphoneSupported: false,
    targetEnabled: true,
  });
  assert.equal(invalid.valid, false);
  assert.match(invalid.microphone, /does not support/i);

  const cleared = workstations.validateProvisioning({ ...savedWithMic, microphone: false }, {
    microphoneSupported: false,
    targetEnabled: true,
  });
  assert.equal(cleared.valid, true);

  const { body } = render(SetupPanel, {
    props: {
      saved: savedWithMic,
      draft: savedWithMic,
      checks: [{ id: 'windows', state: 'pass', title: 'Windows', detail: 'OK' }],
      capabilities: { ...workstations.DEFAULT_WORKSTATION_CAPABILITIES, microphone: false },
      open: true,
      onsave: () => {},
      onreset: () => {},
    },
  });
  assert.match(body, /Saved on \(unsupported\)/);
  assert.match(body, /Turn off microphone/);
  assert.match(body, /checked=""/, 'must honestly reflect saved microphone: true instead of rendering unchecked');
});

test('Wave 19B-Fix H12: >53-bit u64 IDs are preserved & lock destructive edits, IDs never reuse, and optional provisioning_revision passes through', async () => {
  const rawJson = JSON.stringify({
    enabled: false,
    checks: [],
    access: { revision: 1, profile: 'balanced', devices: [] },
    provisioning_revision: 7,
    provisioning: {
      enabled: false,
      port: 55421,
      playback: true,
      microphone: false,
      presentation_default: 'apps',
      applications: [{ id: 1, name: 'Small', path: 'C:\\Apps\\a.exe' }],
      shared_folders: [],
    },
  }).replace('"id":1', '"id":9007199254740993');

  const parsed = workstations.parseWorkstationsJson(rawJson);
  const status = workstations.normalizeStatus(parsed);
  assert.equal(status.provisioning_revision, 7);
  assert.equal(status.provisioning.has_unsafe_ids, true);
  assert.equal(status.provisioning.applications.length, 1, 'must never silently drop >53-bit ID');
  assert.equal(status.provisioning.applications[0].unsafe_id, '9007199254740993');

  const validation = workstations.validateProvisioning(status.provisioning);
  assert.equal(validation.valid, false);
  assert.match(validation.unsafeIds, /safe integer range/i);

  // Monotonic non-reusing ID allocator respects floorId.
  assert.equal(workstations.nextProvisioningId([{ id: 1 }], 3), 4);

  // saveSetup sends expected_revision ONLY when provided (preserving host deny_unknown_fields compatibility).
  const calls = [];
  const api = workstations.workstationsEndpoints(async (method, path, body) => {
    calls.push({ method, path, body });
    return { status: { enabled: false, checks: [], access: { revision: 1, profile: 'balanced', devices: [] } } };
  });
  await api.saveSetup(workstations.DEFAULT_WORKSTATION_PROVISIONING);
  assert.equal('expected_revision' in calls[0].body, false);
  await api.saveSetup(workstations.DEFAULT_WORKSTATION_PROVISIONING, 7);
  assert.equal(calls[1].body.expected_revision, 7);
});

test('apps and shares deduplicate IDs independently and get distinct placeholders for oversized IDs', () => {
  const big = '9007199254740993';
  const app = { id: big, path: 'example.exe' };
  const folder = { id: big, path: 'docs', read_only: true };
  const draft = workstations.normalizeProvisioning({
    applications: [app, app, { id: '1', path: 'a.exe' }, { id: 1, path: 'b.exe' }],
    shared_folders: [folder, folder, { id: 1, path: 'files' }],
  });
  assert.equal(draft.has_unsafe_ids, true);
  assert.deepEqual(draft.applications.map((item) => item.id), [-1, 1]);
  assert.deepEqual(draft.shared_folders.map((item) => item.id), [-2, 1]);
  assert.equal(draft.shared_folders[0].unsafe_id, big);
  assert.equal(draft.shared_folders[0].read_only, true);
});

test('nested port reservations replace the span while keeping extras outside the new span', () => {
  const ports = workstations.resolveHostPortReservations({
    host_base_port: 50000,
    reserved_ports: [50001, 51001],
    port_reservations: { basePort: 51000, span_start: 51000, span_end: 51002, extraPorts: [51003, 65536] },
  });
  assert.deepEqual([ports.basePort, ports.spanStart, ports.spanEnd], [51000, 51000, 51002]);
  assert.deepEqual(ports.extraPorts, [...workstations.DEFAULT_HOST_PORT_RESERVATIONS.extraPorts, 50001, 51003]);
});

test('Wave 19B-Fix M1: host port reservations (RDP/custom), disabled port 0, strict base-10, ASCII duplicate share check, and 64 KiB cap', () => {
  // RDP 3389 and custom host ports collide.
  assert.equal(workstations.isHostReservedPort(3389), true);
  const customRes = workstations.resolveHostPortReservations({
    host_base_port: 50000,
    dsu_server_port: 26760,
    webrtc_port: 52000,
  });
  assert.equal(workstations.isHostReservedPort(49995, customRes), true);
  assert.equal(workstations.isHostReservedPort(50021, customRes), true);
  assert.equal(workstations.isHostReservedPort(26760, customRes), true);
  assert.equal(workstations.isHostReservedPort(52000, customRes), true);
  assert.equal(workstations.isHostReservedPort(3389, customRes), true);
  assert.equal(workstations.isHostReservedPort(55421, customRes), false);

  // Disabled port 0 is preserved through clone, serialize, and disabled validation; blocked on enable.
  const disabledPort0 = { ...workstations.DEFAULT_WORKSTATION_PROVISIONING, enabled: false, port: 0 };
  assert.equal(workstations.cloneProvisioning(disabledPort0).port, 0);
  assert.equal(workstations.serializeProvisioning(disabledPort0).port, 0);
  assert.equal(workstations.validateProvisioning(disabledPort0, { targetEnabled: false }).valid, true);
  assert.equal(workstations.validateProvisioning(disabledPort0, { targetEnabled: true }).valid, false);

  // Strict base-10 port parsing rejects suffixes and scientific notation.
  assert.equal(workstations.parseStrictPort('55421'), 55421);
  assert.equal(workstations.parseStrictPort('0'), 0);
  assert.equal(workstations.parseStrictPort('55421abc'), null);
  assert.equal(workstations.parseStrictPort('1e4'), null);
  assert.equal(workstations.parseStrictPort('55421.5'), null);

  // ASCII case-insensitive duplicate share check (matches Rust to_ascii_lowercase).
  const dupAscii = workstations.validateProvisioning({
    ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
    shared_folders: [
      { id: 1, name: 'Projects', path: 'C:\\Users\\Alex\\P1', read_only: true },
      { id: 2, name: 'PROJECTS', path: 'C:\\Users\\Alex\\P2', read_only: true },
    ],
  });
  assert.equal(dupAscii.valid, false);
  assert.match(dupAscii.sharedFolderErrors[2].name, /already listed/);

  // Non-ASCII case folding differs from ASCII: Turkish dotted 'İ' != ASCII 'i' under Rust to_ascii_lowercase.
  assert.notEqual(workstations.toAsciiLowerCase('İ'), workstations.toAsciiLowerCase('i'));

  // 64 KiB serialized policy cap (each path <= 1024B and name <= 128B, total JSON > 65,536 bytes).
  const hugeApps = Array.from({ length: 32 }, (_, idx) => ({
    id: idx + 1,
    name: `ApplicationName_${String(idx).padStart(2, '0')}_${'N'.repeat(100)}`,
    path: `C:\\${'a'.repeat(240)}\\${'b'.repeat(240)}\\${'c'.repeat(240)}\\${'d'.repeat(240)}\\app${idx}.exe`,
  }));
  const hugeFolders = Array.from({ length: 32 }, (_, idx) => ({
    id: idx + 1,
    name: `SharedFolderName_${String(idx).padStart(2, '0')}_${'F'.repeat(100)}`,
    path: `C:\\${'f'.repeat(240)}\\${'g'.repeat(240)}\\${'h'.repeat(240)}\\${'j'.repeat(240)}\\dir${idx}`,
    read_only: true,
  }));
  const capRes = workstations.validateProvisioning({
    ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
    applications: hugeApps,
    shared_folders: hugeFolders,
  });
  assert.equal(capRes.valid, false);
  assert.match(capRes.policySize, /64 KiB/);
});

test('Wave 19B-Fix M2, L1, L2, L3: optional checks do not block ready host, Toggle preserves disabled hint contrast, full-path preview & manual repair guidance', async () => {
  // M2: Pending 8.0 audio (mic deferred) on a ready host does NOT downgrade ReadinessPanel to "Review this PC's checks".
  const readyHtml = render(ReadinessPanel, {
    props: {
      enabled: true,
      setupState: 'ready',
      capabilities: { ...workstations.DEFAULT_WORKSTATION_CAPABILITIES, microphone: false },
      checks: [
        { id: 'windows', state: 'pass', title: 'Windows edition', detail: 'Windows 11 Pro.' },
        { id: 'audio', state: 'pending', title: 'Audio isolation', detail: 'Microphone input is off in 8.0.' },
      ],
    },
  }).body;
  assert.match(readyHtml, /Second desktop is ready/);
  assert.doesNotMatch(readyHtml, /Review this PC’s checks/);
  assert.match(readyHtml, /Optional/);
  assert.equal(workstations.isTransitionalSetupState('checking'), true);
  assert.equal(workstations.isTransitionalSetupState('starting'), true);
  assert.equal(workstations.isTransitionalSetupState('repairing'), true);
  assert.equal(workstations.isTransitionalSetupState('ready'), false);

  // L1: Toggle.svelte dims ONLY .track when disabled (not full wrapper opacity).
  const { readFileSync } = await import('node:fs');
  const toggleSource = readFileSync(new URL('./src/components/Toggle.svelte', import.meta.url), 'utf8');
  assert.match(toggleSource, /\.disabled\s+\.track\s*\{[^}]*opacity:\s*0\.55/);
  assert.doesNotMatch(toggleSource, /\.disabled\s*\{\s*opacity:/);

  // L2: SetupPanel renders full-value wrapping path preview for apps and shared folders.
  const longPath = 'C:\\Program Files\\VeryLongCompanyName\\WorkstationSuite\\SubDirectory\\TargetApp.exe';
  const longFolder = 'C:\\Users\\Developer\\Documents\\VeryLongSharedWorkspaceDirectory\\Reports';
  const setupHtml = render(SetupPanel, {
    props: {
      saved: workstations.DEFAULT_WORKSTATION_PROVISIONING,
      draft: {
        ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
        applications: [{ id: 1, name: 'Target', path: longPath }],
        shared_folders: [{ id: 1, name: 'Reports', path: longFolder, read_only: true }],
      },
      checks: [],
      open: true,
      onsave: () => {},
      onreset: () => {},
    },
  }).body;
  assert.match(setupHtml, /full-path-preview/);
  assert.ok(setupHtml.includes(longPath), 'full executable path preview must be rendered');
  assert.ok(setupHtml.includes(longFolder), 'full shared folder path preview must be rendered');

  // L3: Action-specific manual repair guidance (never says Windows Settings for configure_applications).
  const appGuidance = workstations.manualRepairGuidance({
    id: 'configure_applications',
    label: 'Configure approved applications',
    summary: 'Add at least one approved app.',
    automated: false,
  });
  assert.equal(appGuidance.opensSetup, true);
  assert.equal(appGuidance.actionLabel, 'Open setup');
  assert.doesNotMatch(appGuidance.note, /Windows Settings/i);

  const rdpGuidance = workstations.manualRepairGuidance({
    id: 'verify_rdp_listener',
    label: 'Verify RDP listener',
    summary: 'Enable TermService.',
    automated: false,
  });
  assert.equal(rdpGuidance.opensSetup, false);
  assert.equal(rdpGuidance.actionLabel, 'Re-check PC');
  assert.match(rdpGuidance.note, /Remote Desktop/i);

  // Rubylight ships no playback device of its own, so the guidance names the one Work accepts.
  const audioGuidance = workstations.manualRepairGuidance({
    id: 'configure_virtual_audio',
    label: 'Configure isolated virtual audio',
    summary: 'Choose a device.',
    automated: false,
  });
  assert.match(audioGuidance.note, /Steam Streaming Speakers/);
  assert.doesNotMatch(audioGuidance.note, /Rubylight’s virtual audio/);
});

test('Wave 19B-Fix2 H12, M1, M2, L2: monotonic module-level ID floor, custom host_base_port + reserved_ports collisions, bounded poll backoff, and composer previews', async (t) => {
  t.after(() => workstations.resetProvisioningIdHighWater());

  // H12: Module-level ID high-water floor survives SetupPanel remounts and never reuses removed IDs.
  workstations.resetProvisioningIdHighWater();
  assert.equal(workstations.observeProvisioningIds('applications', [{ id: 1 }, { id: 2 }]), 2);
  // Simulate removing ID 2 and remounting SetupPanel with only ID 1 remaining:
  assert.equal(workstations.allocateProvisioningId('applications', [{ id: 1 }]), 3, 'must never reuse removed app ID 2 after remount');
  assert.equal(workstations.allocateProvisioningId('applications', [{ id: 1 }]), 4);
  assert.equal(workstations.observeProvisioningIds('shared_folders', [{ id: 5 }]), 5);
  assert.equal(workstations.allocateProvisioningId('shared_folders', []), 6, 'must never reuse removed folder ID 5 after remount');

  // M1: Custom host_base_port: 49000 + reserved_ports: [3389, 26760, 50000] parsed from GET /api/workstations
  // detects collisions on 49002, 26760, 50000, and 3389 cleanly!
  const statusWithCustomPorts = workstations.normalizeStatus({
    enabled: false,
    checks: [],
    access: { revision: 1, profile: 'balanced', devices: [] },
    host_base_port: 49000,
    reserved_ports: [3389, 26760, 50000],
  });
  assert.ok(statusWithCustomPorts.port_reservations, 'normalizeStatus must resolve port_reservations from host_base_port + reserved_ports');
  const pr = statusWithCustomPorts.port_reservations;
  assert.equal(pr.basePort, 49000);
  assert.equal(pr.spanStart, 48995);
  assert.equal(pr.spanEnd, 49021);
  assert.equal(workstations.isHostReservedPort(49002, pr), true, '49002 falls in custom host_base_port span 48995..=49021');
  assert.equal(workstations.isHostReservedPort(26760, pr), true, '26760 is in reserved_ports');
  assert.equal(workstations.isHostReservedPort(50000, pr), true, '50000 is in reserved_ports');
  assert.equal(workstations.isHostReservedPort(3389, pr), true, '3389 is in reserved_ports');
  assert.equal(workstations.isHostReservedPort(55421, pr), false);
  assert.equal(workstations.isHostReservedPort(47990, pr), false, 'old default port 47990 is free when host_base_port moved to 49000');

  for (const blockedPort of [49002, 26760, 50000, 3389]) {
    const val = workstations.validateProvisioning(
      {
        ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
        enabled: true,
        port: blockedPort,
        applications: [{ id: 1, name: 'Code', path: 'C:\\Apps\\Code.exe' }],
      },
      { portReservations: pr, targetEnabled: true },
    );
    assert.equal(val.valid, false, `port ${blockedPort} must fail provisioning validation`);
    assert.ok(val.port, `port ${blockedPort} must surface inline port error`);
  }
  assert.match(workstations.formatReservedPortsHint(pr), /48995–49021/);
  assert.match(workstations.formatReservedPortsHint(pr), /26760, 50000/);

  // M2: Bounded retry backoff schedule for transitional status polling.
  assert.equal(workstations.transitionalPollDelayMs(0), 1500);
  assert.equal(workstations.transitionalPollDelayMs(1), 1500);
  assert.ok(workstations.transitionalPollDelayMs(2) > 1500);
  assert.ok(workstations.transitionalPollDelayMs(10) <= 10_000, 'retry backoff must stay bounded');

  // L2: SetupPanel.svelte renders wrapping full-value previews for BOTH new application and new folder composers.
  const { readFileSync } = await import('node:fs');
  const setupSource = readFileSync(new URL('./src/components/workstations/SetupPanel.svelte', import.meta.url), 'utf8');
  const snippet = (name) => setupSource.match(new RegExp(`\\{#snippet ${name}\\([\\s\\S]*?\\{/snippet\\}`))[0];
  assert.match(snippet('value'), /\{#if textWidth\(text\) > 18\}\s*<p class="full-value-preview"[\s\S]*?>\{text\}<\/p>/);
  assert.match(snippet('path'), /\{#if text\.trim\(\)\}\s*<p class="full-path-preview"[\s\S]*?><code>\{text\}<\/code>/);
  assert.match(setupSource, /render value\('new-app-name', 'Display name', newAppName,/);
  assert.match(setupSource, /'new-app', executableLabel, 'executable', newAppPath,/);
  assert.match(setupSource, /render value\('new-folder-name', 'Folder label', newFolderName,/);
  assert.match(setupSource, /'new-folder', 'Folder path', 'directory', newFolderPath,/);
});

test('additive agent summary stays absent for legacy hosts and renders live controls on ActiveSessionPanel', () => {
  const legacySession = workstations.normalizeSession({
    generation: 2,
    phase: 'active',
    presentation: 'desktop',
    controller: { id: 'c1', name: 'Work Laptop', role: 'controller', path: 'lan' },
    viewers: [],
    affected_apps: [],
  });
  assert.equal('agent' in legacySession, false);
  const legacyHtml = render(ActiveSessionPanel, {
    props: {
      session: legacySession,
      ondisconnectcontroller: () => {},
      onremoveviewer: () => {},
      onrevokeviewer: () => {},
      onemergencydisconnect: () => {},
      onrestart: () => {},
      onend: () => {},
    },
  }).body;
  assert.doesNotMatch(legacyHtml, /AI Agent Active|AI Agent Paused|Pause agent/);

  const actions = Array.from({ length: 7 }, (_, i) => ({
    timestamp_ms: 1734360000000 + i * 1000,
    tool: `tool_${i}`,
    summary: `Action ${i}`,
    outcome: 'ok',
  }));
  const withAgent = workstations.normalizeSession({
    generation: 3,
    phase: 'active',
    presentation: 'desktop',
    controller: { id: 'c1', name: 'Work Laptop', role: 'controller', path: 'lan' },
    viewers: [],
    affected_apps: [],
    agent: {
      active: true,
      paused: false,
      hotkey: 'Ctrl+Alt+Shift+P',
      takeover_hotkey_registered: true,
      recent_actions: actions,
    },
  });
  assert.equal(withAgent.agent.active, true);
  assert.equal(withAgent.agent.hotkey, 'Ctrl+Alt+Shift+P');
  assert.equal(withAgent.agent.takeover_hotkey_registered, true);
  assert.equal(withAgent.agent.recent_actions.length, 7);

  const overview = workstations.extractWorkstationOverview({
    host_name: 'PC',
    workstation: {
      enabled: true,
      readiness: 'ready',
      phase: 'active',
      agent: {
        active: true,
        paused: false,
        hotkey: 'Ctrl+Alt+Shift+P',
        takeover_hotkey_registered: true,
        recent_actions: actions,
      },
    },
  });
  assert.equal(overview.agent.active, true);
  assert.equal(overview.agent.hotkey, 'Ctrl+Alt+Shift+P');
  assert.equal(overview.agent.takeover_hotkey_registered, true);
  const live = { workstation: { enabled: true, readiness: 'ready', port: 48591 } };
  assert.equal(workstations.extractWorkstationOverview(live).port, undefined);
  assert.equal(workstations.workBrowserUrl(workstations.extractWorkstationOverview(null, live).port), 'https://localhost:48591/work/');
  for (const bad of [0, -1, 65536, '48591']) assert.equal(workstations.workBrowserUrl(bad), undefined);

  const activeHtml = render(ActiveSessionPanel, {
    props: {
      session: withAgent,
      ondisconnectcontroller: () => {},
      onremoveviewer: () => {},
      onrevokeviewer: () => {},
      onemergencydisconnect: () => {},
      onrestart: () => {},
      onend: () => {},
      onpauseagent: () => {},
      ontakeoveragent: () => {},
    },
  }).body;
  assert.match(activeHtml, /AI Agent Active/);
  assert.match(activeHtml, /Ctrl\+Alt\+Shift\+P/);
  assert.match(activeHtml, /Pause agent/);
  assert.match(activeHtml, /Take over/);
  assert.match(activeHtml, /Recent agent actions \(5\)/);
  assert.doesNotMatch(activeHtml, /Action 0|Action 1/);
  assert.match(activeHtml, /Action 2/);
  assert.match(activeHtml, /Action 6/);

  const unregisteredHtml = render(ActiveSessionPanel, {
    props: {
      session: {
        ...withAgent,
        agent: { ...withAgent.agent, takeover_hotkey_registered: false },
      },
      ondisconnectcontroller: () => {},
      onremoveviewer: () => {},
      onrevokeviewer: () => {},
      onemergencydisconnect: () => {},
      onrestart: () => {},
      onend: () => {},
      onpauseagent: () => {},
      ontakeoveragent: () => {},
    },
  }).body;
  assert.doesNotMatch(unregisteredHtml, /Ctrl\+Alt\+Shift\+P/);
  assert.match(unregisteredHtml, /Use Pause agent or Take over/);
});

test('Workstations page renders standalone MCP agent fallback controls when Work session is null or idle', () => {
  const actions = Array.from({ length: 6 }, (_, i) => ({
    timestamp_ms: 1734360000000 + i * 1000,
    tool: `mcp_tool_${i}`,
    summary: `Standalone action ${i}`,
    outcome: 'ok',
  }));
  const baseStatus = {
    enabled: false,
    setup_state: 'unconfigured',
    setup_message: 'Work is off.',
    checks: [],
    access: { revision: 1, profile: 'balanced', devices: [] },
    session: null,
  };

  // Legacy/no-agent status preserves absence of agent field and renders no AI Agent panel.
  const noAgentStatus = workstations.normalizeStatus(baseStatus);
  assert.equal('agent' in noAgentStatus, false);
  const noAgentHtml = render(WorkstationsPage, { props: { initialStatus: noAgentStatus } }).body;
  assert.doesNotMatch(noAgentHtml, /AI Agent Active|AI Agent Requesting Approval|Pause agent|Take over/);

  // 1. Active MCP agent with session: null (unconfigured Work) and hotkey registered = true.
  const activeRegisteredStatus = workstations.normalizeStatus({
    ...baseStatus,
    agent: {
      active: true,
      paused: false,
      awaiting_approval: false,
      killed: false,
      hotkey: 'Ctrl+Alt+Shift+K',
      takeover_hotkey_registered: true,
      recent_actions: actions,
    },
  });
  assert.equal(activeRegisteredStatus.agent?.active, true);
  assert.equal(activeRegisteredStatus.agent?.takeover_hotkey_registered, true);
  const activeRegisteredHtml = render(WorkstationsPage, {
    props: { initialStatus: activeRegisteredStatus },
  }).body;
  assert.doesNotMatch(activeRegisteredHtml, /Active second desktop session/);
  assert.match(activeRegisteredHtml, /AI Agent Active/);
  assert.match(activeRegisteredHtml, /Ctrl\+Alt\+Shift\+K/);
  assert.match(activeRegisteredHtml, /Pause agent/);
  assert.match(activeRegisteredHtml, /Take over/);
  assert.match(activeRegisteredHtml, /Recent agent actions \(5\)/);
  assert.doesNotMatch(activeRegisteredHtml, /Standalone action 0/);
  assert.match(activeRegisteredHtml, /Standalone action 5/);

  // 2. Active MCP agent with session: null and hotkey collision (takeover_hotkey_registered: false).
  const activeUnregisteredStatus = workstations.normalizeStatus({
    ...baseStatus,
    agent: {
      active: true,
      paused: false,
      awaiting_approval: false,
      killed: false,
      hotkey: 'Ctrl+Alt+Shift+K',
      takeover_hotkey_registered: false,
      recent_actions: actions,
    },
  });
  const activeUnregisteredHtml = render(WorkstationsPage, {
    props: { initialStatus: activeUnregisteredStatus },
  }).body;
  assert.match(activeUnregisteredHtml, /AI Agent Active/);
  assert.doesNotMatch(activeUnregisteredHtml, /Ctrl\+Alt\+Shift\+K/);
  assert.match(activeUnregisteredHtml, /Use Pause agent or Take over at any time to take over control\./);
  assert.match(activeUnregisteredHtml, /Pause agent/);
  assert.match(activeUnregisteredHtml, /Take over/);

  // 3. Awaiting approval MCP agent with session: null -> Approve and Deny buttons render standalone
  //    when pending_request_id is present; missing pending_request_id hides Approve (fail closed).
  const awaitingApprovalStatus = workstations.normalizeStatus({
    ...baseStatus,
    agent: {
      active: false,
      paused: false,
      awaiting_approval: true,
      pending_request_id: 'req-standalone-1',
      killed: false,
      hotkey: 'Ctrl+Alt+Esc',
      takeover_hotkey_registered: false,
      recent_actions: [],
    },
  });
  assert.equal(awaitingApprovalStatus.agent?.awaiting_approval, true);
  assert.equal(awaitingApprovalStatus.agent?.pending_request_id, 'req-standalone-1');
  const approvalHtml = render(WorkstationsPage, {
    props: { initialStatus: awaitingApprovalStatus },
  }).body;
  assert.match(approvalHtml, /AI Agent Requesting Approval/);
  assert.match(approvalHtml, /Use the separate display/);
  assert.match(approvalHtml, /open files or send messages/);
  assert.match(approvalHtml, /Pictures may go to its provider/);
  assert.match(approvalHtml, />Approve</);
  assert.match(approvalHtml, />Deny</);
  assert.doesNotMatch(approvalHtml, /Pause agent/);

  const awaitingWithoutIdStatus = workstations.normalizeStatus({
    ...baseStatus,
    agent: {
      active: false,
      paused: false,
      awaiting_approval: true,
      killed: false,
      hotkey: 'Ctrl+Alt+Esc',
      takeover_hotkey_registered: false,
      recent_actions: [],
    },
  });
  const missingIdHtml = render(WorkstationsPage, {
    props: { initialStatus: awaitingWithoutIdStatus },
  }).body;
  assert.doesNotMatch(missingIdHtml, />Approve</);
  assert.match(missingIdHtml, />Deny</);

  // 4. Paused & Killed states when Work session is idle (phase: 'idle', not null).
  const idlePausedStatus = workstations.normalizeStatus({
    ...baseStatus,
    enabled: true,
    setup_state: 'ready',
    session: {
      generation: 1,
      phase: 'idle',
      presentation: 'desktop',
      controller: null,
      viewers: [],
      affected_apps: [],
    },
    agent: {
      active: false,
      paused: true,
      awaiting_approval: false,
      killed: false,
      hotkey: 'Ctrl+Alt+Esc',
      takeover_hotkey_registered: false,
      recent_actions: [],
    },
  });
  const pausedHtml = render(WorkstationsPage, { props: { initialStatus: idlePausedStatus } }).body;
  assert.match(pausedHtml, /AI Agent Paused/);
  assert.match(pausedHtml, /Agent input is paused\. Use Take over to end control and release any held inputs\./);
  assert.match(pausedHtml, /Take over/);
  assert.doesNotMatch(pausedHtml, /Pause agent/);

  const killedHtml = render(AgentControlPanel, {
    props: {
      agent: {
        active: false,
        paused: false,
        awaiting_approval: false,
        killed: true,
        hotkey: 'Ctrl+Alt+Esc',
        takeover_hotkey_registered: false,
        recent_actions: [],
      },
      onpauseagent: () => {},
      ontakeoveragent: () => {},
      onapproveagent: () => {},
      ondenyagent: () => {},
    },
  }).body;
  assert.match(killedHtml, /AI Agent Stopped/);
  assert.match(killedHtml, /Emergency takeover engaged\. Held inputs were released\./);
  assert.doesNotMatch(killedHtml, /Take over/);

  // 5. When an active Work session exists, AgentControlPanel renders once inside ActiveSessionPanel (no duplicate).
  const withActiveSession = workstations.normalizeStatus({
    ...baseStatus,
    enabled: true,
    setup_state: 'ready',
    session: {
      generation: 4,
      phase: 'active',
      presentation: 'desktop',
      controller: { id: 'c1', name: 'Work Laptop', role: 'controller', path: 'lan' },
      viewers: [],
      affected_apps: [],
    },
    agent: {
      active: true,
      paused: false,
      hotkey: 'Ctrl+Alt+Shift+K',
      takeover_hotkey_registered: true,
      recent_actions: [],
    },
  });
  const withSessionHtml = render(WorkstationsPage, { props: { initialStatus: withActiveSession } }).body;
  assert.match(withSessionHtml, /Active second desktop session/);
  assert.equal((withSessionHtml.match(/AI Agent Active/g) ?? []).length, 2); // aria-label + h3 for ONE panel
});

test('Workstations.svelte delegates agent actions to api.workstations.agentAction with 401/CSRF retry and allows emergency actions while stale', async (t) => {
  const pageSrc = readFileSync(new URL('./src/pages/Workstations.svelte', import.meta.url), 'utf8');
  assert.match(pageSrc, /api\.workstations\.agentAction\(action,\s*requestId\)/);
  assert.match(pageSrc, /\{#key activeApproveRequestId\}/);
  assert.match(pageSrc, /boundRequestId = untrack\(\(\) => activeApproveRequestId\)/);
  assert.match(pageSrc, /onapproveagent=\{boundRequestId \? \(\) => handleApproveAgent\(boundRequestId\) : undefined\}/);
  assert.match(pageSrc, /async function handleApproveAgent\(boundRequestId:\s*string\)/);
  assert.match(pageSrc, /activeAgent\.pending_request_id\?\.trim\(\)\s*!==\s*requestId/);
  assert.doesNotMatch(pageSrc, /fetchAgentCsrf|parseLiveAgent|cachedCsrfToken|fetch\('\/api\/workstations'/);
  assert.match(pageSrc, /EMERGENCY_AGENT_ACTIONS/);
  assert.match(pageSrc, /activeAgent && \(!activeSession \|\| stale\)/);

  // AgentControlPanel with allowEmergency=true keeps emergency controls enabled while disabled/stale,
  // while Approve and Reset remain locked.
  const staleActiveHtml = render(AgentControlPanel, {
    props: {
      agent: {
        active: true,
        paused: false,
        awaiting_approval: false,
        killed: false,
        hotkey: 'Ctrl+Alt+Esc',
        takeover_hotkey_registered: true,
        recent_actions: [],
      },
      disabled: true,
      allowEmergency: true,
      onpauseagent: () => {},
      ontakeoveragent: () => {},
    },
  }).body;
  assert.match(staleActiveHtml, /<button[^>]*>(?:(?!<\/button>)[\s\S])*?Pause agent(?:(?!<\/button>)[\s\S])*?<\/button>/);
  assert.doesNotMatch(staleActiveHtml, /<button[^>]*disabled[^>]*>(?:(?!<\/button>)[\s\S])*?Pause agent/);
  assert.doesNotMatch(staleActiveHtml, /<button[^>]*disabled[^>]*>(?:(?!<\/button>)[\s\S])*?Take over/);

  const staleApprovalHtml = render(AgentControlPanel, {
    props: {
      agent: {
        active: false,
        paused: false,
        awaiting_approval: true,
        killed: false,
        hotkey: 'Ctrl+Alt+Esc',
        takeover_hotkey_registered: true,
        recent_actions: [],
      },
      disabled: true,
      allowEmergency: true,
      onapproveagent: () => {},
      ondenyagent: () => {},
    },
  }).body;
  assert.match(staleApprovalHtml, /<button[^>]*disabled[^>]*>(?:(?!<\/button>)[\s\S])*?Approve/);
  assert.doesNotMatch(staleApprovalHtml, /<button[^>]*disabled[^>]*>(?:(?!<\/button>)[\s\S])*?Deny/);

  // api.workstations.agentAction automatically refreshes expired 401 session + CSRF and normalizes reply.
  const fetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = fetch; setCsrfToken(''); });
  setCsrfToken('stale-csrf');
  let postAttempts = 0;
  let refreshed = 0;
  globalThis.fetch = async (input, init = {}) => {
    const url = String(input);
    if (url === '/api/auth/refresh') {
      refreshed += 1;
      return new Response(JSON.stringify({ csrf_token: 'fresh-csrf' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url === '/api/workstations' && init.method === 'POST') {
      postAttempts += 1;
      if (postAttempts === 1) {
        return new Response(JSON.stringify({ error: 'Expired' }), { status: 401 });
      }
      assert.equal(init.headers['X-CSRF-Token'], 'fresh-csrf');
      return new Response(
        JSON.stringify({
          agent: {
            active: false,
            paused: false,
            awaiting_approval: false,
            killed: true,
            hotkey: 'Ctrl+Alt+Esc',
            takeover_hotkey_registered: true,
            recent_actions: [],
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    return new Response('unexpected', { status: 500 });
  };
  const reply = await api.workstations.agentAction('takeover_agent');
  assert.equal(refreshed, 1);
  assert.equal(postAttempts, 2);
  assert.equal(reply.agent?.killed, true);
  assert.equal(reply.agent?.takeover_hotkey_registered, true);

  // approve_agent sends bound request_id and normalizes pending_request_id only while awaiting approval.
  let capturedApproveBody = null;
  globalThis.fetch = async (input, init = {}) => {
    if (String(input) === '/api/workstations' && init.method === 'POST') {
      capturedApproveBody = JSON.parse(String(init.body));
      return new Response(
        JSON.stringify({
          agent: {
            active: true,
            paused: false,
            awaiting_approval: false,
            pending_request_id: 'req-stale',
            killed: false,
            hotkey: 'Ctrl+Alt+Esc',
            recent_actions: [],
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    return new Response('unexpected', { status: 500 });
  };
  const approved = await api.workstations.agentAction('approve_agent', 'req-7');
  assert.deepEqual(capturedApproveBody, { action: 'approve_agent', request_id: 'req-7' });
  assert.equal(approved.agent?.active, true);
  assert.equal(approved.agent?.pending_request_id, undefined);
});

test('Workstations and ActiveSessionPanel remount Approve button across pending_request_id changes and send exact bound requestId', async (t) => {
  const { doc, MiniElement } = installMiniDom(t);

  function compileClientSvelte(relPath, importMap) {
    const raw = readFileSync(new URL(relPath, import.meta.url), 'utf8');
    let code = compile(raw, { filename: relPath, generate: 'client' }).js.code;
    for (const [spec, target] of Object.entries(importMap)) {
      code = code.replaceAll(`'${spec}'`, JSON.stringify(target)).replaceAll(`"${spec}"`, JSON.stringify(target));
    }
    return `data:text/javascript;base64,${Buffer.from(code).toString('base64')}`;
  }

  const internalUrl = new URL('./node_modules/svelte/src/internal/client/index.js', import.meta.url).href;
  const discloseUrl = new URL('./node_modules/svelte/src/internal/disclose-version.js', import.meta.url).href;
  const svelteUrl = new URL('./node_modules/svelte/src/index-client.js', import.meta.url).href;
  const noopUrl = `data:text/javascript;base64,${Buffer.from('export default function Noop() {}').toString('base64')}`;
  const wsLibStubUrl = `data:text/javascript;base64,${Buffer.from(
    'export const activityPathMeta = () => null; export const formatActivityTime = () => ({ label: "12:00", iso: "" }); export const presentationLabel = () => "Desktop"; export const sessionPhaseLabel = () => "Active"; export const sessionPhasePill = () => "ready";',
  ).toString('base64')}`;
  const baseMap = {
    'svelte/internal/client': internalUrl,
    'svelte/internal/disclose-version': discloseUrl,
    svelte: svelteUrl,
  };
  const buttonUrl = compileClientSvelte('./src/components/Button.svelte', {
    ...baseMap,
    './Icon.svelte': noopUrl,
    '../lib/router.svelte': `data:text/javascript;base64,${Buffer.from('export function link() {}').toString('base64')}`,
  });
  const agentPanelUrl = compileClientSvelte('./src/components/workstations/AgentControlPanel.svelte', {
    ...baseMap,
    '../Button.svelte': buttonUrl,
    '../../lib/assistant': 'data:text/javascript,export const hotkey = chord => chord;',
    '../../lib/workstations': wsLibStubUrl,
  });
  const activePanelUrl = compileClientSvelte('./src/components/workstations/ActiveSessionPanel.svelte', {
    ...baseMap,
    '../Badge.svelte': noopUrl,
    '../Banner.svelte': noopUrl,
    '../Button.svelte': buttonUrl,
    '../Dialog.svelte': noopUrl,
    '../StatusPill.svelte': noopUrl,
    './AgentControlPanel.svelte': agentPanelUrl,
    '../../lib/platform': 'data:text/javascript,export const linuxHost = false;',
    '../../lib/workstations': wsLibStubUrl,
  });

  const { default: ClientActiveSessionPanel } = await import(activePanelUrl);
  const svelte = await import(svelteUrl);
  const $ = await import(internalUrl);

  // Wire ActiveSessionPanel.onapproveagent through Workstations.svelte's actual handleApproveAgent
  // directly into api.workstations.agentAction (with mocked fetch) to verify end-to-end binding.
  const pageSrc = readFileSync(new URL('./src/pages/Workstations.svelte', import.meta.url), 'utf8');
  const approveDecl = parse(pageSrc, { modern: true }).instance.content.body.find(
    (n) => n.type === 'FunctionDeclaration' && n.id?.name === 'handleApproveAgent',
  );
  assert.ok(approveDecl, 'handleApproveAgent found in Workstations.svelte');
  const approveJs = ts.transpileModule(pageSrc.slice(approveDecl.start, approveDecl.end), {
    compilerOptions: { target: ts.ScriptTarget.ES2022 },
  }).outputText;

  const postedBodies = [];
  const failures = [];
  const prevFetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = prevFetch; setCsrfToken(''); });
  setCsrfToken('csrf-live');
  globalThis.fetch = async (input, init = {}) => {
    if (String(input) === '/api/workstations' && init.method === 'POST') {
      const body = JSON.parse(String(init.body));
      postedBodies.push(body);
      return new Response(
        JSON.stringify({
          agent: { active: true, paused: false, awaiting_approval: false, killed: false, hotkey: 'Ctrl+Alt+Esc', recent_actions: [] },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    return new Response('unexpected', { status: 500 });
  };

  const state = $.proxy({
    agent: {
      active: false,
      paused: false,
      awaiting_approval: true,
      pending_request_id: 'req-a',
      hotkey: 'Ctrl+Alt+Esc',
      takeover_hotkey_registered: true,
      recent_actions: [],
    },
  });

  const runWorkstationsApprove = Function(
    'getActiveAgent',
    'saveFailed',
    'postAgentAction',
    `return async (boundRequestId) => {
       const activeAgent = getActiveAgent();
       ${approveJs}
       await handleApproveAgent(boundRequestId);
     };`,
  )(
    () => state.agent,
    (title, err) => failures.push({ title, message: err instanceof Error ? err.message : String(err) }),
    async (action, _busy, _label, _ok, requestId) => {
      await api.workstations.agentAction(action, requestId);
    },
  );

  const receivedIds = [];
  const host = new MiniElement('div');
  doc.body.appendChild(host);
  const inst = svelte.mount(ClientActiveSessionPanel, {
    target: host,
    props: {
      session: {
        generation: 2,
        phase: 'active',
        presentation: 'desktop',
        controller: null,
        viewers: [],
        affected_apps: [],
      },
      get agentOverride() { return state.agent; },
      ondisconnectcontroller: () => {},
      onremoveviewer: () => {},
      onrevokeviewer: () => {},
      onemergencydisconnect: () => {},
      onrestart: () => {},
      onend: () => {},
      onapproveagent: async (requestId) => {
        receivedIds.push(requestId);
        await runWorkstationsApprove(requestId);
      },
      ondenyagent: () => {},
    },
  });

  try {
    const findApproveBtn = () => host.querySelectorAll('button').find((b) => b.textContent.trim() === 'Approve');

    // 1. Clicking Approve for requester A sends { action: 'approve_agent', request_id: 'req-a' }.
    const btnA = findApproveBtn();
    assert.ok(btnA, 'Approve button renders when pending_request_id is req-a');
    btnA.click();
    await Promise.resolve();
    assert.deepEqual(receivedIds, ['req-a']);
    assert.deepEqual(postedBodies, [{ action: 'approve_agent', request_id: 'req-a' }]);

    // 2. Polling switches pending_request_id from req-a -> req-b: Approve DOM button MUST remount.
    state.agent = { ...state.agent, pending_request_id: 'req-b' };
    svelte.flushSync();
    const btnB = findApproveBtn();
    assert.ok(btnB, 'Approve button renders for replacement requester B');
    assert.notEqual(btnA, btnB, 'Approve DOM button must remount when pending_request_id changes');
    assert.equal(btnA.isConnected, false, 'old Approve button for req-a is detached, cancelling mid-click gesture');
    assert.equal(btnB.isConnected, true);

    // Clicking detached btnA never fires, and even programmatically invoking btnA's raw handler
    // STILL passes req-a (which handleApproveAgent rejects without approving req-b!).
    btnA.click();
    await Promise.resolve();
    assert.deepEqual(receivedIds, ['req-a']);
    const eventsSym = Object.getOwnPropertySymbols(btnA).find((s) => s.description === 'events');
    assert.ok(eventsSym && typeof btnA[eventsSym]?.click === 'function');
    btnA[eventsSym].click();
    await Promise.resolve();
    assert.deepEqual(receivedIds, ['req-a', 'req-a']);
    assert.deepEqual(postedBodies, [{ action: 'approve_agent', request_id: 'req-a' }]);
    assert.equal(failures.length, 1);
    assert.match(failures[0].message, /changed before confirmation/i);

    // 3. Clicking live btnB approves req-b via api.workstations.agentAction.
    btnB.click();
    await Promise.resolve();
    assert.deepEqual(receivedIds, ['req-a', 'req-a', 'req-b']);
    assert.deepEqual(postedBodies, [
      { action: 'approve_agent', request_id: 'req-a' },
      { action: 'approve_agent', request_id: 'req-b' },
    ]);

    // 4. Clearing pending_request_id removes the Approve button while keeping Deny mounted.
    state.agent = { ...state.agent, pending_request_id: '' };
    svelte.flushSync();
    assert.equal(findApproveBtn(), undefined);
    assert.ok(host.querySelectorAll('button').find((b) => b.textContent.trim() === 'Deny'));
  } finally {
    svelte.unmount(inst);
  }
});

// The rows as the host sends them. It leaves those pending that only a start of Work can answer.
const waiting = [
  { id: 'windows', state: 'pass', title: 'Windows build', detail: 'Windows Pro, build 26100.' },
  { id: 'encoder', state: 'pass', title: 'Hardware encoding', detail: 'AMD AMF passed the host’s codec probe.' },
  { id: 'playback', state: 'pending', title: 'Playback only', detail: 'A separate output is there.' },
  { id: 'controllers', state: 'pending', title: 'Background game controllers', detail: 'No controller was found.' },
  { id: 'isolation', state: 'pending', title: 'Display and input isolation', detail: 'Work gets its own screen.' },
  { id: 'clipboard', state: 'pending', title: 'Clipboard privacy', detail: 'History and sync are off.' },
];
const withRow = (id, change) => waiting.map((row) => (row.id === id ? { ...row, ...change } : row));
const windowsOnly = { ...workstations.DEFAULT_WORKSTATION_CAPABILITIES, microphone: true };
const readiness = (props) => render(ReadinessPanel, { props: { checks: waiting, capabilities: windowsOnly, ...props } }).body;
const setupOf = (props) => render(SetupPanel, {
  props: {
    saved: workstations.DEFAULT_WORKSTATION_PROVISIONING,
    draft: { ...workstations.cloneProvisioning(workstations.DEFAULT_WORKSTATION_PROVISIONING), applications: [{ id: 1, name: 'Code', path: 'C:\\Tools\\Code.exe' }] },
    checks: waiting, capabilities: windowsOnly, open: true, onsave: () => {}, onreset: () => {}, onrepair: () => {}, ...props,
  },
}).body;
const titles = (html) => [...html.matchAll(/<h3[^>]*>([^<]*?)\s*(?:<!--.*?-->)*\s*<span class="state/g)].map((row) => row[1].trim());

test('before Work has started, a check that only the start can answer says so and is no open task', () => {
  const setup = setupOf({ setupState: 'unconfigured' });
  assert.equal(setup.match(/Checked when you turn on the second desktop/g)?.length, 3);
  assert.equal(setup.match(/Checked when a background game starts/g)?.length, 1);
  assert.doesNotMatch(setup, /Pending|Not confirmed yet|Unknown/);
  // They come last and do not keep the first step open: the two that can pass by now did.
  assert.deepEqual(titles(setup).slice(0, 2), ['Windows build', 'Hardware encoding']);
  assert.match(setup, /2 of 2 passed/);
  assert.match(setup, /<button(?:(?!disabled)[^>])*>(?:(?!<\/button>)[\s\S])*?Enable &amp; verify second desktop/);
  // Nor are they what the closed setup puts on top.
  const report = readiness({ setupState: 'unconfigured' });
  assert.doesNotMatch(report, /class="finding/);
  assert.match(report, /3 checked when you turn on the second desktop · 1 checked when a background game starts · 2 passed/);
});

test('the counts of the closed list say what its rows say', () => {
  for (const microphone of [true, false]) {
    const checks = [...waiting, { id: 'audio', state: 'pending', title: 'Isolated microphone', detail: 'Its own recording device.' }];
    const report = readiness({ setupState: 'ready', checks, capabilities: { ...windowsOnly, microphone } });
    const counts = report.match(/class="counts[^>]*>([^<]*)/)[1];
    assert.equal(/\d optional/.test(counts), / class="state[^>]*>Optional</.test(report), counts);
    assert.equal(/\d optional/.test(counts), !microphone);
    assert.match(counts, /1 checked when a background game starts/);
    // Together they are all rows but the one named on top.
    assert.equal(counts.match(/\d+/g).reduce((sum, n) => sum + Number(n), 0), checks.length - 1, counts);
  }
});

test('checks that wait for the start hide neither a blocked nor an unknown one', () => {
  for (const [state, label] of [['blocked', 'Blocked'], ['unknown', 'Unknown']]) {
    const checks = withRow('clipboard', { state });
    const setup = setupOf({ setupState: 'unconfigured', checks });
    assert.equal(titles(setup)[0], 'Clipboard privacy');
    assert.match(setup, /2 of 3 passed/);
    const lead = readiness({ setupState: 'unconfigured', checks }).split('<details')[0];
    assert.match(lead, /class="finding[\s\S]*Clipboard privacy/);
    assert.ok(lead.includes(label));
  }
});

test('a refused start never reads as one that nobody has tried', () => {
  const reason = 'Windows could not sign in to the child session.';
  const refused = { setupState: 'blocked', setupMessage: reason, checks: withRow('isolation', { state: 'blocked', detail: reason }) };
  const report = readiness(refused);
  assert.match(report, /Second desktop setup needs attention/);
  assert.ok(report.split('<details')[0].includes(reason));
  const setup = setupOf(refused);
  assert.equal(titles(setup)[0], 'Display and input isolation');
  assert.match(setup, /2 of 5 passed/);
  for (const html of [report, setup]) {
    assert.doesNotMatch(html, /when you turn on Work/);
    assert.match(html, /Not confirmed yet/);
  }
  assert.match(report, /2 not confirmed yet/);
  // Without a row to blame the reason stands alone, not above a check that merely waits.
  assert.doesNotMatch(readiness({ setupState: 'blocked', setupMessage: reason }), /class="finding/);
});

test('while Work starts, its checks are being made', () => {
  for (const setupState of ['checking', 'starting']) {
    assert.equal(setupOf({ setupState }).match(/Being checked/g)?.length, 3);
    const report = readiness({ setupState });
    assert.match(report, /3 being checked/);
    assert.doesNotMatch(report, /class="finding|when you turn on Work/);
  }
});

test('the way into the setup fits both a missing application and a saved one that has to change', () => {
  const { note } = workstations.manualRepairGuidance({ id: 'configure_applications', label: 'Review Work setup', automated: false });
  assert.match(note, /setup/);
  assert.doesNotMatch(note, /Add at least one/);
});

test('a blocked enabled setup can retry verification, and its repair is offered once, above the setup', async () => {
  const saved = {
    ...workstations.DEFAULT_WORKSTATION_PROVISIONING,
    enabled: true,
    applications: [{ id: 1, name: 'Code', path: 'C:\\Program Files\\VS Code\\Code.exe' }],
  };
  const repair = {
    id: 'disable_clipboard_sync',
    label: 'Turn off clipboard history and sync',
    summary: 'Turn off clipboard history and cloud sync for the signed-in Windows account.',
    automated: true,
  };
  const checks = [
    { id: 'windows', state: 'pass', title: 'Windows build', detail: 'Windows 11 Pro, build 26300.' },
    { id: 'provider', state: 'pass', title: 'Independent desktop', detail: 'The child session slot is free.' },
    {
      id: 'clipboard',
      state: 'blocked',
      title: 'Clipboard privacy',
      detail: 'Windows Clipboard history is turned on for this account.',
      repair,
    },
  ];

  // Blocked with no unsaved edits: primary button switches to enabled "Retry verification".
  const setup = (props) =>
    render(SetupPanel, {
      props: {
        saved,
        draft: workstations.cloneProvisioning(saved),
        checks,
        setupState: 'blocked',
        setupMessage: 'Windows Clipboard history is turned on for the signed-in account.',
        repair,
        open: true,
        onsave: () => {},
        onreset: () => {},
        onrepair: () => {},
        ...props,
      },
    }).body;
  const blockedHtml = setup();
  assert.match(blockedHtml, /Retry verification/);
  assert.doesNotMatch(
    blockedHtml,
    /<button[^>]*disabled[^>]*>(?:(?!<\/button>)[\s\S])*?Retry verification/,
  );
  assert.match(blockedHtml, /Clipboard privacy/);
  assert.doesNotMatch(blockedHtml, /Turn off clipboard history and sync/);
  // The list above names the clipboard too, and one button is enough.
  const listed = [{ id: 'clipboard', blocks: true, detail: 'Windows keeps a history.', action: { label: 'Switch it off', repair } }];
  assert.doesNotMatch(setup({ repair: null, obstacles: listed }), /Turn off clipboard history and sync/);
  // Without a top repair the check offers its own.
  assert.match(setup({ repair: null }), /<button[^>]*>(?:(?!<\/button>)[\s\S])*?Turn off clipboard history and sync/);
  // The page puts the readiness panel, with the same repair, right before the setup.
  const { readFileSync } = await import('node:fs');
  const page = readFileSync(new URL('./src/pages/Workstations.svelte', import.meta.url), 'utf8');
  assert.match(
    page,
    /<div class="mode">\s*<ReadinessPanel[\s\S]*?repair=\{status\.repair \?\? null\}[\s\S]*?onrepair=\{[\s\S]*?\/>\s*<SetupPanel[\s\S]*?repair=\{status\.repair \?\? null\}/,
  );

  // ReadinessPanel puts blocked Clipboard privacy at the top finding with Review repair.
  const readinessHtml = render(ReadinessPanel, {
    props: {
      checks,
      enabled: false,
      setupState: 'blocked',
      setupMessage: 'Windows Clipboard history is turned on for the signed-in account.',
      repair,
      onrepair: () => {},
    },
  }).body;
  assert.match(readinessHtml, /<div class="finding[^"]*">[\s\S]*?Clipboard privacy/);
  assert.match(readinessHtml, /Turn off clipboard history and sync/);
  assert.match(readinessHtml, /Review repair/);

  // Ready with no unsaved edits: nothing to save, so no button for it.
  const readyHtml = render(SetupPanel, {
    props: {
      saved,
      draft: workstations.cloneProvisioning(saved),
      checks: checks.map((c) => ({ ...c, state: 'pass', repair: undefined })),
      setupState: 'ready',
      setupMessage: 'The second desktop is ready.',
      open: true,
      onsave: () => {},
      onreset: () => {},
    },
  }).body;
  assert.doesNotMatch(readyHtml, /Save changes|Retry verification/);
  assert.match(readyHtml, /Turn off second desktop/);
});

test('Check again retains the base of a custom profile that another tab edited', () => {
  const base = { profile: 'custom', revision: 1, custom_profile: { cpu_percent: 30, max_fps: 60 }, devices: [] };
  const draft = { profile: true, idlePolicy: false, devices: [] };
  const next = { ...base, revision: 2, custom_profile: { ...base.custom_profile, max_fps: 90 } };
  assert.equal(workstations.accessDraftOutdated(base, next, draft), true);
  assert.equal(workstations.accessDraftOutdated(base, next, { ...draft, profile: false }), false);
  assert.equal(workstations.accessDraftOutdated(base, { ...base, revision: 2 }, draft), false);
});
