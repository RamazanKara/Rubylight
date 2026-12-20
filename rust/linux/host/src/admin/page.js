// @ts-check
// The admin page. Everything shown is set as text, never as HTML, because names come from devices.

/**
 * Fields marked optional may be missing from older hosts; the page works without them.
 * @typedef {{id: number, title: string, width: number, height: number, fps: number}} Running
 * @typedef {{fps: number, repeats?: number, mbps: number, prepare_ms: number, encode_ms: number, encode_max_ms: number, send_ms: number, total_ms: number, total_max_ms: number}} Figures
 * @typedef {{width: number, height: number, fps: number, codec: string, kbps?: number}} Picture
 * @typedef {{device: string, name: string, picture: Picture | null, figures: Figures | null, figures_age_s?: number | null, up_s?: number, address?: string}} Stream
 * @typedef {{number: number, name: string, address: string}} Waiting
 * @typedef {{id: string, name: string}} Device
 * @typedef {{id: string, kind: string, added: number, this: boolean}} Approved
 * @typedef {{name: string, app: Running | null, streams: Stream[], places: number, waiting: Waiting[], devices: Device[], browsers: Approved[], log: string[]}} State
 * @typedef {{id: number, title: string, cover: boolean}} Game
 * @typedef {{el: HTMLElement, update: (item: any) => void}} Card
 * @typedef {'fps' | 'mbps' | 'prepare_ms' | 'encode_ms' | 'send_ms' | 'total_ms'} Key
 */

const EVERY = 2000;
/** Readings kept for each graph. The host measures every ten seconds, so this is ten minutes. */
const KEPT = 60;
/** A stream that sends less than this share of the rate it can reach is flagged. */
const SLOW_BELOW = 0.85;
/**
 * A still picture is sent again only ten times a second, so this many repeats in one measurement
 * mean that it stood still for half a second or more: a pause or a menu, not a slow stream.
 */
const STILL_FROM = 5;
/** Figures older than this (seconds) are greyed out. The host measures every 10 s. */
const OLD_AFTER = 25;
/** The games list is fetched again when the tab returns, at most this often. */
const GAMES_EVERY = 60000;
/** @type {Key[]} */
const KEYS = ['fps', 'mbps', 'total_ms', 'prepare_ms', 'encode_ms', 'send_ms'];

/**
 * @template {HTMLElement} T
 * @param {string} id
 * @param {new () => T} type
 * @returns {T}
 */
function part(id, type) {
  const found = document.getElementById(id);
  if (!(found instanceof type)) throw new Error(`the page has no ${id}`);
  return found;
}

const name = part('name', HTMLElement);
const link = part('link', HTMLElement);
const summary = part('summary', HTMLElement);
const offline = part('offline', HTMLElement);
const approval = part('approval', HTMLElement);
const approvalText = part('approval-text', HTMLElement);
const code = part('code', HTMLElement);
const askAgain = part('ask', HTMLButtonElement);
const page = part('page', HTMLElement);
const waitingSection = part('waiting-section', HTMLElement);
const log = part('log', HTMLElement);
const said = part('said', HTMLElement);
const announced = part('announce', HTMLElement);
const dialog = part('confirm', HTMLDialogElement);
const yes = part('confirm-yes', HTMLButtonElement);

/**
 * @template {keyof HTMLElementTagNameMap} K
 * @param {K} tag
 * @param {string} [className]
 * @param {...(Node | string)} inside
 * @returns {HTMLElementTagNameMap[K]}
 */
function make(tag, className = '', ...inside) {
  const made = document.createElement(tag);
  if (className) made.className = className;
  made.append(...inside);
  return made;
}

/** What each part shows now. A part is rebuilt only when that changes, so typing is kept. */
const shown = new Map();

/**
 * @template T
 * @param {string} id
 * @param {T} value
 * @param {(value: T) => Node[]} build
 */
function show(id, value, build) {
  const text = JSON.stringify(value);
  if (shown.get(id) === text) return;
  shown.set(id, text);
  part(id, HTMLElement).replaceChildren(...build(value));
}

/** @type {WeakMap<HTMLElement, Map<string, Card>>} */
const lists = new WeakMap();

