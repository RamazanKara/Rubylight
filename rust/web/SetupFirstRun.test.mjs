import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/setup');
globalThis.window = new EventTarget();
globalThis.history = {
  state: null,
  replaceState(_s, _t, url) { globalThis.location = new URL(String(url), 'http://localhost'); },
  pushState(_s, _t, url) { globalThis.location = new URL(String(url), 'http://localhost'); },
};
const server = await createTestServer();
const { render } = await server.ssrLoadModule('svelte/server');
const { formatCountdown, shouldOfferPairStep } = await server.ssrLoadModule('/src/pages/setup-flow.ts');
const { default: Setup } = await server.ssrLoadModule('/src/pages/Setup.svelte');
const { checkSession, session } = await server.ssrLoadModule('/src/lib/session.svelte.ts');
const { navigate, route } = await server.ssrLoadModule('/src/lib/router.svelte.ts');

test('shouldOfferPairStep offers Step 2 only when no device is paired yet and pairing is enabled', () => {
  assert.equal(shouldOfferPairStep(null), false);
  assert.equal(shouldOfferPairStep(undefined), false);
  assert.equal(shouldOfferPairStep({ paired_devices: 0, enable_pairing: true }), true);
  // Import or reinstall with existing paired devices goes straight to Home.
  assert.equal(shouldOfferPairStep({ paired_devices: 1, enable_pairing: true }), false);
  assert.equal(shouldOfferPairStep({ paired_devices: 3, enable_pairing: true }), false);
  // Pairing turned off goes straight to Home.
  assert.equal(shouldOfferPairStep({ paired_devices: 0, enable_pairing: false }), false);
});

test('formatCountdown formats QR validity time cleanly', () => {
  assert.equal(formatCountdown(180), '3:00');
  assert.equal(formatCountdown(179), '2:59');
  assert.equal(formatCountdown(5), '0:05');
  assert.equal(formatCountdown(0), '0:00');
  assert.equal(formatCountdown(-4), '0:00');
});

test('Setup renders Step 1 with the two step dots and account creation form', () => {
  const html = render(Setup).body;
  assert.match(html, /aria-label="Setup steps"/);
  assert.match(html, /aria-current="step"[^>]*><span class="dot[^"]*" aria-hidden="true">1<\/span><span>Password<\/span>/);
  assert.match(html, /<span class="dot[^"]*" aria-hidden="true">2<\/span><span>Pair device<\/span>/);
  assert.match(html, /Set up Rubylight/);
  assert.match(html, /Create account/);
});

test('Setup Step 2 keeps QR security, offers Copy link, Use PIN and Skip for now, and jumps straight to Home on pair', () => {
  const source = readFileSync(new URL('./src/pages/Setup.svelte', import.meta.url), 'utf8');
  assert.match(source, /Pair your first device/);
  assert.match(source, /label="Copy link"/);
  assert.match(source, />Use PIN</);
  assert.match(source, />Skip for now</);
  assert.match(source, /Waiting for your device/);
  assert.match(source, /Get Nightjar at/);
  // Security invariants: QR code is minted only after signed-in session, expires, and works once.
  assert.match(source, /session\.state !== 'signed-in'/);
  assert.match(source, /Works once, for <span class="num">\{countdown\}<\/span>\./);
  assert.match(source, /shouldOfferPairStep\(meta\)/);
  assert.match(source, /if \(!active \|\| !list\.length\) return;\s*refreshMetadata\(\)\.catch\(\(\) => \{\}\);\s*navigate\('\/', \{ replace: true \}\);/);
});

test('checkSession stays on /setup only when stayOnSetup is passed and otherwise redirects signed-in visits to Home', async () => {
  const realFetch = globalThis.fetch;
  const mockJson = (body) => new Response(JSON.stringify(body), { status: 200, headers: { 'content-type': 'application/json' } });
  globalThis.fetch = async (url) => {
    const path = String(url);
    if (path.startsWith('/api/auth/status')) return mockJson({ credentials_configured: true, authenticated: true });
    if (path.startsWith('/api/auth/session')) return mockJson({ status: true, csrf_token: 'tok' });
    if (path.startsWith('/api/metadata')) return mockJson({ paired_devices: 0, enable_pairing: true, pc_address: '192.168.1.20', pc_addresses: ['192.168.1.20'] });
    if (path.startsWith('/api/pin')) return mockJson({ pending: [] });
    if (path.startsWith('/api/sessions/status')) return mockJson({ active: [], app: null });
    return mockJson({});
  };
  try {
    navigate('/setup', { replace: true, force: true });
    assert.equal(route.path, '/setup');
    await checkSession({ stayOnSetup: true });
    assert.equal(session.state, 'signed-in');
    assert.equal(route.path, '/setup', 'stayOnSetup keeps Step 2 visible after account creation');

    await checkSession();
    assert.equal(route.path, '/', 'normal visit to /setup while signed in redirects to Home');
  } finally {
    globalThis.fetch = realFetch;
  }
});
