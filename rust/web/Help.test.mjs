import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { render } = await server.ssrLoadModule('svelte/server');
const { default: HostReadiness } = await server.ssrLoadModule('/src/components/overview/HostReadiness.svelte');

const source = name => readFile(new URL(`./src/${name}`, import.meta.url), 'utf8');

const inOrder = (page, order) => {
  const at = order.map((tag) => page.indexOf(tag));
  assert.ok(at.every((index) => index > 0), `${order}: ${at}`);
  assert.deepEqual([...at].sort((a, b) => a - b), at);
};

test('Help and Troubleshoot import no Updates, Power, Password or Sessions panel, nor the integrations', async () => {
  const pages = (await source('pages/Help.svelte')) + (await source('pages/Troubleshoot.svelte'));
  for (const panel of ['UpdatesPanel', 'PowerPanel', 'PasswordPanel', 'SessionsPanel', 'VulkanPanel', 'LimiterPanel']) {
    assert.doesNotMatch(pages, new RegExp(`import ${panel}\\b`), panel);
  }
});

test('Help is connecting, log findings and reporting a problem, and links to Troubleshoot', async () => {
  const help = await source('pages/Help.svelte');
  assert.match(help, /<PageHeader title="Help" subtitle="Connection, log findings and how to report a problem\.">/);
  assert.match(help, /<Button href="\/troubleshoot" icon="maintenance">Troubleshoot<\/Button>/);
  inOrder(help, ['<TimingReportPanel', '<SupportBundlePanel', '<ConnectionHelp', '<LogAnalysisPanel']);
  // Recovery is Troubleshoot's, and co-op's folder has its own home.
  for (const tag of ['<HostPanel', '<DisplaysPanel', '<WindowsSessionPanel', '<CoopHelpPanel', '<CrashPanel', '<NucleusFolder']) {
    assert.doesNotMatch(help, new RegExp(tag), tag);
  }
});

test('a report opens with what this PC knows filled in, in fields the form has', async () => {
  const { reportUrl } = await server.ssrLoadModule('/src/components/help/report.ts');
  const pc = { version: '8.4.0-beta.1', platform: 'windows', gpus: [{ name: 'AMD Radeon RX 7900 XT' }, { name: 'AMD Radeon RX 7900 XT' }, { name: 'AMD Radeon(TM) Graphics' }] };
  const url = new URL(reportUrl(pc));
  assert.equal(url.origin + url.pathname, 'https://github.com/RamazanKara/Rubylight/issues/new');
  assert.deepEqual(Object.fromEntries(url.searchParams), {
    template: 'bug-report.yml', version: '8.4.0-beta.1', pc: 'Windows, AMD Radeon RX 7900 XT, AMD Radeon(TM) Graphics',
  });
  // GitHub fills a field by its id and drops what the form doesn't have.
  const form = await readFile(new URL('../../.github/ISSUE_TEMPLATE/bug-report.yml', import.meta.url), 'utf8');
  for (const field of ['version', 'pc']) assert.match(form, new RegExp(`^    id: ${field}$`, 'm'), field);
  // Without the PC's answer the form still opens, and no name or address of the PC is ever in it.
  assert.equal(new URL(reportUrl(null)).search, '?template=bug-report.yml');
  assert.doesNotMatch(reportUrl({ ...pc, gpus: null, host_name: 'LIVINGROOM', pc_address: '192.168.6.20' }), /LIVINGROOM|192/);
  const { default: Panel } = await server.ssrLoadModule('/src/components/help/SupportBundlePanel.svelte');
  const { body } = render(Panel, { props: { metadata: pc } });
  assert.match(body, /<a class="button[^>]*href="https:\/\/github\.com\/RamazanKara\/Rubylight\/issues\/new\?[^>]*target="_blank"[^>]*rel="noreferrer"/);
  assert.match(body, /Download support bundle[\s\S]*Open a report/);
});