/**
 * Keeps a list in step with items, one card for each key, changing cards in place so that
 * typed text and focus stay where they are.
 * @template T
 * @param {HTMLElement} list
 * @param {T[]} items
 * @param {(item: T) => string} keyOf
 * @param {(item: T) => Card} create
 */
function sync(list, items, keyOf, create) {
  let cards = lists.get(list);
  if (!cards) {
    cards = new Map();
    lists.set(list, cards);
  }
  const keys = new Set(items.map(keyOf));
  for (const [key, card] of cards) {
    if (!keys.has(key)) {
      card.el.remove();
      cards.delete(key);
    }
  }
  /** @type {Element | null} */
  let before = null;
  for (const item of items) {
    const key = keyOf(item);
    let card = cards.get(key);
    if (!card) {
      card = create(item);
      cards.set(key, card);
    }
    card.update(item);
    const want = before ? before.nextElementSibling : list.firstElementChild;
    if (card.el !== want) list.insertBefore(card.el, want);
    before = card.el;
  }
}

/** @type {number | undefined} */
let hiding;

/** @param {string} text */
function say(text) {
  said.textContent = text;
  said.hidden = false;
  clearTimeout(hiding);
  hiding = window.setTimeout(() => { said.hidden = true; }, 6000);
}

/** Tells screen readers about a change without moving focus. @param {string} text */
function announce(text) {
  announced.textContent = '';
  window.setTimeout(() => { announced.textContent = text; }, 50);
}

/**
 * @param {string} path
 * @param {object} [body]
 */
function send(path, body) {
  return fetch(path, {
    method: 'POST',
    headers: { 'x-rubylight': '1' },
    body: body ? JSON.stringify(body) : null,
    signal: AbortSignal.timeout(20000),
  });
}

/**
 * Asks the server to do something, says how it went, and shows the result.
 * @param {HTMLButtonElement} button
 * @param {object} action
 * @returns {Promise<boolean>}
 */
async function act(button, action) {
  button.disabled = true;
  try {
    const reply = await send('/api/do', action);
    const body = await reply.json().catch(() => ({}));
    say(reply.status === 401 ? 'This browser is no longer approved.' : String(body.message ?? `The PC answered with an error (HTTP ${reply.status}).`));
    return reply.ok;
  } catch {
    say('The PC did not answer. Check what it shows before trying again.');
    return false;
  } finally {
    button.disabled = false;
    // One for a refresh that was already running, and one that is sure to see the change.
    await refresh();
    await refresh();
  }
}

/**
 * @param {string} title
 * @param {string} text
 * @param {string} label
 * @returns {Promise<boolean>}
 */
function confirmed(title, text, label) {
  part('confirm-title', HTMLElement).textContent = title;
  part('confirm-text', HTMLElement).textContent = text;
  yes.textContent = label;
  dialog.returnValue = '';
  dialog.showModal();
  return new Promise((resolve) => {
    dialog.addEventListener('close', () => resolve(dialog.returnValue === 'yes'), { once: true });
  });
}

/** @type {State | null} */
let latest = null;

/**
 * A button that asks first. The question is made when the button is pressed, so it names who
 * is affected right then.
 * @param {string} label
 * @param {() => {title: string, text: string, label: string}} question
 * @param {object} action
 * @param {string} heading Where focus goes if the button is gone afterwards.
 */
function carefully(label, question, action, heading) {
  const button = make('button', 'danger', label);
  button.type = 'button';
  button.addEventListener('click', async () => {
    const ask = question();
    if (!(await confirmed(ask.title, ask.text, ask.label))) return;
    await act(button, action);
    const active = document.activeElement;
    if (!button.isConnected && (!active || active === document.body)) part(heading, HTMLElement).focus();
  });
  return button;
}

/** A cover for a game with no picture. @param {string} title */
const blank = (title) => make('span', 'cover', Array.from(title.trim())[0]?.toUpperCase() ?? '');

/**
 * @param {number} id
 * @param {string} title
 */
function cover(id, title) {
  const image = make('img', 'cover');
  image.loading = 'lazy';
  image.alt = '';
  image.src = `/api/cover?appid=${id}`;
  image.addEventListener('error', () => { image.replaceWith(blank(title)); });
  return image;
}

