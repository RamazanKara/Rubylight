import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
let server, render, appMod, gen, AppCover, covers, coverSearchPath;
before(async () => {
  server = await createTestServer();
  ({ render } = await server.ssrLoadModule('svelte/server'));
  appMod = await server.ssrLoadModule('/src/components/library/app.ts');
  gen = await server.ssrLoadModule('/src/components/library/cover-generator.ts');
  covers = await server.ssrLoadModule('/src/components/library/covers.ts');
  ({ coverSearchPath } = await server.ssrLoadModule('/src/lib/api.ts'));
  ({ default: AppCover } = await server.ssrLoadModule('/src/components/library/AppCover.svelte'));
});
after(() => server?.close());

const grid = readFileSync(new URL('./src/components/library/LibraryGrid.svelte', import.meta.url), 'utf8');
const sources = readFileSync(new URL('./src/components/library/LauncherSources.svelte', import.meta.url), 'utf8');
const picker = readFileSync(new URL('./src/components/library/CoverPicker.svelte', import.meta.url), 'utf8');
const steamGrid = readFileSync(new URL('./src/components/library/SteamGridCovers.svelte', import.meta.url), 'utf8');

test('a cover without art keeps its tint per game and draws the Desktop and Big Picture as pictures', () => {
  const { placeholder } = appMod;
  const portal = placeholder('Portal 2');
  assert.deepEqual(placeholder(' portal 2 '), portal, 'the same game always gets the same tint');
  assert.equal(portal.letters, 'P2');
  // A sequel's roman numeral reads like a digit, after the first word only.
  assert.equal(placeholder('Hades II').letters, 'H2');
  assert.equal(placeholder('Diablo IV').letters, 'D4');
  assert.equal(placeholder('Ghost X').letters, 'G10');
  assert.equal(placeholder('Half-Life: Alyx').letters, 'HL');
  assert.equal(placeholder('X-Men Legends').letters, 'XM');
  assert.equal(placeholder('Grand Theft Auto V').letters, 'GT');
  assert.equal(portal.icon, null);
  assert.equal(placeholder('Desktop').icon, 'monitor');
  assert.equal(placeholder('Steam Big Picture').icon, 'gamepad');
  const hues = new Set(['Portal 2', 'Fortnite', 'Diablo IV', 'Hades II', 'Forza Horizon 5', 'Alan Wake 2'].map((name) => placeholder(name).hue));
  assert.ok(hues.size > 2, 'different games get different tints');
  for (const hue of hues) assert.ok(hue >= 0 && hue < 360);
});

