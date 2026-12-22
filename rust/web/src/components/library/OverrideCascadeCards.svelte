<script lang="ts">
  /**
   * The stream settings a layer (a game on a device, a game, a device) can set for itself: one row
   * each, folded by topic. An empty control says what applies instead, and which layer below
   * decides that when it is not the host.
   *
   * The rows only write the first layer, through `onset`; the page saves it with the rest of
   * its form. Resolution is override-cascade.ts, the keys are the catalog's overridable ones.
   */
  import Banner from '../Banner.svelte';
  import Button from '../Button.svelte';
  import Disclosure from '../Disclosure.svelte';
  import SteamAccountSelect from '../settings/SteamAccountSelect.svelte';
  import type { Setting } from '../../lib/settings-types';
  import {
    CASCADE_GROUPS,
    cascadeSetting,
    controlText,
    isSet,
    rangeError,
    resolve,
    setCount,
    shown,
    storedValue,
    type CascadeGroup,
    type Layer,
  } from './override-cascade';

  let {
    id,
    layers,
    onset,
    groups = CASCADE_GROUPS,
    skip = [],
    hostError = '',
    onretry,
    invalid = $bindable(false),
  }: {
    /** Unique on the page: the controls take their ids from it. */
    id: string;
    /** Winner first: the layer these rows edit, then the ones below it, the host last. */
    layers: readonly Layer[];
    /** Set the first layer's value; `undefined` clears it, so the next layer decides. */
    onset: (key: string, value: string | number | boolean | undefined) => void;
    groups?: readonly CascadeGroup[];
    /** Keys the page already offers with a field of their own. */
    skip?: readonly string[];
    /** Why the host's settings could not be read; the rows still set overrides. */
    hostError?: string;
    onretry?: () => void;
    /** Whether any field currently shows a range error. */
    invalid?: boolean;
  } = $props();

  const top = $derived(layers[0]);
  const below = $derived(layers.slice(1));
  const folds = $derived(
    groups
      .map((group) => {
        const settings = group.keys
          .filter((key) => !skip.includes(key))
          .flatMap((key) => {
            const setting = cascadeSetting(key);
            return setting ? [setting] : [];
          });
        return { ...group, settings, own: setCount(settings.map((setting) => setting.key), top?.values) };
      })
      .filter((group) => group.settings.length > 0),
  );

  /** Folds the user opened or closed; one with a value of this layer starts open. */
  let opened = $state<Record<string, boolean>>({});
  /** Text being typed into a number or text field, kept as typed while it has the focus or an error. */
  let typing = $state<Record<string, string>>({});

  const hasError = $derived(
    folds.some((fold) =>
      fold.settings.some((setting) => rangeError(setting, typing[setting.key] ?? controlText(setting, top?.values?.[setting.key])) !== ''),
    ),
  );
  $effect(() => {
    invalid = hasError;
    return () => {
      invalid = false;
    };
  });

  function type(setting: Setting, text: string) {
    typing[setting.key] = text;
    if (!rangeError(setting, text)) onset(setting.key, storedValue(setting, text));
  }

  function finishTyping(setting: Setting) {
    const text = typing[setting.key];
    if (text !== undefined && !rangeError(setting, text)) delete typing[setting.key];
  }

  /** What applies while this layer says nothing: "Inherit: 10%", "Inherit: 10% (This game)". */
  function inherit(setting: Setting): string {
    if (!below.length) return 'Not set';
    const next = resolve(setting, below);
    const text = next.unknown ? '' : shown(setting, next.value);
    if (!text || text === 'Not set') return 'Inherit';
    return `Inherit: ${text}${next.layer.id === 'host' ? '' : ` (${next.layer.name})`}`;
  }
</script>