/** @param {string[]} names */
const names = (names) => names.join(', ');

/** @param {number} seconds */
function duration(seconds) {
  if (seconds < 90) return `${Math.max(0, Math.round(seconds))} s`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 90) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  return `${hours} h ${minutes % 60} min`;
}

/** @param {{app: Running | null, watching: string[], places: number}} now */
function buildNow({ app, watching, places }) {
  if (!app) return [make('p', 'muted', 'Nothing is running. Start a game from a paired device.')];
  return [make('div', 'now',
    cover(app.id, app.title),
    make('div', '',
      make('h3', '', app.title),
      make('p', 'muted', `Runs at ${app.width} × ${app.height}, ${app.fps} fps`),
      make('p', 'muted', watching.length
        ? `Watching: ${names(watching)} (${watching.length} of ${places} places)`
        : 'Nobody is watching. The game keeps running.')),
    carefully('Close game', () => {
      const who = latest ? latest.streams.map((s) => s.name) : [];
      return {
        title: `Close ${app.title}?`,
        text: `${who.length ? `It ends for ${names(who)}. ` : ''}Progress that is not saved is lost.`,
        label: 'Close game',
      };
    }, { do: 'close' }, 'now-title'))];
}

// Sparklines are drawn in an SVG made with DOM calls, so no data is ever parsed as markup.
const SVG = 'http://www.w3.org/2000/svg';

/**
 * @param {Key} key
 * @param {string} label
 * @param {string} unit
 * @param {number} digits
 */
function tile(key, label, unit, digits) {
  const number = make('span', 'num', '—');
  const units = make('span', 'unit', ` ${unit}`);
  const hint = make('span', 'hint');
  const svg = document.createElementNS(SVG, 'svg');
  svg.setAttribute('class', 'spark');
  svg.setAttribute('viewBox', '0 0 100 28');
  svg.setAttribute('preserveAspectRatio', 'none');
  svg.setAttribute('role', 'img');
  const goal = document.createElementNS(SVG, 'line');
  goal.setAttribute('class', 'goal');
  goal.setAttribute('x1', '0');
  goal.setAttribute('x2', '100');
  const line = document.createElementNS(SVG, 'polyline');
  line.setAttribute('class', 'line');
  svg.append(goal, line);
  const el = make('div', 'tile', make('dt', '', label), make('dd', '', number, units, hint, svg));
  /**
   * @param {number | null} value
   * @param {string} hintText
   * @param {number[]} series
   * @param {number | undefined} target
   * @param {boolean} flag
   */
  const update = (value, hintText, series, target, flag) => {
    number.textContent = value === null ? '—' : value.toFixed(digits);
    units.hidden = value === null;
    hint.textContent = hintText;
    el.toggleAttribute('data-flag', flag);
    const top = Math.max(0.001, target ?? 0, ...series);
    const y = (/** @type {number} */ v) => (27 - (v / top) * 26).toFixed(1);
    const points = series.length === 1 ? [series[0], series[0]] : series;
    line.setAttribute('points', points.map((v, i) => `${((i / Math.max(1, points.length - 1)) * 100).toFixed(1)},${y(v)}`).join(' '));
    goal.toggleAttribute('hidden', target === undefined);
    if (target !== undefined) {
      goal.setAttribute('y1', y(target));
      goal.setAttribute('y2', y(target));
    }
    const description = series.length
      ? `${label}, last ${series.length} readings: lowest ${Math.min(...series).toFixed(digits)}, highest ${Math.max(...series).toFixed(digits)} ${unit}`
      : `${label}: no readings yet`;
    if (svg.getAttribute('aria-label') !== description) svg.setAttribute('aria-label', description);
  };
  return { key, el, update };
}

/**
 * The short history of each stream's figures, kept in page memory only. A reading is added
 * when a new measurement arrives, not on every poll.
 * @type {Map<string, {last: string, age: number | null, series: Record<Key, number[]>}>}
 */
const history = new Map();