test('cover generator deterministically chooses among all 6 styles', () => {
  assert.deepEqual([...gen.COVER_STYLES], ['gradient', 'monogram', 'emblem', 'editorial', 'glass', 'geometric']);

  // Deterministic across repeated calls and whitespace/case variations.
  assert.equal(gen.resolveCoverStyle('Portal 2'), gen.resolveCoverStyle('  portal 2 '));
  assert.equal(
    gen.generateCoverSvg({ name: 'Hades II' }),
    gen.generateCoverSvg({ name: 'Hades II' }),
  );

  // Across a sample of game titles, multiple styles are selected automatically.
  const titles = [
    'Portal 2', 'Hades II', 'Diablo IV', 'Cyberpunk 2077', 'Forza Horizon 5',
    'Alan Wake 2', 'Elden Ring', 'Desktop', 'Steam Big Picture', 'Balatro',
    'Hollow Knight', 'Factorio', 'Control', 'Celeste', 'Returnal',
  ];
  const autoStyles = new Set(titles.map((t) => gen.resolveCoverStyle(t)));
  assert.ok(autoStyles.size >= 4, `expected diverse automatic styles, got ${[...autoStyles].join(', ')}`);

  // Explicit override wins over hash selection; invalid override falls back to hash.
  for (const style of gen.COVER_STYLES) {
    assert.equal(gen.resolveCoverStyle('Portal 2', style), style);
    const svg = gen.generateCoverSvg({ name: 'Portal 2', style });
    assert.match(svg, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg"/);
    assert.match(svg, /viewBox="0 0 400 600"/);
    // The name is text over the drawing, in the console's own type, never part of it.
    assert.doesNotMatch(svg, /<text/);
    assert.ok(gen.generateCoverDataUrl({ name: 'Portal 2', style }).startsWith('data:image/svg+xml;charset=utf-8,'));
  }
  assert.equal(gen.resolveCoverStyle('Portal 2', 'not-a-style'), gen.resolveCoverStyle('Portal 2'));

  // Desktop and Big Picture are places, not games: they keep their own picture unless a style is chosen.
  assert.equal(gen.resolveCoverStyle('Desktop'), 'emblem');
  assert.equal(gen.resolveCoverStyle('Steam Big Picture'), 'emblem');
  assert.equal(gen.resolveCoverStyle('Desktop', 'glass'), 'glass');

  // XML special characters in titles are safely escaped.
  const escaped = gen.generateCoverSvg({ name: '<Script & "Quotes">', style: 'editorial' });
  assert.doesNotMatch(escaped, /<Script/);
  assert.match(escaped, /&lt;Script &amp; &quot;Quotes&quot;&gt;/);
});

test('AppCover renders deterministic generated SVG covers and supports a style override', () => {
  const autoHtml = render(AppCover, { props: { name: 'Portal 2', uuid: 'u1' } }).body;
  assert.match(autoHtml, /data-cover="u1"/);
  assert.match(autoHtml, /data-cover-style="(gradient|monogram|emblem|editorial|glass|geometric)"/);
  assert.match(autoHtml, /src="data:image\/svg\+xml;charset=utf-8,/);
  assert.match(autoHtml, /class="name[^"]*" aria-hidden="true">Portal 2</);

  const customHtml = render(AppCover, {
    props: { name: 'Hades II', uuid: 'u2', style: 'glass' },
  }).body;
  assert.match(customHtml, /data-cover="u2"/);
  assert.match(customHtml, /data-cover-style="glass"/);

  // CoverPicker exposes the optional style selector wired to draft's cover-style.
  assert.match(picker, /label="Generated cover"/);
  assert.match(picker, /draft\.setText\('cover-style'/);
});

test('each card names its one action for screen readers and keeps it reachable on touch', () => {
  assert.match(grid, /Launch \{app\.name\} on PC/);
  assert.match(grid, /Quit \{app\.name\}/);
  assert.match(grid, /Remove \{app\.name\}/);
  // Hidden until hover only where there is a mouse and no touch screen; hidden, it takes no taps.
  assert.match(grid, /@media \(hover: hover\) and \(pointer: fine\) and \(not \(any-pointer: coarse\)\)\s*\{\s*\.reveal \{\s*opacity: 0;[^}]*pointer-events: none;/);
  assert.match(grid, /\.card:focus-within \.reveal/);
});

test('a discovery reply without lists shows no launchers instead of breaking the Games page', () => {
  assert.match(sources, /sources: found\.sources \?\? \[\], games: found\.games \?\? \[\]/);
});

test('a cover search leaves out the trademark marks of a launcher\'s name', async () => {
  const { bucketOf, searchCovers } = covers;
  const realFetch = globalThis.fetch;
  const json = (body) => ({ ok: true, status: 200, statusText: 'OK', json: async () => body });
  const fetchedUrls = [];
  globalThis.fetch = async (url) => {
    const href = String(url);
    fetchedUrls.push(href);
    if (href.endsWith('/buckets/st.json')) {
      return json({
        7: { name: 'Star Wars Battlefront II' },
        8: { name: 'Star Wars Battlefront' },
        9: { name: 'Star Wars: Squadrons' },
      });
    }
    if (href.endsWith('/buckets/ha.json')) {
      return json({ 11: { name: 'Halo' } });
    }
    if (href.endsWith('/games/9.json')) {
      return json({ id: 9, name: 'Star Wars: Squadrons', cover: { url: '//images.igdb.com/x/co9xyz.jpg' } });
    }
    if (href.endsWith('/games/11.json')) {
      return json({ id: 11, name: 'Halo', cover: { url: '//images.igdb.com/x/co11hlo.jpg' } });
    }
    return json({ id: 7, name: 'Star Wars Battlefront II', cover: { url: '//images.igdb.com/x/co1abc.jpg' } });
  };
  try {
    const signal = new AbortController().signal;
    for (const name of ['STAR WARS™ Battlefront™ II', 'Star Wars(TM) Battlefront® II', 'star wars battlefront ii']) {
      const found = await searchCovers(name, signal);
      assert.deepEqual(found.map((cover) => cover.key), ['igdb_7'], name);
    }

    const squadrons = await searchCovers('STAR WARS™: Squadrons', signal);
    assert.deepEqual(squadrons.map((cover) => cover.key), ['igdb_9'], 'STAR WARS™: Squadrons');

    assert.equal(bucketOf('(TM) Halo'), 'ha');
    const halo = await searchCovers('(TM) Halo', signal);
    assert.deepEqual(halo.map((cover) => cover.key), ['igdb_11'], '(TM) Halo');
    assert.ok(fetchedUrls.some((href) => href.endsWith('/buckets/ha.json')));

    const callsBefore = fetchedUrls.length;
    const markOnly = await searchCovers('™', signal);
    assert.deepEqual(markOnly, []);
    assert.equal(fetchedUrls.length, callsBefore, 'mark-only query must not call fetch');
  } finally {
    globalThis.fetch = realFetch;
  }
});

test('the pictures Rubylight brings are no cover of an app\'s own', () => {
  const { coverPath } = appMod;
  for (const brought of ['desktop.png', 'desktop-alt.png', 'steam.png', 'box.png', './assets/steam.png']) {
    assert.equal(coverPath({ 'image-path': brought }), '', brought);
  }
  assert.equal(coverPath({}), '');
  for (const own of ['covers/desktop.png', 'C:/Pictures/steam.png', 'my-desktop.png']) {
    assert.equal(coverPath({ 'image-path': own }), own);
  }
});

test('SteamGridDB covers carry their author and a file name the host takes', () => {
  const found = covers.steamGridCovers([
    { id: 496581, url: 'https://cdn2.steamgriddb.com/grid/a.jpg', thumb: 'https://cdn2.steamgriddb.com/thumb/a.jpg', author: 'excalibur' },
    { id: 7, url: 'https://cdn2.steamgriddb.com/grid/b.png', thumb: 'https://cdn2.steamgriddb.com/thumb/b.jpg', author: null },
  ]);
  assert.deepEqual(found.map(({ key, name }) => [key, name]), [['steamgriddb_496581', 'excalibur'], ['steamgriddb_7', '']]);
  assert.equal(found[0].saveUrl, 'https://cdn2.steamgriddb.com/grid/a.jpg', 'the host turns a JPEG into a PNG');
  for (const { key } of found) assert.match(key, /^[A-Za-z0-9_-]{1,128}$/);
});

test('a cover search names the game, its Steam number or a page of one game', () => {
  for (const [search, path] of [
    [{ name: 'Half-Life 2: Episode One & Two', steam: undefined }, 'name=Half-Life+2%3A+Episode+One+%26+Two'],
    [{ name: 'Prey', steam: 480490 }, 'name=Prey&steam=480490'],
    [{ game: 12133, page: 2 }, 'game=12133&page=2'],
  ]) {
    assert.equal(coverSearchPath(search), `/api/covers/steamgriddb?${path}`);
  }
});

test('Enter asks both services again for the same name, as after a failed search', () => {
  assert.match(picker, /event\.key === 'Enter'[^}]*wanted = query\.trim\(\);\s*asked \+= 1;/);
  assert.match(picker, /\$effect\(\(\) => \{\s*void asked;\s*if \(open\) void search\(wanted\);/);
  assert.match(picker, /<SteamGridCovers [^>]*\{asked\}/);
  assert.match(steamGrid, /\$effect\(\(\) => \{\s*void asked;[^}]*void search\(query, untrack\(\(\) => steam\)\);/);
});

test('without its cover Desktop goes back to the picture other clients show, a game to none', () => {
  const { broughtPicture, coverPath } = appMod;
  assert.equal(broughtPicture('Desktop'), 'desktop.png');
  assert.equal(broughtPicture('Steam Big Picture'), 'steam.png');
  assert.equal(broughtPicture('Skybound'), '');
  for (const name of ['Desktop', 'Steam Big Picture']) {
    assert.equal(coverPath({ 'image-path': broughtPicture(name) }), '', 'and counts as no cover of its own');
  }
  assert.match(picker, /setCover\(savedPath \? broughtPicture\(draft\.app\.name\)/);
});