test('Troubleshoot holds the recovery Help had, in the order of the page map, under Advanced', async () => {
  const page = await source('pages/Troubleshoot.svelte');
  assert.match(page, /<PageHeader title="Troubleshoot" subtitle="Restart, displays, co-op, crash reports and settings backup\.">/);
  inOrder(page, ['<HostPanel', '<DisplaysPanel', '<WindowsSessionPanel', '<UsbipDoctorPanel', '<CoopHelpPanel', '<CrashPanel', '<BackupPanel']);
  assert.match(page, /<Panel title="Windows and drivers" flush>\s*<WindowsSessionPanel \/>\s*<UsbipDoctorPanel \/>\s*<CoopHelpPanel \/>\s*<\/Panel>/);
  assert.match(page, /<Panel title="Reports and backup" flush>\s*<CrashPanel \/>\s*<BackupPanel \/>\s*<\/Panel>/);
  // Each topic keeps the address links point at (the tray opens /troubleshoot#backup, the quick
  // switcher /troubleshoot#displays), on its own row so it adds no extra gap.
  for (const [panel, anchor] of [
    ['HostPanel', 'host'], ['DisplaysPanel', 'displays'], ['WindowsSessionPanel', 'windows-session'], ['UsbipDoctorPanel', 'usb'],
    ['CoopHelpPanel', 'coop'], ['CrashPanel', 'crashes'], ['BackupPanel', 'backup'],
  ]) {
    assert.match(await source(`components/maintenance/${panel}.svelte`), new RegExp(`<(?:Topic|Panel)\\s+id="${anchor}"`), anchor);
  }
  assert.doesNotMatch(page, /<div id="host"><\/div>/);
  assert.doesNotMatch(page, /<LogAnalysisPanel|moved/);
  const nav = await source('lib/navigation.ts');
  const advanced = nav.slice(nav.indexOf('export const advanced'));
  assert.match(advanced, /path: '\/troubleshoot',\s*label: 'Troubleshoot'/);
  assert.match(nav.slice(0, nav.indexOf('export const advanced')), /path: '\/help', label: 'Help'/);
  const app = await source('App.svelte');
  assert.match(app, /route\.path === '\/help'\) return 'Help';/);
  assert.match(app, /route\.path === '\/troubleshoot'\) return 'Troubleshoot';/);
});