<div class="cascade">
  {#if hostError}
    <Banner tone="warn" title="The host’s settings could not be read">
      Inherited values are not shown. Overrides can still be set. {hostError}
      {#snippet actions()}
        {#if onretry}<Button size="sm" icon="refresh" onclick={onretry}>Try again</Button>{/if}
      {/snippet}
    </Banner>
  {/if}
  {#each folds as fold (fold.id)}
    <Disclosure
      variant="inline"
      title={fold.title}
      meta={`${fold.settings.length} ${fold.settings.length === 1 ? 'setting' : 'settings'}${fold.own ? `, ${fold.own} set here` : ''}`}
      open={opened[fold.id] ?? fold.own > 0}
      ontoggle={(open) => (opened[fold.id] = open)}
    >
      <div>
        {#each fold.settings as setting (setting.key)}
          {@const own = top?.values?.[setting.key]}
          {@const text = typing[setting.key] ?? controlText(setting, own)}
          {@const control = setting.control}
          {@const field = `${id}-${setting.key}`}
          {@const error = rangeError(setting, text)}
          <article class="row" aria-labelledby="{field}-label">
            <header>
              <h4 id="{field}-label">{setting.label}</h4>
              {#if isSet(own)}<span class="muted">{inherit(setting)}</span>{/if}
            </header>
            <div class="edit">
              <label class="visually-hidden" for={field}>{setting.label} for {top?.name}</label>
              {#if control.kind === 'steam-account'}
                <SteamAccountSelect
                  id={field}
                  value={text}
                  inherit={inherit(setting)}
                  onchange={(value) => onset(setting.key, storedValue(setting, value))}
                />
              {:else if control.kind === 'toggle' || control.kind === 'select'}
                <select
                  id={field}
                  class="select"
                  value={text}
                  onchange={(event) => onset(setting.key, storedValue(setting, event.currentTarget.value))}
                >
                  <option value="">{inherit(setting)}</option>
                  {#if control.kind === 'toggle'}
                    <option value="on">On</option>
                    <option value="off">Off</option>
                    {#if text && text !== 'on' && text !== 'off'}<option value={text}>{text} (not a choice)</option>{/if}
                  {:else}
                    {#if text && !control.options.some((option) => option.value === text)}
                      <option value={text}>{text} (not a choice)</option>
                    {/if}
                    {#each control.options as option (option.value)}
                      <option value={option.value}>{option.label}</option>
                    {/each}
                  {/if}
                </select>
              {:else}
                <span class="typed">
                  <input
                    id={field}
                    class="input"
                    inputmode={control.kind === 'number' ? 'decimal' : undefined}
                    autocomplete="off"
                    spellcheck="false"
                    placeholder={inherit(setting)}
                    list={control.kind === 'text' && control.presets ? `${field}-presets` : undefined}
                    aria-invalid={error ? 'true' : undefined}
                    aria-describedby={error ? `${field}-error` : undefined}
                    value={text}
                    oninput={(event) => type(setting, event.currentTarget.value)}
                    onblur={() => finishTyping(setting)}
                  />
                  {#if control.kind === 'number' && control.unit && text}<span class="unit">{control.unit}</span>{/if}
                  {#if control.kind === 'text' && control.presets}
                    <datalist id="{field}-presets">
                      {#each control.presets as preset (preset.value)}
                        <option value={preset.value}>{preset.label}</option>
                      {/each}
                    </datalist>
                  {/if}
                </span>
              {/if}
              {#if isSet(own)}
                <button type="button" class="reset" onclick={() => {
                  document.getElementById(field)?.focus({ preventScroll: true });
                  delete typing[setting.key];
                  onset(setting.key, undefined);
                }}>
                  Reset to inherited
                </button>
              {/if}
            </div>
            {#if error}<p class="error" id="{field}-error" role="alert">{error}</p>{/if}
          </article>
        {/each}
      </div>
    </Disclosure>
  {/each}
</div>

<style>
  .cascade {
    display: grid;
    min-width: 0;
    container-type: inline-size;
  }
  /* A topic is a line of the page it stands on, its count at the end. */
  .cascade :global(.disclosure.inline > summary) {
    display: flex;
    width: 100%;
    margin: 0;
    padding-block: var(--space-3);
    font-weight: var(--weight-semibold);
    border-top: 1px solid var(--line);
    border-radius: 0;
  }
  .cascade :global(summary .meta) {
    margin-inline-start: auto;
  }
  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) min(60%, 29rem);
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) 0;
    border-top: 1px solid var(--line);
    min-width: 0;
  }
  @container (max-width: 580px) {
    .row {
      grid-template-columns: minmax(0, 1fr);
      gap: var(--space-2);
    }
  }
  header {
    display: grid;
    gap: var(--space-1);
    min-width: 0;
    overflow-wrap: anywhere;
  }
  h4 {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .edit {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0 var(--space-3);
    min-width: 0;
  }
  .edit .select,
  .typed {
    flex: 1 1 150px;
    min-width: 0;
  }
  .typed {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .typed .input {
    flex: 1 1 auto;
    min-width: 72px;
    width: 100%;
    font-variant-numeric: tabular-nums;
  }
  .unit {
    color: var(--muted);
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .reset {
    min-height: var(--control-height);
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--ink-2);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    white-space: nowrap;
    cursor: pointer;
  }
  .reset:hover {
    color: var(--ink);
    text-decoration: underline;
    text-underline-offset: 3px;
  }
  .error {
    grid-column: 1 / -1;
    color: var(--danger);
    font-size: var(--text-xs);
    line-height: var(--leading-snug);
  }
</style>
