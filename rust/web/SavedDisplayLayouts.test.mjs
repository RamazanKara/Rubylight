import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { createTestServer } from './test-server.mjs';

// Named monitor arrangements: save the present layout, load into the draft after rechecking
// monitor ids, rename, delete, refuse partial loads and unusable displays, and keep confirm + undo.
globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
let server, render, lib, topo, Panel, Canvas;
before(async () => {
  server = await createTestServer();
  ({ render } = await server.ssrLoadModule('svelte/server'));
  lib = await server.ssrLoadModule('/src/components/devices/saved-layouts.ts');
  topo = await server.ssrLoadModule('/src/components/devices/display-topology.ts');
  ({ default: Panel } = await server.ssrLoadModule('/src/components/devices/SavedDisplayLayouts.svelte'));
  ({ default: Canvas } = await server.ssrLoadModule('/src/components/devices/DisplayTopologyCanvas.svelte'));
});
after(() => server?.close());

const source = name => readFileSync(new URL(`./src/components/${name}`, import.meta.url), 'utf8');
const display = (id, name, extra = {}) => ({
  device_id: `{d${id}}`,
  display_name: `\\\\.\\DISPLAY${id}`,
  friendly_name: name,
  hdr_supported: false,
  hdr_enabled: false,
  primary: false,
  x: 0,
  y: 0,
  width: 1920,
  height: 1080,
  refresh: 60,
  scale: 100,
  virtual: false,
  ...extra,
});

const deskAndTv = [
  display(1, 'Desk', { primary: true, x: 0, y: 0 }),
  display(2, 'TV', { x: 1920, y: 0 }),
];

test('saving snapshots the present arrangement and refuses empty or invalid displays', () => {
  const built = lib.buildSavedLayout('Work', deskAndTv, null, []);
  assert.equal(built.ok, true);
  assert.equal(built.layout.name, 'Work');
  assert.equal(built.layout.displays.length, 2);
  assert.deepEqual(
    built.layout.displays.map(d => [d.device_id, d.x, d.y, d.primary]),
    [
      ['{d1}', 0, 0, true],
      ['{d2}', 1920, 0, false],
    ],
  );

  // Duplicate name (case-insensitive) and blank name are refused.
  const dup = lib.buildSavedLayout('work', deskAndTv, null, [built.layout]);
  assert.equal(dup.ok, false);
  assert.match(dup.error, /Another layout/);
  assert.equal(lib.buildSavedLayout('   ', deskAndTv, null, []).ok, false);

  // Never an arrangement without a usable display.
  assert.equal(lib.buildSavedLayout('None', [], null, []).ok, false);
  assert.equal(lib.buildSavedLayout('Null', null, null, []).ok, false);
  const noSpatial = [display(1, 'Desk', { primary: true, x: undefined, y: undefined, width: 0, height: 0 })];
  assert.equal(lib.buildSavedLayout('Unusable', noSpatial, null, []).ok, false);
});

test('loading rechecks every display id and refuses missing, extra, or incompatible monitors without partial load', () => {
  const movieNight = {
    id: 'movie-night-1',
    name: 'Movie night',
    displays: [
      { device_id: '{d1}', display_name: '\\\\.\\DISPLAY1', label: 'Desk', x: 0, y: 0, width: 1920, height: 1080, primary: true },
      { device_id: '{d2}', display_name: '\\\\.\\DISPLAY2', label: 'TV', x: 0, y: -1080, width: 1920, height: 1080, primary: false },
    ],
  };

  // Happy path: all monitors match, returns normalized draft boxes (never rearranges on its own).
  const loaded = lib.resolveSavedLayout(movieNight, deskAndTv);
  assert.equal(loaded.ok, true);
  assert.deepEqual(
    loaded.boxes.map(b => [b.deviceId, b.x, b.y, b.primary]),
    [
      ['{d1}', 0, 0, true],
      ['{d2}', 0, -1080, false],
    ],
  );
  assert.equal(topo.validateBoxes(loaded.boxes), null);

  // Missing display 2 -> plain refusal matching approved wording, never a partial load.
  const missingOne = lib.resolveSavedLayout(movieNight, [deskAndTv[0]]);
  assert.equal(missingOne.ok, false);
  assert.equal(missingOne.error, 'Can’t load Movie night. Reconnect display 2 and try again.');

  // Both displays missing -> lists both missing displays.
  const missingBoth = lib.resolveSavedLayout(movieNight, []);
  assert.equal(missingBoth.ok, false);
  assert.match(missingBoth.error, /Can’t load Movie night\. Reconnect displays 1 and 2 and try again\./);

  // Extra third display connected -> refuses partial arrangement.
  const extra = lib.resolveSavedLayout(movieNight, [...deskAndTv, display(3, 'Side', { x: -1920, y: 0 })]);
  assert.equal(extra.ok, false);
  assert.match(extra.error, /Disconnect the extra display/);

  // Changed live resolution that would make saved coordinates overlap -> refused cleanly.
  const tallerDesk = [
    display(1, 'Desk', { primary: true, x: 0, y: 0, width: 1920, height: 1080 }),
    display(2, 'TV', { x: 1920, y: 0, width: 1920, height: 1440 }),
  ];
  const badSize = lib.resolveSavedLayout(movieNight, tallerDesk);
  assert.equal(badSize.ok, false);
  assert.match(badSize.error, /sizes no longer fit/);
});