/** @param {Stream} stream */
function remember(stream) {
  let kept = history.get(stream.device);
  if (!kept) {
    kept = { last: '', age: null, series: { fps: [], mbps: [], prepare_ms: [], encode_ms: [], send_ms: [], total_ms: [] } };
    history.set(stream.device, kept);
  }
  const now = stream.figures;
  if (now) {
    const text = JSON.stringify(now);
    const age = typeof stream.figures_age_s === 'number' ? stream.figures_age_s : null;
    const fresh = text !== kept.last || (age !== null && kept.age !== null && age < kept.age);
    kept.last = text;
    kept.age = age;
    if (fresh) {
      for (const key of KEYS) {
        const series = kept.series[key];
        series.push(now[key]);
        if (series.length > KEPT) series.shift();
      }
    }
  }
  return kept.series;
}

/**
 * The rate this stream can reach: its own, but never more than the game makes.
 * @param {Stream} stream
 * @param {Running | null} app
 */
function reachable(stream, app) {
  const own = stream.picture?.fps ?? 0;
  const game = app?.fps ?? 0;
  if (own > 0 && game > 0) return Math.min(own, game);
  return own || game;
}

/**
 * @param {Stream} stream
 * @param {Running | null} app
 */
function judge(stream, app) {
  const now = stream.figures;
  const rate = reachable(stream, app);
  const age = typeof stream.figures_age_s === 'number' ? stream.figures_age_s : 0;
  const old = age > OLD_AFTER;
  const still = !!now && !old && (now.repeats ?? 0) >= STILL_FROM;
  const slow = !!now && !old && !still && rate > 0 && now.fps < rate * SLOW_BELOW;
  return { now, rate, old, age, still, slow };
}

/** @param {Stream} first */
function streamCard(first) {
  const badge = make('span', 'pill');
  const title = make('h3');
  const picture = make('p', 'muted');
  const detail = make('p', 'muted');
  const alert = make('p', 'alert');
  alert.hidden = true;
  const tiles = [
    tile('fps', 'Frames sent', 'fps', 0),
    tile('mbps', 'Data rate', 'Mbit/s', 1),
    tile('total_ms', 'Delay on the PC', 'ms', 1),
    tile('prepare_ms', 'Preparing', 'ms', 1),
    tile('encode_ms', 'Encoding', 'ms', 1),
    tile('send_ms', 'Sending', 'ms', 1),
  ];
  const grid = make('dl', 'tiles', ...tiles.map((t) => t.el));
  const note = make('p', 'note');
  const el = make('li', '',
    make('div', 'item',
      make('div', '', make('div', 'who', title, badge), picture, detail),
      carefully('Disconnect', () => {
        const stream = latest?.streams.find((s) => s.device === first.device);
        return { title: `Disconnect ${stream?.name ?? first.name}?`, text: 'Its stream ends. The game keeps running.', label: 'Disconnect' };
      }, { do: 'disconnect', device: first.device }, 'now-title')),
    alert,
    grid,
    note);
  let wasSlow = false;
  return {
    el,
    /** @param {Stream} stream */
    update(stream) {
      const app = latest?.app ?? null;
      const series = remember(stream);
      const { now, rate, old, age, still, slow } = judge(stream, app);
      const pic = stream.picture;
      title.textContent = stream.name;

      const scaled = pic && app && (pic.width !== app.width || pic.height !== app.height);
      picture.textContent = pic
        ? `${pic.width} × ${pic.height}, ${Math.round(pic.fps)} fps, ${pic.codec}${scaled ? `, scaled from ${app.width} × ${app.height}` : ''}`
        : 'Connecting…';
      detail.textContent = [
        stream.address,
        typeof stream.up_s === 'number' ? `connected for ${duration(stream.up_s)}` : '',
      ].filter(Boolean).join(' · ');
      detail.hidden = !detail.textContent;

      badge.dataset.tone = !now || still ? 'idle' : old || slow ? 'warn' : 'ok';
      badge.textContent = !now ? 'Waiting for figures' : old ? 'Figures are old' : still ? 'Still picture' : slow ? 'Below target' : 'On target';
      el.toggleAttribute('data-slow', slow);
      grid.toggleAttribute('data-old', old);
      alert.hidden = !(slow || old);
      if (old) alert.textContent = `These figures are ${duration(age)} old. The stream may have stalled.`;
      else if (slow && now) {
        alert.textContent = `Only ${now.fps.toFixed(0)} of ${Math.round(rate)} frames a second are being sent. Either the game draws fewer, or the PC can't keep up. The slowest frame took ${now.total_max_ms.toFixed(1)} ms.`;
      }
      note.textContent = old
        ? 'The graphs show the last readings before they stopped.'
        : 'Figures are averages over about ten seconds. The graphs show the last few minutes.';
      // Only a new, moving picture shows that the rate is back.
      if (now && !old && !still && slow !== wasSlow) {
        announce(slow ? `${stream.name} is below its frame rate.` : `${stream.name} is back to its frame rate.`);
        wasSlow = slow;
      }
      const asked = pic?.kbps ? `Asked for ${(pic.kbps / 1000).toFixed(1)}` : 'Video sent';
      /** @type {Record<Key, string>} */
      const hints = {
        fps: rate > 0 ? `Can reach ${Math.round(rate)} fps` : '',
        mbps: asked,
        total_ms: now ? `Slowest ${now.total_max_ms.toFixed(1)} ms` : '',
        prepare_ms: 'Copy, resize, wait',
        encode_ms: now ? `Slowest ${now.encode_max_ms.toFixed(1)} ms` : '',
        send_ms: 'To the network',
      };
      for (const t of tiles) {
        t.update(now ? now[t.key] : null, hints[t.key], series[t.key], t.key === 'fps' && rate > 0 ? rate : undefined, t.key === 'fps' && slow);
      }
    },
  };
}

