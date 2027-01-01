<script lang="ts">
  import FailureText from '../components/FailureText.svelte';
  import { onMount, tick, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import Disclosure from '../components/Disclosure.svelte';
  import PageHeader from '../components/PageHeader.svelte';
  import Panel from '../components/Panel.svelte';
  import PlaceList from '../components/PlaceList.svelte';
  import GameSourcesPanel from '../components/settings/GameSourcesPanel.svelte';
  import AssistantCard from '../components/settings/AssistantCard.svelte';
  import LeftOutNote from '../components/settings/LeftOutNote.svelte';
  import PresetNote from '../components/settings/PresetNote.svelte';
  import SaveBar from '../components/settings/SaveBar.svelte';
  import PictureRoute from '../components/settings/PictureRoute.svelte';
  import AudioRoute from '../components/settings/AudioRoute.svelte';
  import { displayControl, recoveryBeside, restoreChord } from '../components/settings/routing';
  import SettingRow from '../components/settings/SettingRow.svelte';
  import LanguageRow from '../components/settings/LanguageRow.svelte';
  import DisclosureMeta from '../components/settings/DisclosureMeta.svelte';
  import Essentials from '../components/settings/Essentials.svelte';
  import SettingsContentsTrack from '../components/settings/SettingsContentsTrack.svelte';
  import SettingsResults from '../components/settings/SettingsResults.svelte';
  import SettingsSidebar from '../components/settings/SettingsSidebar.svelte';
  import Switch from '../components/settings/Switch.svelte';
  import UnknownKeys from '../components/settings/UnknownKeys.svelte';
  import LimiterPanel from '../components/maintenance/LimiterPanel.svelte';
  import PasswordPanel from '../components/maintenance/PasswordPanel.svelte';
  import PowerPanel from '../components/maintenance/PowerPanel.svelte';
  import SessionsPanel from '../components/maintenance/SessionsPanel.svelte';
  import UpdatesPanel from '../components/maintenance/UpdatesPanel.svelte';
  import VulkanPanel from '../components/maintenance/VulkanPanel.svelte';
  import NvidiaPanel from '../components/maintenance/NvidiaPanel.svelte';
  import InternetPlayPanel from '../components/maintenance/InternetPlayPanel.svelte';
  import PrivateNetworks from '../components/maintenance/PrivateNetworks.svelte';
  import WakeRelayPanel from '../components/network/WakeRelayPanel.svelte';
  import { backAfterRestart } from '../components/maintenance/host';
  import { reason } from '../components/maintenance/util';
  import { dvrBufferEstimate } from '../components/settings/dvr-estimate';
  import { essentialSettings } from '../components/settings/essentials';
  import { foundAs, matchesWords, searchWords } from '../components/settings/search';
  import * as page from '../components/settings/settings-page';
  import {
    applyChanges, askedFor, caution, computeChanges, currentValues, customized, effective,
    awaitingRestart, foldStatus, handSetCautions, has, isSet, normalise, reviewValue, sameValue, settingsOnly,
    offeredHere, toBoolean, undoEdit, virtualDisplayUsed, withHostGates, type Edits,
  } from '../components/settings/values';
  import { api, type Config, type ConfigValue, type FailedSignIn, type WebSession } from '../lib/api';
  import { failed, notify } from '../lib/feedback.svelte';
  import { match, navigate, query as queryParam, route } from '../lib/router.svelte';
  import { leftOut } from '../lib/host-readiness';
  import { refreshMetadata, session } from '../lib/session.svelte';
  import {
    GAME_SOURCES, categoriesOf, groupAnchor, movedAnchor, otherPlatform, placeOf, schema, settingGroups,
    tabLayout, tabOf, topicGroup, type LayoutGroup, type SettingsTab,
  } from '../lib/settings-schema';
  import { DEBUG_GROUP, FOLDED_GROUPS, TRAILING_GROUPS } from '../lib/schema/main';
  import { on as flagOn } from '../lib/schema/rules.gen';
  import { GAMES_PAGE_KEY_SET } from '../lib/schema/tiers';
  import { linuxHost, windowsHost, macHost } from '../lib/platform';
  import { SETTING as PRESET, covered, presetById, presetId, presetNotice, withPreset } from '../lib/stream-presets';
  import type { Setting } from '../lib/settings-types';

  const tabs = settingGroups;
  const byKey: ReadonlyMap<string, Setting> = new Map(schema.settings.map((setting) => [setting.key, setting]));
  const isDescribed = (key: string) => byKey.has(key) || otherPlatform.has(key);

  // Panels that are not settings keys, each a section of its tab like a group.
  const SECURITY = 'Sign-in and security';
  const INTEGRATIONS = 'Integrations';
  const CUSTOM_KEYS = 'Custom configuration keys';

  const section = $derived(match('/settings/:section')?.section ?? 'pc');
  /** A link to one setting opens the tab where it shows, whatever tab the link names. */
  const linkedKey = $derived(new URLSearchParams(route.search).get('setting') ?? '');
  const oldAssistant = $derived(/^mcp_(computer_use_enabled|troubleshooting_enabled|require_session_approval|panic_hotkey|human_takeover_cooldown_ms|max_actions_per_sec|spectator_virtual_display)$/.test(linkedKey));
  const linked = $derived(byKey.get(oldAssistant ? 'mcp_allow_requests' : linkedKey));
  /** /settings itself: the few settings most people change. The categories have their own addresses. */
  const start = $derived(route.path === '/settings' && !linked);
  const active = $derived<SettingsTab>(linked ? tabOf(placeOf(linked).tab) : tabOf(section));

  // Older links name a topic or a former tab (/settings/general, /settings/display):
  // show the tab under its own address, keeping the query and the anchor. A link to
  // a group that moved (/settings/advanced#picture-amd-amf) follows it there.
  const FROM_START: Record<string, string> = {
    security: `advanced#${groupAnchor(SECURITY)}`,
    games: 'games',
    updates: 'pc#updates',
    maintenance: 'pc#updates',
  };
  $effect(() => {
    if (start) {
      const moved = FROM_START[route.hash.slice(1)];
      if (moved) navigate(`/settings/${moved}`, { replace: true });
      return;
    }
    if (oldAssistant) {
      navigate('/settings/assistant', { replace: true });
      return;
    }
    const moved = linked ? null : movedAnchor(active.id, route.hash.slice(1));
    if (moved) navigate(`/settings/${moved.tab}${route.search}#${moved.anchor}`, { replace: true });
    else if (section !== active.id || route.path === '/settings') navigate(`/settings/${active.id}${route.search}${route.hash}`, { replace: true });
  });

  /** What the host has stored; null until loaded. */
  let stored = $state<Config | null>(null);
  let loadError = $state('');
  /** Why this PC's details (the host gates on them) could not be refreshed. */
  let metadataError = $state('');
  let edits = $state<Edits>({});
  /** Invalid number or JSON drafts by key. Saving waits for correction. */
  let invalid = $state<Record<string, string>>({});
  // A search from the quick switcher arrives as ?q=.
  let query = $state(queryParam('q') ?? '');
  // A later navigation that changes ?q= (the quick switcher's "Search all
  // settings", Back or Forward) replaces the search. Typing here never
  // touches the address, so it is kept until ?q= itself changes.
  let urlQuery = queryParam('q');
  $effect(() => {
    const next = queryParam('q');
    if (next === urlQuery) return;
    urlQuery = next;
    query = next ?? '';
  });
  let review = $state<'all' | 'changed' | 'invalid'>('all');
  // Keep reviewed rows mounted while they are corrected or reverted.
  let reviewKeys = $state<string[]>([]);
  // Only the settings changed from their defaults, saved or not.
  let customizedOnly = $state(false);
  let contentElement = $state<HTMLElement>();
  let saving = $state(false);
  /** The edits a save has on its way to the host. */
  let sending: Edits | null = null;
  let saveError = $state('');
  let saved = $state(false);
  let restarting = $state(false);
  /** Saved settings the host still runs without, by key. */
  let awaiting = $state<string[]>([]);
  let latestLoad = 0;
  let alive = true;

  let showKeys = $state(page.readShowKeys());
  function setShowKeys(show: boolean) {
    showKeys = show;
    page.writeShowKeys(show);
  }

  const config = $derived(stored ?? {});
  // The host fills the settings a preset covers, so under a preset they have
  // that preset's defaults: a row shows what is in effect, and Reset goes
  // back to the preset's value.
  const preset = $derived(presetById(presetId(has(edits, PRESET) ? edits[PRESET] : config[PRESET])));
  const described = $derived(withPreset(schema.settings, preset.id));
  const defaults: ReadonlyMap<string, Setting> = $derived(new Map(described.map((setting) => [setting.key, setting])));
  // Encoder, NVIDIA and virtual display settings follow what this PC can run.
  const values = $derived(withHostGates(currentValues(described, edits, config), session.metadata));
  const changes = $derived(stored ? computeChanges(defaults, edits, stored) : {});
  const presetProblem = $derived(presetNotice(has(edits, PRESET) ? edits[PRESET] : config[PRESET]));
  /** Settings the preset covers that have a value of their own, even one equal to the preset's. */
  const handSet = $derived(
    described.filter((setting) => covered.includes(setting.key) && isSet(setting, edits, config)),
  );
  const pending = $derived(new Set([...Object.keys(changes), ...Object.keys(invalid)]));
  $effect(() => { if (!pending.size) saveError = ''; });
  const invalidCount = $derived(Object.keys(invalid).length);
  const changedIn = $derived(page.countChangedByTab(pending, byKey));
  const unknownKeys = $derived(page.findUnknownKeys(config, edits, byKey));

  // Monitors only turn off around a virtual display, which this Windows may not run.
  const essentials = $derived(
    essentialSettings(
      defaults,
      (setting) => normalise(setting, effective(setting, edits, config)),
      values,
      preset.id,
      session.metadata?.virtual_display,
      (key) => key !== 'virtual_display_layout' || virtualDisplayUsed(values) || pending.has(key),
    ),
  );
  const cautions = $derived(stored === null ? [] : handSetCautions(described, values, edits, config));

  const visible = (setting: Setting) => page.isSettingVisible(setting, values)
    && (linuxHost || displayControl(setting.key, values, session.metadata));
  const missing = (setting: Setting) => page.isSettingMissing(setting, values);

  type Group = LayoutGroup;

  // Opened by the user. A tab's groups in TRAILING_GROUPS and FOLDED_GROUPS start collapsed; a changed
  // group starts open.
  let foldOpen = $state<Record<string, boolean>>({});
  let automaticOpen = $state<Record<string, boolean>>({});
  /** The launchers' option groups a link opened in full (the Games tab otherwise lists them as one row). */
  let launcherOpen = $state<Record<string, boolean>>({});

  /** A setting edited inside another one's row (Setting.partOf) is listed as that row. */
  const listed = (setting: Setting): Setting => (setting.partOf ? (defaults.get(setting.partOf) ?? setting) : setting);
  // A compound row also owns its nested value (for example the daily update time).
  const changedParents = $derived(new Set(described.filter((setting) =>
    setting.partOf && askedFor(setting, edits, config, pending)).map((setting) => setting.partOf)));
  const asked = (setting: Setting) => changedParents.has(setting.key) || askedFor(setting, edits, config, pending);
  // Keep the rate beside a zero delay so it is clear how to turn repeat back on.
  const listedByDefault = (setting: Setting) => visible(setting)
    || (setting.key === 'key_repeat_frequency' && flagOn(values, 'keyboard', true));
  const layout = $derived(
    tabLayout(
      active.id,
      described.filter((setting) => !setting.partOf),
      {
        changed: asked, visible: listedByDefault, requested: linked?.key, automaticOpen,
        revealed: new Set(Object.keys(launcherOpen).filter((name) => launcherOpen[name])),
      },
    ),
  );
  const debugGroup = $derived(layout.groups.find((group) => group.name === DEBUG_GROUP));
  const tabGroups = $derived(layout.groups.filter((group) => group.name !== DEBUG_GROUP));
  const tabEmpty = $derived(layout.groups.length === 0);
  /** Groups with a panel of their own never fold. */
  const WITH_PANEL: ReadonlySet<string> = new Set([GAME_SOURCES, 'Updates', 'Sleep and wake']);
  const folds = (name: string) =>
    !WITH_PANEL.has(name) &&
    (TRAILING_GROUPS.has(name) || FOLDED_GROUPS.has(name) || name === DEBUG_GROUP || name === INTEGRATIONS || name === CUSTOM_KEYS);
  /** Everything the tab shows, in page order. Folded parts next to each other are one run, drawn as one list. */
  const runs = $derived(
    page.foldRuns(
      [
        ...tabGroups,
        ...(debugGroup ? [debugGroup] : []),
        // Installs and status, and the keys without a setting of their own.
        ...(active.id === 'picture' ? [{ name: INTEGRATIONS, settings: [] }] : []),
        ...(active.id === 'advanced' ? [{ name: CUSTOM_KEYS, settings: [] }] : []),
      ].filter((group) => !macHost || group.name !== INTEGRATIONS),
      folds,
    ),
  );

  /** The tab's sections in page order, for its sticky contents: groups, and the panels that are not settings. */
  const isGroupOpen = (item: Group) => {
    if (!folds(item.name)) return true;
    const fold = foldStatus(item.settings.concat(item.automatic ?? []), edits, config, pending);
    return (foldOpen[item.name] ?? fold.customized > 0) || fold.mustOpen;
  };
  const virtualSinkShown = $derived.by(() => {
    if (browsingResults) return results.some((result) => result.settings.some((s) => s.key === 'virtual_sink' && visible(s)));
    if (start) return essentials.some((s) => s.key === 'virtual_sink' && visible(s));
    return tabGroups.some((item) =>
      isGroupOpen(item) && (
        item.settings.some((s) => s.key === 'virtual_sink' && visible(s))
        || (!!automaticOpen[item.name] && (item.automatic ?? []).some((s) => s.key === 'virtual_sink' && visible(s)))
      ),
    );
  });

  const sections = $derived(
    start ? [] : page.buildTabSections(active.id, active.label, tabGroups, !!debugGroup, {
      security: SECURITY,
      debug: DEBUG_GROUP,
      integrations: INTEGRATIONS,
      customKeys: CUSTOM_KEYS,
    }),
  );

  // ---------- the sticky contents: where the page is, and jumps to a section ----------

  let frame = $state<HTMLDivElement>();
  let headerHeight = $state(0);
  let contentsHeight = $state(0);
  let current = $state('');

  const measure = () => { headerHeight = page.measureStickyHeader(); };
  const spy = () => {
    if (!frame?.isConnected) return;
    // Following focus into a new topic can scroll the section list. A scroll
    // would dismiss a help popover just opened on the destination page.
    const focused = document.activeElement;
    if (focused instanceof HTMLButtonElement && focused.popoverTargetElement?.matches(':popover-open')) return;
    const found = page.activeSection(frame, sections, headerHeight, contentsHeight);
    if (found !== null) current = found;
  };
  onMount(() => page.observeStickyHeader(measure, spy));
  $effect(() => {
    if (!stored || browsingResults) return;
    void active.id;
    // Effects already run after the section list has mounted.
    const request = requestAnimationFrame(spy);
    return () => cancelAnimationFrame(request);
  });

  /** Show a section: open it if it folds, then bring it under the sticky bars. */
  async function reveal(name: string, smooth = true) {
    if (TRAILING_GROUPS.has(name) || FOLDED_GROUPS.has(name)) foldOpen[name] = true;
    if (name === INTEGRATIONS) integrationsOpen = true;
    if (name === CUSTOM_KEYS) customOpen = true;
    await tick();
    if (page.scrollSectionIntoView(frame, name, smooth)) current = name;
  }

  function jump(name: string, event?: MouseEvent) {
    if (event && !page.isPlainClick(event)) return;
    event?.preventDefault();
    history.replaceState(history.state, '', `#${groupAnchor(name)}`);
    void reveal(name);
  }

  // A link to one setting (?setting=key, from the quick switcher or another page) opens its group and marks it.
  // A link to a section (#updates) opens and shows that section; hidden settings fall back to search.
  let jumped = '';
  $effect(() => {
    const target = route.path + route.search + route.hash;
    // Back on Essentials, the same link may be followed again.
    if (start) jumped = '';
    if (stored === null || start || section !== active.id || jumped === target) return;
    jumped = target;
    const key = oldAssistant ? 'mcp_allow_requests' : linkedKey;
    if (!key) {
      const anchor = route.hash.slice(1);
      const launcherGroup = page.findAnchorLauncherGroup(anchor, active.id, described);
      if (launcherGroup) launcherOpen[launcherGroup] = true;
      const name = anchor && sections.find((candidate) => groupAnchor(candidate) === anchor);
      if (name) void reveal(name, false);
      return;
    }
    // A precise link from Search can arrive while a different filter is
    // still active. Open its topic before looking for the control.
    query = '';
    review = 'all';
    customizedOnly = false;
    const picked = byKey.get(key);
    if (picked) {
      if (GAMES_PAGE_KEY_SET.has(key)) launcherOpen[topicGroup(picked)] = true;
      foldOpen[placeOf(picked).group] = true;
    }
    void tick().then(async () => {
      // A compound setting (for example a fixed resolution) is edited in its parent row.
      const rowKey = picked?.partOf ?? key;
      if (page.focusSettingRow(rowKey)) return;
      query = key;
      await tick();
      if (query === key) page.focusSettingRow(rowKey);
    });
  });

  // ---------- panels that are not settings ----------

  let integrationsOpen = $state(false);
  const nvidiaShown = $derived(page.isNvidiaPanelShown(session.metadata));
  let customOpen = $state<boolean | null>(null);
  // Custom keys open by themselves while there are any.
  const customShown = $derived(customOpen ?? unknownKeys.length > 0);

  let sessions = $state<WebSession[] | null>(null);
  let failedSignIns = $state<FailedSignIn[]>([]);
  let sessionsError = $state('');
  let sessionsAsked = false;
  const username = $derived(sessions?.find((item) => item.current)?.username ?? '');
  async function loadSessions() {
    try {
      const reply = await api.auth.sessions();
      sessions = reply.sessions;
      failedSignIns = reply.failed_sign_ins ?? [];
      sessionsError = '';
    } catch (error) {
      sessionsError = reason(error);
    }
  }
  $effect(() => {
    if (start || active.id !== 'advanced' || sessionsAsked) return;
    sessionsAsked = true;
    void loadSessions();
  });

  // ---------- search ----------

  const words = $derived(searchWords(query));
  const searching = $derived(words.length > 0);
  const browsingResults = $derived(searching || review !== 'all' || customizedOnly);
  const listingCustomized = $derived(customizedOnly && review === 'all' && !searching);
  // A setting put back to its default while the filter is on stays listed until the filter is
  // turned on again, so its row does not vanish under the pointer.
  const inReview = (key: string) => {
    if (review !== 'all') return reviewKeys.includes(key);
    if (!customizedOnly) return true;
    if (reviewKeys.includes(key) || pending.has(key) || unknownKeys.includes(key)) return true;
    const setting = defaults.get(key);
    return setting !== undefined && customized(setting, edits, config);
  };
  function setCustomizedOnly(checked: boolean) {
    customizedOnly = checked;
    review = 'all';
    reviewKeys = checked ? page.customizedReviewKeys(described, edits, config, pending, unknownKeys) : [];
  }

  const loaded = $derived(stored !== null);
  /** What applied when the search was typed: the results keep their places while a setting in them is edited. */
  const applied = $derived.by(() => {
    void words;
    void loaded;
    return untrack(() => new Set(described.filter(visible).map((setting) => setting.key)));
  });
  const results = $derived.by(() =>
    browsingResults
      ? page.buildSearchResults(tabs, described, unknownKeys, words, inReview, listed, (setting) => applied.has(setting.key))
      : [],
  );
  const resultCount = $derived(page.countSearchResults(results));

  async function reviewChanges(mode: 'changed' | 'invalid') {
    query = '';
    customizedOnly = false;
    reviewKeys = mode === 'invalid' ? Object.keys(invalid) : [...pending];
    review = mode;
    await tick();
    contentElement?.focus();
    contentElement?.scrollIntoView({ block: 'start' });
  }

  // ---------- loading and editing ----------

  async function load() {
    // A load that started before a save must not put the old values back.
    const id = ++latestLoad;
    try {
      const answer = await api.config.get();
      if (id !== latestLoad) return;
      stored = settingsOnly(answer);
      awaiting = awaitingRestart(answer);
      loadError = '';
    } catch (error) {
      if (id === latestLoad) loadError = error instanceof Error ? error.message : String(error);
    }
  }

  async function loadMetadata() {
    try {
      await refreshMetadata();
      metadataError = '';
    } catch (error) {
      metadataError = error instanceof Error ? error.message : String(error);
    }
  }

  onMount(() => {
    void load();
    // Fresh display, GPU and audio lists for the pickers.
    void loadMetadata();
    return () => { alive = false; };
  });

  function edit(key: string, value: ConfigValue) { edits[key] = value; }
  function reset(key: string) { edits[key] = null; delete invalid[key]; }
  function undo(key: string) { undoEdit(edits, key, config, sending); delete invalid[key]; }
  function setInvalid(key: string, text: string | null) {
    if (text === null) delete invalid[key];
    else invalid[key] = text;
  }
  function removeUnknown(key: string) {
    if (has(config, key)) edits[key] = null;
    else undoEdit(edits, key, config, sending);
  }
  async function discard() {
    if (!(await page.confirmDiscardChanges(pending.size))) return;
    edits = {};
    invalid = {};
    review = 'all';
  }

  const FIRST_CONTROL = '.setting :is(input, select, textarea, button):not(:disabled)';

  /** Its Close button goes with the results: the focus returns to what opened them. */
  async function closeResults() {
    const opener = review === 'all' ? '.side input[type="search"]' : 'button.review';
    open(start ? '' : active.id);
    await tick();
    (document.querySelector<HTMLElement>(opener) ?? document.querySelector<HTMLElement>('.side input[type="search"]'))?.focus();
  }

  function clearView() {
    query = '';
    review = 'all';
    customizedOnly = false;
  }

  // Settings in the rail, the tab bar or the switcher always leads to Essentials, also out of a search.
  let lastPath = route.path;
  $effect(() => {
    const path = route.path;
    if (path !== lastPath && path === '/settings' && !queryParam('q')) untrack(clearView);
    lastPath = path;
  });
  function backToStart(event: MouseEvent) {
    const to = event.target instanceof Element ? event.target.closest('a[href="/settings"]') : null;
    if (to && page.isPlainClick(event)) clearView();
  }

  /** A category by its id, or the essentials for an empty one. */
  function open(id: string, event?: MouseEvent) {
    if (event) {
      if (!page.isPlainClick(event)) return;
      event.preventDefault();
    }
    clearView();
    navigate(id ? `/settings/${id}` : '/settings');
  }

  async function save() {
    const base = stored;
    if (!base || saving || pending.size === 0 || invalidCount > 0) return;
    const body = $state.snapshot(changes) as Config;
    // Edits made while the request is out stay unsaved.
    const submitted = $state.snapshot(edits) as Edits;
    await saveChanges(base, body, submitted);
  }

  // This action saves only the prerequisite, leaving unrelated drafts alone.
  async function enableInternetPlay() {
    if (!stored || saving || restarting) return;
    edit('internet_play', true);
    const change = { internet_play: true };
    await saveChanges(stored, change, change);
  }

  async function saveChanges(base: Config, body: Config, submitted: Edits) {
    sending = submitted;
    saving = true;
    saveError = '';
    latestLoad++;
    try {
      const result = await api.config.patch(body);
      stored = applyChanges(stored ?? base, body);
      for (const [key, value] of Object.entries(submitted)) {
        if (has(edits, key) && sameValue(edits[key], value)) delete edits[key];
      }
      // A network poll can see the saved switch before the config reload
      // supplies restart_pending. Keep Add gated through that window too.
      if (body.internet_play === true && result.restart_required !== false && !awaiting.includes('internet_play')) {
        awaiting.push('internet_play');
      }
      const needsRestart = result.restart_required !== false;
      const restartNote = needsRestart || saved ? ' Restart Rubylight for earlier changes to apply.' : '';
      if (needsRestart) saved = true;
      // One notice for the save: a warning wins, with the restart note in the same text.
      if (result.warning) notify(result.warning + restartNote, 'warn', 8000);
      else if (!needsRestart) notify(saved ? 'Settings saved. Restart Rubylight for earlier changes to apply.' : 'Settings saved.', 'ok');
      void load();
    } catch (error) {
      if (pending.size) saveError = reason(error);
      else failed('Saving settings failed', error, 'danger');
    } finally {
      saving = false;
      sending = null;
    }
  }

  async function restart() {
    if (!(await page.confirmRestartHost())) return;
    restarting = true;
    try {
      await api.host.restart();
      saved = false;
      notify('Rubylight is restarting. This console reconnects when it is back.', 'info', 8000);
      // The restart request returns while the old process can still answer.
      if (await backAfterRestart(() => alive) && alive) await load();
    } catch (error) {
      failed('Restart failed', error);
    } finally {
      restarting = false;
    }
  }

  $effect(() => {
    if (pending.size === 0) return;
    return page.installUnsavedGuard(() => pending.size);
  });
</script>

{#snippet row(item: Setting, inactiveResult = false, compact = false)}
  {@const inactive = inactiveResult || !visible(item)}
  {@const setting = inactive ? page.inactiveSetting(item, defaults, values) : item}
  {@const model = page.buildRowModel(setting, defaults, edits, config, changes, invalid, values, { edit, reset, setInvalid })}
  {@const part = model.part}
  {#if setting.key === 'mcp_allow_requests'}
    <Button href="/settings/assistant" icon="settings">AI assistant · Allow requests</Button>
  {:else}
  {#if setting.key === 'locale'}<LanguageRow />{/if}
  <SettingRow
    setting={offeredHere(setting, model.value, session.metadata)}
    {compact}
    value={model.value}
    previous={pending.has(setting.key) && (has(config, setting.key) || !covered.includes(setting.key) || !pending.has(PRESET))
      ? reviewValue(setting, config[setting.key]) : null}
    stored={model.stored}
    changed={model.changed}
    resetting={model.resetting}
    differs={model.differs}
    fixed={model.fixed}
    pnp={model.pnp}
    daily={model.daily}
    place={browsingResults ? placeOf(setting).group : ''}
    still={browsingResults && review === 'all'}
    also={searching ? foundAs(setting, categoriesOf(setting), words) : undefined}
    showKey={showKeys || (searching && matchesWords(setting.key, words))}
    {inactive}
    awaitsRestart={awaiting.includes(setting.key)}
    unavailable={inactive ? setting.hostGated?.(values) : undefined}
    reason={inactive ? setting.hostReason?.(values) : undefined}
    missing={missing(setting)}
    caution={caution(setting, values)}
    invalidText={invalid[setting.key]}
    onchange={(value) => edit(setting.key, value)}
    onreset={() => { reset(setting.key); if (part) reset(part.key); }}
    onundo={() => { undo(setting.key); if (part) undo(part.key); }}
    oninvalid={(text) => setInvalid(setting.key, text)}
  />
  {#if !linuxHost && setting.key === 'capture_window' && (model.value === 'window' || model.value === 'window_focus')}
    <p class="host-note">Only Windows Graphics Capture (WGC) can capture a single window.</p>
  {/if}
  {#if windowsHost && !inactive && recoveryBeside(setting.key, values)}
    {@const chord = restoreChord(values.dd_snapshot_restore_hotkey)}
    <div class="host-note">
      <Button size="sm" href="/settings/picture?setting=dd_snapshot_restore_hotkey">Emergency restore hotkey</Button>
      <strong>{chord || 'Off'}</strong>
      {#if chord}Ends all streams and restores your monitors.{/if}
    </div>
  {/if}
  {#if windowsHost && !inactive && (setting.key === 'virtual_sink' ? virtualSinkShown : setting.key === 'play_audio_on_pc' && !virtualSinkShown)}
    <AudioRoute {values} metadata={session.metadata} />
  {/if}
  {#if setting.key === PRESET && (presetProblem || handSet.length || (!compact && preset.id !== 'balanced'))}
    <PresetNote description={compact ? '' : preset.description} problem={presetProblem} {handSet} />
  {/if}
  {@const left = leftOut(session.metadata, setting.key)}
  {#if left}<LeftOutNote check={left} />{/if}
  {#if setting.key === 'virtual_display_d3d12' && model.value === 'auto' && session.metadata?.virtual_display.d3d12}
    <p class="host-note" data-host-note>{session.metadata.virtual_display.d3d12.note}</p>
  {/if}
  {#if setting.key === 'dvr_ring_seconds' && flagOn(values, 'dvr_enabled', false)}
    <p class="host-note" data-dvr-estimate>{dvrBufferEstimate(values)}</p>
  {/if}
  {/if}
{/snippet}

{#snippet essential(setting: Setting)}{@render row(setting, false, true)}{/snippet}

{#snippet rows(group: Group)}
  <div class="rows">
    {#if windowsHost && group.settings.some(item => item.key === 'encoder' || item.key === 'virtual_display_mode')}
      <PictureRoute {values} metadata={session.metadata} onautomatic={() => { reset('adapter_name'); reset('adapter_pnp_id'); }} />
    {/if}
    <!-- Keyed by object: a key may be listed in two categories. -->
    {#each group.settings as setting (setting)}
      {@render row(setting)}
    {/each}
    {#if group.automatic?.length}
      <div class="automatic">
        <Disclosure
          variant="inline"
          title="Automatic settings"
          meta={group.automatic.length <= 2 ? group.automatic.map((item) => item.label).join(', ') : `(${group.automatic.length})`}
          open={automaticOpen[group.name] ?? false}
          ontoggle={(open) => (automaticOpen[group.name] = open)}
        >
          {#if automaticOpen[group.name]}
            {#each group.automatic as setting (setting)}
              {@render row(setting)}
            {/each}
          {/if}
        </Disclosure>
      </div>
    {/if}
  </div>
{/snippet}

{#snippet otherKeys(keys: string[], adding: boolean)}
  <UnknownKeys {keys} stored={config} {edits} {changes} {isDescribed} {adding} onedit={edit} onremove={removeUnknown} onundo={undo} />
{/snippet}

{#snippet viewLogs()}<Button size="sm" href="/logs" icon="logs">View logs</Button>{/snippet}

{#snippet group(item: Group)}
  {@const name = item.name || active.label}
  {@const anchor = groupAnchor(name)}
  {#if item.name === GAME_SOURCES}
    <GameSourcesPanel id={anchor} title={name} />
  {:else if active.id === 'pc' && item.name === 'Updates'}
    <!-- The update settings above the release status they act on. -->
    <UpdatesPanel id={anchor} title={name} betas={stored?.notify_pre_releases}>
      {#snippet settings()}{@render rows(item)}{/snippet}
    </UpdatesPanel>
  {:else if active.id === 'pc' && item.name === 'Sleep and wake'}
    <PowerPanel id={anchor} title={name}>
      {#snippet settings()}{@render rows(item)}{/snippet}
    </PowerPanel>
  {:else if item.name === INTEGRATIONS}
    <Disclosure
      id={anchor}
      title={name}
      meta={linuxHost ? 'Frame limiter' : nvidiaShown ? 'Vulkan HDR layer, RTSS and NVIDIA components' : 'Vulkan HDR layer and RTSS'}
      level={3}
      open={integrationsOpen}
      ontoggle={(open) => (integrationsOpen = open)}
    >
      <div class="integration-panels">
        {#if windowsHost}<VulkanPanel />{/if}
        <LimiterPanel />
        {#if windowsHost && nvidiaShown}
          <NvidiaPanel />
        {/if}
      </div>
    </Disclosure>
  {:else if item.name === CUSTOM_KEYS}
    <Disclosure id={anchor} title={name} meta={unknownKeys.length ? `${unknownKeys.length} stored` : undefined} level={3} flush open={customShown} ontoggle={(open) => (customOpen = open)}>
      {@render otherKeys(unknownKeys, true)}
    </Disclosure>
  {:else if TRAILING_GROUPS.has(item.name) || FOLDED_GROUPS.has(item.name)}
    {@const fold = foldStatus(item.settings.concat(item.automatic ?? []), edits, config, pending)}
    <!-- Opened by the user. A customized value opens it until the user closes it; an unsaved one keeps it open. -->
    <Disclosure
      id={anchor}
      title={name}
      level={3}
      flush
      open={(foldOpen[item.name] ?? fold.customized > 0) || fold.mustOpen}
      ontoggle={(open) => (foldOpen[item.name] = open)}
    >
      {#snippet facts()}
        {#if fold.customized || fold.unsaved}
          <DisclosureMeta customized={fold.customized} unsaved={fold.unsaved} />
        {/if}
      {/snippet}
      {@render rows(item)}
    </Disclosure>
  {:else}
    <Panel id={anchor} title={name} level={3} flush actions={item.name === 'Logging' ? viewLogs : undefined}>
      {@render rows(item)}
    </Panel>
  {/if}
{/snippet}

<svelte:window onclick={backToStart} />

<PageHeader title="Settings" subtitle="For every stream from this PC. A game or a device can have its own." />

<div
  class="frame"
  bind:this={frame}
  style:--sticky-top="{headerHeight}px"
  style:--sticky-offset="{headerHeight + contentsHeight + 16}px"
>
  <div class="layout">
    <SettingsSidebar
      bind:query
      {tabs}
      activeId={start ? '' : active.id}
      {browsingResults}
      {changedIn}
      onopen={open}
      onsearchinput={() => (review = 'all')}
      onresults={() => contentElement?.querySelector<HTMLElement>(FIRST_CONTROL)?.focus()}
    >
      {#snippet filters()}
        <label class="show-keys">
          <span>Customized only</span>
          <Switch checked={customizedOnly} onchange={setCustomizedOnly} />
        </label>
        <label class="show-keys">
          <span>Show config keys</span>
          <Switch checked={showKeys} onchange={setShowKeys} />
        </label>
      {/snippet}
    </SettingsSidebar>

    <div class="content" bind:this={contentElement} tabindex="-1">
      {#if loadError}
        <div class="notice danger load-error" role="alert">
          <FailureText title={stored ? 'Could not refresh the settings.' : 'Could not load the settings.'} detail={loadError} />
          <Button size="sm" onclick={load}>Retry</Button>
        </div>
      {/if}
      {#if metadataError}
        <div class="notice warn load-error" role="alert">
          <FailureText title="Some settings may be unavailable because the PC did not respond." detail={metadataError} />
          <Button size="sm" onclick={loadMetadata}>Retry</Button>
        </div>
      {/if}

      {#if stored === null}
        {#if !loadError}<Panel><p class="placeholder muted" role="status">Loading settings…</p></Panel>{/if}
      {:else if browsingResults}
        <SettingsResults
          {review}
          {listingCustomized}
          pendingCount={pending.size}
          {invalidCount}
          {resultCount}
          {searching}
          {query}
          emptyTitle={review === 'invalid' ? 'All corrections complete' : review === 'changed' ? 'No unsaved changes' : listingCustomized ? 'All settings are at their defaults' : 'No settings match'}
          emptyMessage={review === 'invalid' ? 'You can save your changes now.' : review === 'changed' ? 'Your settings are up to date.' : listingCustomized ? 'Settings you change from their defaults appear here.' : 'Search looks at names, config keys, descriptions, topics and menu choices.'}
          {results}
          isVisible={visible}
          onclose={closeResults}
          onopentab={(id) => open(id)}
          {row}
          {otherKeys}
        />
      {:else if start}
        <h2 class="visually-hidden">Quick settings</h2>
        <Essentials settings={essentials} {cautions} {values} row={essential} />
      {:else if active.id === 'assistant'}
        <AssistantCard onchange={(on) => {
          if (stored) stored = { ...stored, mcp_allow_requests: on };
          undo('mcp_allow_requests');
        }} />
      {:else}
        <h2 class="visually-hidden">{active.label}</h2>
        {#if sections.length > 1}
          <nav class="contents" aria-label="{active.label} sections" bind:clientHeight={contentsHeight}>
            <SettingsContentsTrack {sections} {current} onjump={jump} />
          </nav>
        {/if}

        {#if active.id === 'advanced'}
          <section class="security" id={groupAnchor(SECURITY)} aria-label={SECURITY}>
            <SessionsPanel {sessions} {failedSignIns} error={sessionsError} onchange={loadSessions} />
            <PasswordPanel {username} />
            <Panel title="Other apps" level={3} flush>
              <PlaceList
                places={[
                  { href: '/tokens', icon: 'key', name: 'API tokens', about: 'Let a script or an app control Rubylight without your password.' },
                  { href: '/webhooks', icon: 'link', name: 'Webhooks', about: 'Tell another service when a stream or a game starts and ends.' },
                ]}
              />
            </Panel>
          </section>
        {/if}

        {#if macHost && active.id === 'pc'}
          <Panel title="Language" level={3} flush><LanguageRow /></Panel>
          <PowerPanel id={groupAnchor('Sleep and wake')} />
        {/if}

        {#if tabEmpty}
          <Panel><p class="muted">None of these settings apply with the current choices.</p></Panel>
        {/if}
        {#each runs as run, index (index)}
          <div class={run.folded ? 'folds' : 'titled'}>
            {#each run.groups as item (item.name)}{@render group(item)}{/each}
          </div>
        {/each}

        {#if active.id === 'network' && !macHost}
          <!-- Status, not settings keys: what the router mapped, how devices reach this PC and its wake relays. -->
          <InternetPlayPanel />
          <PrivateNetworks configured={toBoolean(config.internet_play) === true}
            awaitsRestart={awaiting.includes('internet_play')}
            saving={saving || restarting || !stored} onenable={enableInternetPlay} onrestart={restart} />
          <WakeRelayPanel saved={stored} />
        {/if}
      {/if}
    </div>
  </div>
</div>

{#if stored}
  <SaveBar
    pending={pending.size}
    invalid={invalidCount}
    {saving}
    {saveError}
    content={contentElement}
    {saved}
    {restarting}
    onreview={() => reviewChanges(invalidCount ? 'invalid' : 'changed')}
    ondiscard={discard}
    onsave={save}
    onrestart={restart}
    ondismiss={() => (saved = false)}
  />
{/if}

<style>
  .frame {
    /* The layout follows the room the page has, whatever the shell around it. */
    container-type: inline-size;
    min-width: 0;
  }
  .layout {
    display: grid;
    grid-template-columns: 220px minmax(0, 1fr);
    gap: var(--space-5);
    align-items: start;
  }
  .content {
    display: grid;
    gap: var(--space-5);
    align-content: start;
    min-width: 0;
    scroll-margin-top: calc(var(--sticky-top, 0px) + var(--space-4));
  }
  .content:focus { outline: none; }
  .host-note {
    padding: 0 var(--inset) var(--space-4);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  /* Keep the tab's sections within a single line under the phone header. */
  .contents {
    position: sticky;
    top: var(--sticky-top, 0px);
    z-index: var(--z-sticky);
    /* The row scrolls inside; it never widens the page. */
    min-width: 0;
    background: var(--bg);
    border-bottom: 1px solid var(--line);
  }
  .titled { min-width: 0; }
  .titled > :global(.panel#preset > header) { display: none; }
  /* Folded groups next to each other are rows of one surface. */
  .folds {
    min-width: 0;
    border-radius: var(--radius-lg);
    background: var(--panel);
    box-shadow: var(--edge), var(--shadow);
  }
  .folds > :global(.disclosure.card) {
    border-radius: 0;
    background: none;
    box-shadow: none;
  }
  .folds > :global(.disclosure.card + .disclosure.card) { border-top: 1px solid var(--line); }
  .folds > :global(.disclosure.card > summary) {
    min-height: 60px;
    border-radius: 0;
  }
  .folds > :global(.disclosure.card:first-child > summary) {
    border-start-start-radius: var(--radius-lg);
    border-start-end-radius: var(--radius-lg);
  }
  .folds > :global(.disclosure.card:last-child:not([open]) > summary) {
    border-end-start-radius: var(--radius-lg);
    border-end-end-radius: var(--radius-lg);
  }
  .security {
    display: grid;
    gap: var(--space-5);
    min-width: 0;
    scroll-margin-top: var(--sticky-offset, var(--space-4));
    container-type: inline-size;
  }
  .load-error { align-items: center; justify-content: space-between; flex-wrap: wrap; }
  .placeholder { font-size: var(--text-sm); }
  .rows { display: grid; }
  .automatic { border-top: 1px solid var(--line); }
  .automatic :global(.inline > summary) {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    width: 100%;
    margin: 0;
    padding: var(--space-2) var(--inset);
  }
  .automatic :global(.inline > summary::after) {
    grid-column: 3;
    grid-row: 1;
    margin-inline-end: var(--space-1);
  }
  @container (max-width: 640px) {
    .automatic :global(.inline > summary) {
      grid-template-columns: 1fr auto;
      row-gap: 2px;
    }
    .automatic :global(.inline > summary::after) {
      grid-column: 2;
      grid-row: 1 / span 2;
    }
  }
  .automatic :global(.inline > .content) { margin-top: 0; }
  .automatic :global(.setting),
  .rows > :global(.setting + .setting),
  .rows > :global([data-mcp-setup] + .setting),
  .rows > :global([data-assistant] + .setting) { border-top: 1px solid var(--line); }
  .integration-panels { display: grid; gap: var(--space-4); min-width: 0; }
  .show-keys {
    display: inline-flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--space-3);
    min-height: var(--control-height);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--ink-2);
    cursor: pointer;
  }
  @container (max-width: 820px) {
    .layout { grid-template-columns: minmax(0, 1fr); gap: var(--space-4); }
  }
  @container settings-page (max-width: 500px) {
    .show-keys { font-size: var(--text-xs); gap: var(--space-2); }
  }
</style>
