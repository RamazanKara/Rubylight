import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

// Home's stream tip: what the card says, what its buttons send and how it reads to a screen reader.
globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { render } = await server.ssrLoadModule('svelte/server');
const { default: StreamTipCard } = await server.ssrLoadModule('/src/components/overview/StreamTipCard.svelte');
const i18n = await server.ssrLoadModule('/src/lib/i18n.ts');
const { mbps, tipChoices, tipNumbers, tipText } = await server.ssrLoadModule('/src/lib/stream-tip.ts');

const tip = {
  id: 'loss:80000kbps>55000kbps',
  device: 'Living room TV',
  missed: false,
  from_kbps: 80_000,
  to_kbps: 55_000,
  now: { streams: 5, minutes: 412, lossy: 48, troubled: 4 },
  other: null,
};
const back = {
  ...tip, id: `missed:${tip.id}`, missed: true, from_kbps: 55_000, to_kbps: 80_000,
  now: { streams: 3, minutes: 190, lossy: 44, troubled: 3 }, other: tip.now,
};
const html = (state) => render(StreamTipCard, { props: { initial: { status: true, tip: null, applied: null, ...state } } }).body;

test('the card says what happened and offers one change, No thanks and Why?', () => {
  const out = html({ tip });
  assert.match(out, /Pictures were lost in 4 of the last 5 streams at 80 Mbps to Living room TV\./);
  assert.match(out, /<section[^>]*aria-labelledby="stream-tip-title"/);
  assert.match(out, /<p role="status"/);
  assert.match(out, /aria-expanded="false"[^>]*>[\s\S]*?Why\?/);
  assert.deepEqual(tipChoices(tip), [
    { label: 'Try 55 Mbps', answer: 'accept' },
    { label: 'No thanks', answer: 'dismiss' },
  ]);
  for (const { label } of tipChoices(tip)) assert.ok(out.includes(label), label);
  assert.doesNotMatch(out, /Undo/);
});

test('a change that did not help offers the way back, and keeping it is an answer for good', () => {
  assert.equal(tipText(back), '55 Mbps did not bring what was expected on Living room TV. Go back to 80 Mbps?');
  assert.deepEqual(tipChoices(back), [
    { label: 'Go back to 80 Mbps', answer: 'accept' },
    { label: 'Keep 55 Mbps', answer: 'dismiss' },
  ]);
  assert.match(html({ tip: back }), /Go back to 80 Mbps/);
});

test('after the change the card offers OK and Undo, and without either there is no card', () => {
  const out = html({ applied: { device: 'Living room TV', kbps: 55_000 } });
  assert.match(out, /55 Mbps is set for Living room TV from the next stream\./);
  assert.match(out, /OK[\s\S]*Undo/);
  assert.doesNotMatch(out, /No thanks|Why\?/);
  assert.doesNotMatch(html({}), /<section|Stream tip/);
});

test('the numbers name both sides, and an unmeasured one claims no loss figure', () => {
  assert.deepEqual(tipNumbers(tip), ['80 Mbps · Streams: 5 · 412 min · Pictures lost in 4.8 % of the seconds']);
  assert.equal(tipNumbers(back).length, 2);
  assert.deepEqual(tipNumbers({ ...tip, now: { streams: 4, minutes: 60, troubled: 0 } }), ['80 Mbps · Streams: 4 · 60 min']);
  assert.equal(tipChoices({ ...tip, other: tip.now })[0].label, 'Switch to 55 Mbps');
  assert.equal(mbps(7_500), '7.5 Mbps');
});

test('its numbers get the decimal sign of the language', () => {
  i18n.useLanguage('de', { texts: {}, host: [] });
  try {
    assert.equal(mbps(7_500), '7,5 Mbps');
    assert.match(tipNumbers(tip)[0], /lost in 4,8 %/);
  } finally {
    i18n.useLanguage('en', null);
  }
});

test('a device name is text, never markup', () => {
  assert.doesNotMatch(html({ tip: { ...tip, device: '<img src=x>' } }), /<img/);
});