test('Help draws this PC’s name and address with a copy button, and pairing one click away', async () => {
  const { default: ConnectionHelp } = await server.ssrLoadModule('/src/components/help/ConnectionHelp.svelte');
  const draw = (changes) =>
    render(ConnectionHelp, { props: { metadata: { host_name: 'Gaming PC', pc_address: '192.168.6.20', pc_addresses: ['192.168.6.20', '10.0.0.7'], paired_devices: 2, ...changes } } }).body;
  const out = draw({});
  assert.match(out, /Gaming PC/);
  assert.match(out, /192\.168\.6\.20/);
  assert.match(out, /Copy address/);
  assert.equal(out.match(/aria-label="Copy address"/g)?.length, 2);
  assert.match(out, /Other networks[\s\S]*10\.0\.0\.7/);
  assert.match(out, /href="\/devices\?pair=qr"/);
  assert.doesNotMatch(out, /class="button primary/);
  // Nothing paired yet: Pair a device is the page's main action.
  const fresh = draw({ paired_devices: 0, pc_addresses: ['192.168.6.20'] });
  assert.match(fresh, /None yet/);
  assert.match(fresh, /class="button primary sm[^"]*"[^>]*href="\/devices\?pair=qr"/);
  assert.doesNotMatch(fresh, /Other networks/);
  assert.match(render(ConnectionHelp, { props: { metadata: null } }).body, /Loading/);
});

test('the Vulkan HDR layer and RTSS live in a collapsed Integrations fold under Picture', async () => {
  const page = await source('pages/Settings.svelte');
  assert.match(page, /\.\.\.\(active\.id === 'picture' \? \[\{ name: INTEGRATIONS, settings: \[\] \}\] : \[\]\),/);
  const fold = page.match(/\{:else if item\.name === INTEGRATIONS\}([\s\S]*?)\{:else if/)?.[1] ?? '';
  assert.match(fold, /<Disclosure\s[^>]*title=\{name\}/);
  assert.match(fold, /open=\{integrationsOpen\}/);
  assert.match(page, /let integrationsOpen = \$state\(false\);/);
  assert.match(page, /const INTEGRATIONS = 'Integrations';/);
  assert.match(fold, /<VulkanPanel \/>/);
  assert.match(fold, /<LimiterPanel \/>/);
});

const metadata = {
  encoder_status: { state: 'ready', h264: true, hevc: true, av1: true, pyrowave: false },
  warnings: [],
  virtual_display: { capable: true, ready: true, reason: '' },
  capture_status: { virtual_display_configured: true, displays: [], error: null },
  audio_enabled: true,
  audio_sinks: [{ id: 'speakers', name: 'Speakers', description: '', adapter: '', default: true, virtual_sink: false }],
};
const readiness = (changes) =>
  render(HostReadiness, { props: { metadata: { ...metadata, ...changes }, error: null, checking: false, onrecheck: () => {} } }).body;

test('a failed readiness check makes Home show Needs attention with a link to Help', () => {
  const failed = readiness({
    encoder_status: { ...metadata.encoder_status, state: 'failed', h264: false, hevc: false, av1: false },
    warnings: [{ code: 'video_encoder', message: 'No video encoder available.' }],
  });
  assert.match(failed, /Needs attention/);
  assert.match(failed, /href="\/help"/);
  const ready = readiness({});
  assert.doesNotMatch(ready, /Needs attention|href="\/help"/);
  assert.match(ready, />Checks</);
});

test('the log Copy label is one flex item, so no gap doubles the space before "visible lines"', async () => {
  const logs = await source('pages/Logs.svelte');
  // The button shows "Copy"; its name and tooltip say what is copied.
  assert.match(logs, /title="Copy visible lines" onclick=\{copy\}>[\s\S]*?<span>Copy<span class="visually-hidden">\{" "\}visible lines<\/span><\/span>/);
  const view = await source('components/logs/LogView.svelte');
  assert.match(view, /\.placeholder \{[^}]*place-items: center;[^}]*min-height: 100%;/);
});

test('the Updates folds keep a 44 px target without pushing their neighbours apart', async () => {
  const updates = await source('components/maintenance/UpdatesPanel.svelte');
  assert.match(updates, /<Disclosure variant="inline" title="Schedule and release notes">/);
  assert.doesNotMatch(updates, /<details/);
  // A package manager's copy names its command; Scoop's is never sent to the release page.
  assert.match(updates, /\{#if updates\.installed_by\}[\s\S]*?<code>\{updates\.installed_by\.command\}<\/code>[\s\S]*?\{:else if available && !updates\.install_supported\}/);
  const disclosure = await source('components/Disclosure.svelte');
  assert.match(disclosure, /\.inline > summary \{[^}]*min-height: var\(--control-height\);\s*margin-block: calc\(\(20px - var\(--control-height\)\) \/ 2\);/);
});

test('Home offers a separate copy action for each address including an IPv6 port', async () => {
  const { default: ConnectHelp } = await server.ssrLoadModule('/src/components/overview/ConnectHelp.svelte');
  const addresses = ['192.0.2.1', '[2001:db8::1]:48589', '192.0.2.2'];
  const metadata = { pc_address: addresses[0], pc_addresses: addresses };
  const out = render(ConnectHelp, { props: { metadata } }).body;
  assert.equal(out.match(/aria-label="Copy address"/g)?.length, addresses.length);
  for (const address of addresses.slice(1)) assert.ok(out.includes('aria-label="' + address + '"'));
});