/** @param {Waiting} first */
function waitingCard(first) {
  const input = make('input');
  input.inputMode = 'numeric';
  input.autocomplete = 'off';
  input.enterKeyHint = 'go';
  input.pattern = '[0-9]{4}';
  input.required = true;
  input.placeholder = '4 digits';
  input.addEventListener('input', () => { input.value = input.value.replace(/\D/g, '').slice(0, 4); });
  const button = make('button', 'main', 'Pair');
  button.type = 'submit';
  const form = make('form', 'row', input, button);
  const title = make('h3');
  const address = make('p', 'muted');
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    const sent = input.value;
    if (await act(button, { do: 'pin', number: first.number, pin: sent }) && input.value === sent) input.value = '';
  });
  return {
    el: make('li', 'item', make('div', '', title, address), form),
    /** @param {Waiting} request */
    update(request) {
      title.textContent = request.name;
      address.textContent = request.address;
      input.setAttribute('aria-label', `PIN for ${request.name}`);
    },
  };
}

/** @param {{devices: Device[], streaming: string[]}} value */
function buildDevices({ devices, streaming }) {
  if (!devices.length) return [make('li', 'muted', 'None yet. Add this PC in Nightjar or Moonlight, then tap it to pair.')];
  return devices.map((device) => make('li', 'item',
    make('div', '',
      make('h3', '', device.name),
      ...(streaming.includes(device.id) ? [make('p', 'live', 'Streaming now')] : [])),
    carefully('Remove', () => ({
      title: `Remove ${device.name}?`,
      text: `${latest?.streams.some((s) => s.device === device.id) ? 'It is streaming now, and that stream ends. ' : ''}It must pair again to come back.`,
      label: 'Remove',
    }), { do: 'unpair', device: device.id }, 'devices-title')));
}

/** @param {Approved[]} browsers */
function buildBrowsers(browsers) {
  if (!browsers.length) return [make('li', 'muted', 'None.')];
  return browsers.map((browser) => make('li', 'item',
    make('div', '',
      make('h3', '', browser.this ? `${browser.kind} (this one)` : browser.kind),
      make('p', 'muted', `Added ${new Date(browser.added * 1000).toLocaleDateString()}`)),
    carefully('Remove', () => ({
      title: browser.this ? 'Remove this browser?' : `Remove ${browser.kind}?`,
      text: browser.this
        ? 'This browser loses access to the page. It needs a new code, approved from another browser or where the server runs.'
        : 'It needs a new code to open this page again.',
      label: 'Remove',
    }), { do: 'forget', browser: browser.id }, 'browsers-title')));
}

/** The games list is filled from the host and filtered on the page. @type {Map<number, {li: HTMLElement, badge: HTMLElement, title: string}>} */
const gameItems = new Map();
const gamesNote = part('games-note', HTMLElement);
const gamesFilter = part('games-filter', HTMLInputElement);
const gamesReload = part('games-reload', HTMLButtonElement);

