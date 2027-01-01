import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';
globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { render } = await server.ssrLoadModule('svelte/server');
const { default: Panel } = await server.ssrLoadModule('/src/components/help/TimingReportPanel.svelte');
const page = (phase, consent=true, partial=0) => render(Panel, {props:{initial:phase ? [{
  stream:'private-id', handle:'18446744073709551614', phase, attachment:'18446744073709551614', consent, partial,
  available:true, elapsed_ms:42000, remaining_ms:1800000, bytes:1400000, host_only:true,
}] : []}}).body;
test('Help never arms a future stream or opens a prefilled issue', () => {
  assert.match(page(), /Start a stream to record timings/);
  assert.doesNotMatch(page(), /Start timing report/);
  assert.match(page('idle'), /Start timing report/);
  assert.match(page('recording'), /Stop timing report/);
  assert.match(page('recording'), /00:42/);
  assert.match(page('waiting'), /Save PC only/);
  assert.match(page('ready'), /Download report/);
  assert.match(page('ready'), /Kept for another 30 minutes/);
  assert.match(page('ready'), /timing-report.yml/);
  assert.match(page('ready',false,2), /PC only/);
  assert.doesNotMatch(page('ready'), /private-id|18446744073709551614|version=|pc=/);
  assert.match(page('failed'), /Retry/);
  assert.match(page('idle'), /30 minutes.*last 2 minutes/);
  assert.doesNotMatch(page('idle'), /8 MiB/);
});

test('a busy second stream never hides Stop for a running report', () => {
  const view = render(Panel, {props:{initial:[
    {stream:'one', phase:'ready', elapsed_ms:42000, remaining_ms:1800000, bytes:1400000},
    {stream:'two', phase:'recording', elapsed_ms:3000, remaining_ms:1797000},
  ]}}).body;
  assert.match(view, /Download report/);
  assert.match(view, /Stop timing report/);
});