test('rename, delete, parsing old configs, and mini preview geometry work cleanly', () => {
  // Absent or empty config stays readable.
  assert.deepEqual(lib.readSavedLayouts(undefined), { layouts: [], problem: '' });
  assert.deepEqual(lib.readSavedLayouts(''), { layouts: [], problem: '' });
  assert.deepEqual(lib.readSavedLayouts([]), { layouts: [], problem: '' });
  assert.ok(lib.readSavedLayouts('not-json').problem);

  const work = lib.buildSavedLayout('Work', deskAndTv, null, []).layout;
  const stackedBoxes = [
    { id: '{d1}', deviceId: '{d1}', x: 0, y: 0, width: 1920, height: 1080, primary: true },
    { id: '{d2}', deviceId: '{d2}', x: 0, y: -1080, width: 1920, height: 1080, primary: false },
  ];
  const movie = lib.buildSavedLayout('Movie night', deskAndTv, stackedBoxes, [work]).layout;
  const list = [work, movie];

  // Round-trip through JSON string as stored in sunshine.conf.
  const parsed = lib.readSavedLayouts(JSON.stringify(list));
  assert.equal(parsed.problem, '');
  assert.deepEqual(parsed.layouts, list);

  // Rename preserves id, displays and order; rejects duplicate name.
  const renamed = lib.renameSavedLayout(list, movie.id, 'Cinema');
  assert.equal(renamed.ok, true);
  assert.equal(renamed.layouts[1].id, movie.id);
  assert.equal(renamed.layouts[1].name, 'Cinema');
  assert.equal(lib.renameSavedLayout(list, movie.id, 'WORK').ok, false);

  // Delete removes only the target layout.
  const afterDelete = lib.deleteSavedLayout(list, movie.id);
  assert.deepEqual(afterDelete.map(l => l.id), [work.id]);

  // Mini preview draws side-by-side vs stacked accurately.
  const widePreview = lib.miniPreview(work);
  assert.equal(widePreview.tiles.length, 2);
  assert.equal(widePreview.tiles[0].left, 0);
  assert.equal(widePreview.tiles[1].left, 50);
  const stackedPreview = lib.miniPreview(movie);
  assert.equal(stackedPreview.tiles[1].top, 0);
  assert.equal(stackedPreview.tiles[0].top, 50);
});

test('SavedDisplayLayouts renders choice B cards without separate Load buttons and keeps confirm + undo in DisplayTopologyCanvas', () => {
  const work = lib.buildSavedLayout('Work', deskAndTv, null, []).layout;
  const movie = lib.buildSavedLayout(
    'Movie night',
    deskAndTv,
    [
      { id: '{d1}', deviceId: '{d1}', x: 0, y: 0, width: 1920, height: 1080, primary: true },
      { id: '{d2}', deviceId: '{d2}', x: 0, y: -1080, width: 1920, height: 1080, primary: false },
    ],
    [work],
  ).layout;

  const html = render(Panel, {
    props: {
      layouts: [work, movie],
      displays: deskAndTv,
      activeBoxes: topo.boxesFromDisplays(deskAndTv),
      onload: () => {},
      onsave: async () => {},
    },
  }).body;

  assert.match(html, /Saved layouts/);
  assert.match(html, /Save as…/);
  assert.match(html, /Work/);
  assert.match(html, /Movie night/);
  assert.match(html, /aria-label="Load Work"/);
  assert.match(html, /aria-label="Edit Movie night"/);
  // Choice B: no separate visible "Load" button on each card.
  assert.doesNotMatch(html, />\s*Load\s*</);

  // Confirm before applying and Undo stay wired in DisplayTopologyCanvas.
  const canvas = source('devices/DisplayTopologyCanvas.svelte');
  assert.match(canvas, /title: 'Apply display arrangement\?'/);
  assert.match(canvas, /onclick=\{undo\}>Undo</);

  // SavedDisplayLayouts stays free of nested <form> elements inside DeviceEditor's <form>.
  const savedSource = source('devices/SavedDisplayLayouts.svelte');
  assert.doesNotMatch(savedSource, /<form\b/);
  assert.match(savedSource, /Your displays will stay as they are\./);
  assert.match(savedSource, /Rename \{editingLayout\.name\}/);
  assert.match(savedSource, /Delete \{editingLayout\.name\}\?/);

  // UnknownKeys ignores saved_display_layouts so Settings never shows it as a custom key.
  const settingsPage = source('settings/settings-page.ts');
  assert.match(settingsPage, /'saved_display_layouts'/);

  // Canvas still renders cleanly with bound draftBoxes.
  const withDraft = render(Canvas, {
    props: {
      displays: deskAndTv,
      editable: true,
      onapply: async () => {},
      draftBoxes: [
        { id: '{d1}', deviceId: '{d1}', x: 0, y: 0, width: 1920, height: 1080, primary: true },
        { id: '{d2}', deviceId: '{d2}', x: 0, y: -1080, width: 1920, height: 1080, primary: false },
      ],
    },
  }).body;
  assert.match(withDraft, /Apply arrangement/);
  assert.match(withDraft, /Reset/);
});