/** @param {Game[]} games */
function buildGames(games) {
  gameItems.clear();
  return games.map((game) => {
    const badge = make('span', 'badge');
    const li = make('li', '', game.cover ? cover(game.id, game.title) : blank(game.title), game.title, badge);
    gameItems.set(game.id, { li, badge, title: game.title.toLowerCase() });
    return li;
  });
}

function markRunning() {
  const running = latest?.app?.id;
  for (const [id, item] of gameItems) {
    const now = id === running;
    item.li.toggleAttribute('data-running', now);
    const text = now ? 'Running now' : '';
    if (item.badge.textContent !== text) item.badge.textContent = text;
  }
}

function filterGames() {
  const wanted = gamesFilter.value.trim().toLowerCase();
  let count = 0;
  for (const item of gameItems.values()) {
    item.li.hidden = !!wanted && !item.title.includes(wanted);
    if (!item.li.hidden) count += 1;
  }
  if (!gameItems.size) gamesNote.textContent = 'No games yet.';
  else if (!count) gamesNote.textContent = 'No game matches that.';
  else gamesNote.textContent = wanted ? `${count} of ${gameItems.size} games` : `${gameItems.size} ${gameItems.size === 1 ? 'game' : 'games'}`;
}

/** @param {'ok' | 'idle' | 'live' | 'warn' | 'bad'} tone @param {string} text */
function setLink(tone, text) {
  link.dataset.tone = tone;
  if (link.textContent !== text) link.textContent = text;
}

/** @param {State} state */
function render(state) {
  latest = state;
  name.textContent = state.name;
  document.title = `${state.waiting.length ? `(${state.waiting.length}) ` : ''}${state.name}`;
  approval.hidden = true;
  page.hidden = false;
  page.classList.remove('stale');
  waitingSection.hidden = !state.waiting.length;
  sync(part('waiting', HTMLElement), state.waiting, (w) => String(w.number), waitingCard);
  show('now', { app: state.app, watching: state.streams.map((s) => s.name), places: state.places }, buildNow);
  sync(part('streams', HTMLElement), state.streams, (s) => s.device, streamCard);
  for (const device of history.keys()) if (!state.streams.some((s) => s.device === device)) history.delete(device);
  show('devices', { devices: state.devices, streaming: state.streams.map((s) => s.device) }, buildDevices);
  show('browsers', state.browsers, buildBrowsers);
  markRunning();

  const verdicts = state.streams.map((s) => judge(s, state.app));
  const watching = state.streams.length;
  if (watching) {
    const odd = verdicts.some((v) => v.slow || v.old);
    setLink(odd ? 'warn' : 'live', odd ? 'Streaming, needs a look' : 'Streaming');
  } else setLink('ok', state.app ? 'Game running' : 'Ready');
  const parts = [state.app ? state.app.title : 'Nothing is running'];
  if (state.app) parts.push(watching ? `${watching} watching` : 'nobody watching');
  if (state.waiting.length) parts.push('a device wants to pair');
  summary.textContent = parts.join(' · ');

  const text = state.log.join('\n') || 'Nothing logged yet.';
  if (log.textContent !== text) {
    const atEnd = log.scrollTop + log.clientHeight >= log.scrollHeight - 8;
    log.textContent = text;
    if (atEnd) log.scrollTop = log.scrollHeight;
  }
}

let gamesLoaded = false;
let gamesAt = 0;

/** @param {boolean} [again] */
async function loadGames(again = false) {
  if (gamesLoaded && !again) return;
  gamesLoaded = true;
  gamesAt = Date.now();
  const reply = await fetch('/api/games', { signal: AbortSignal.timeout(20000) }).catch(() => null);
  if (reply?.ok) {
    show('games', await reply.json(), buildGames);
    part('games-tools', HTMLElement).hidden = gameItems.size < 7;
    gamesReload.hidden = false;
    markRunning();
    filterGames();
  } else if (!gameItems.size) {
    gamesLoaded = false;
    gamesNote.textContent = 'The games list could not be loaded. Trying again.';
    gamesReload.hidden = false;
  } else gamesNote.textContent = 'The games list could not be loaded again. This is the last one.';
}

let asked = false;

/** @param {string | null} waiting */
function showCode(waiting) {
  page.hidden = true;
  approval.hidden = false;
  setLink('idle', 'Not approved');
  summary.textContent = 'This browser is not approved yet.';
  code.textContent = waiting ? `${waiting.slice(0, 3)} ${waiting.slice(3)}` : '';
  code.hidden = !waiting;
  askAgain.hidden = !!waiting;
  approvalText.textContent = waiting
    ? 'Type this code where the server runs, or on this page in a browser that is already approved. It lasts ten minutes.'
    : 'This browser needs a code to open this page.';
}

async function ask() {
  asked = true;
  const reply = await send('/api/ask');
  const body = await reply.json();
  if (!reply.ok) {
    showCode(null);
    approvalText.textContent = String(body.message ?? `The PC answered with an error (HTTP ${reply.status}).`);
  } else if (body.code) showCode(String(body.code));
}

let lastAnswer = 0;

/**
 * @param {'No answer' | 'Error' | 'Refused'} label
 * @param {string} text
 */
function lost(label, text) {
  const ago = lastAnswer && label !== 'Refused' ? ` Last answer ${duration((Date.now() - lastAnswer) / 1000)} ago.` : '';
  offline.textContent = `${text}${ago}`;
  offline.hidden = false;
  page.classList.add('stale');
  setLink('bad', label);
  summary.textContent = latest ? 'Showing what the PC said last.' : 'Nothing to show yet.';
}

/** @type {Promise<void> | null} */
let running = null;

function refresh() {
  running ??= (async () => {
    try {
      const reply = await fetch('/api/state', { signal: AbortSignal.timeout(10000) });
      if (reply.ok) {
        const state = await reply.json();
        lastAnswer = Date.now();
        offline.hidden = true;
        render(state);
        void loadGames();
        return;
      }
      if (reply.status === 401) {
        lastAnswer = Date.now();
        offline.hidden = true;
        const { code: waiting } = await reply.json();
        if (waiting) showCode(String(waiting));
        else if (!asked) await ask();
        else if (code.textContent || !page.hidden) showCode(null);
        return;
      }
      const body = await reply.json().catch(() => ({}));
      if (reply.status === 403) {
        lost('Refused', typeof body.message === 'string' ? body.message : 'The PC refused this address.');
      } else lost('Error', `The PC answered with an error (HTTP ${reply.status}). Trying again…`);
    } catch {
      lost('No answer', 'No answer from the PC. It may be asleep or off the network. Trying again…');
    }
  })().finally(() => { running = null; });
  return running;
}

/** @type {number | undefined} */
let timer;

function schedule() {
  clearTimeout(timer);
  if (document.hidden) return;
  timer = window.setTimeout(() => { void refresh().finally(schedule); }, EVERY);
}

yes.addEventListener('click', () => dialog.close('yes'));
part('confirm-no', HTMLButtonElement).addEventListener('click', () => dialog.close(''));
dialog.addEventListener('click', (event) => { if (event.target === dialog) dialog.close(''); });
askAgain.addEventListener('click', () => {
  ask().catch(() => lost('No answer', 'No answer from the PC. Trying again…'));
});
gamesFilter.addEventListener('input', filterGames);
gamesReload.addEventListener('click', () => { void loadGames(true); });
const approveCode = part('approve-code', HTMLInputElement);
approveCode.addEventListener('input', () => { approveCode.value = approveCode.value.replace(/\D/g, '').slice(0, 6); });
part('approve', HTMLFormElement).addEventListener('submit', async (event) => {
  event.preventDefault();
  const button = part('approve', HTMLFormElement).querySelector('button');
  if (button && await act(button, { do: 'approve', code: approveCode.value })) approveCode.value = '';
});
// Nothing is asked while the tab is hidden. When it returns, the games list is fetched again
// if it is more than a minute old.
document.addEventListener('visibilitychange', () => {
  if (document.hidden) {
    clearTimeout(timer);
    return;
  }
  if (gamesLoaded && Date.now() - gamesAt > GAMES_EVERY) void loadGames(true);
  void refresh().finally(schedule);
});
void refresh().finally(schedule);
