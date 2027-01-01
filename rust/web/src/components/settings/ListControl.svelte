<script lang="ts">
  import { windowsHost } from '../../lib/platform';
  import { tick } from 'svelte';
  import Button from '../Button.svelte';
  import RemoveButton from '../RemoveButton.svelte';
  import Switch from './Switch.svelte';
  import VoiceApps from './VoiceApps.svelte';
  import type { ConfigValue, PrepCommand } from '../../lib/api';
  import type { Setting } from '../../lib/settings-types';
  import { keepRowFocus } from '../../lib/design/focus';
  import { toCommands, toList, toServerCommands, type ServerCommand } from './values';

  let {
    setting,
    id,
    value,
    onchange,
    describedby,
  }: {
    setting: Setting;
    id: string;
    value: ConfigValue;
    onchange: (value: ConfigValue) => void;
    describedby?: string;
  } = $props();

  const control = $derived(setting.control);
  const label = $derived(setting.label);

  const items = $derived(control.kind === 'list' ? toList(value) : []);
  const commands = $derived(control.kind === 'commands' ? toCommands(value) : []);
  const serverCommands = $derived(control.kind === 'server-commands' ? toServerCommands(value) : []);

  let rowsElement = $state<HTMLElement>();

  async function addRow(next: unknown[]) {
    onchange(next);
    await tick();
    const rows = rowsElement?.querySelectorAll('[data-row]');
    rows?.[rows.length - 1]?.querySelector('input')?.focus();
  }

  const without = <T,>(list: T[], index: number) => list.filter((_, at) => at !== index);

  function setItem(index: number, text: string) {
    onchange(items.map((item, at) => (at === index ? text : item)));
  }
  function setCommand(index: number, change: Partial<PrepCommand>) {
    onchange(commands.map((row, at) => (at === index ? { ...row, ...change } : row)));
  }
  function setServerCommand(index: number, change: Partial<ServerCommand>) {
    onchange(serverCommands.map((row, at) => (at === index ? { ...row, ...change } : row)));
  }
</script>

{#if setting.key === 'voice_chat_apps'}
  <VoiceApps {id} defaults={toList(setting.default)} {items} {label} {onchange} {describedby} />
{:else if control.kind === 'list'}
  <div class="setting-rows" {id} bind:this={rowsElement} {@attach keepRowFocus}>
    {#each items as item, index}
      <div class="item" data-row>
        <input
          class="input mono"
          aria-label="{label}, item {index + 1}"
          autocomplete="off"
          spellcheck="false"
          placeholder={control.placeholder}
          value={item}
          oninput={(event) => setItem(index, event.currentTarget.value)}
        />
        <RemoveButton label="Remove item {index + 1}" onclick={() => onchange(without(items, index))} />
      </div>
    {:else}
      <p class="none">No entries.</p>
    {/each}
    <div><Button size="sm" icon="plus" onclick={() => addRow([...items, ''])}>Add</Button></div>
  </div>
{:else if control.kind === 'commands'}
  <div class="setting-rows" {id} bind:this={rowsElement} {@attach keepRowFocus}>
    {#each commands as row, index}
      <div class="command" data-row>
        <label class="cell">
          <span class="cell-label">{setting.key === 'global_state_cmd' ? 'On resume' : 'Before launch'}<span class="visually-hidden">, command {index + 1}</span></span>
          <input
            class="input mono"
            autocomplete="off"
            spellcheck="false"
            value={row.do}
            oninput={(event) => setCommand(index, { do: event.currentTarget.value })}
          />
        </label>
        <label class="cell">
          <span class="cell-label">{setting.key === 'global_state_cmd' ? 'On pause' : 'After exit'}<span class="visually-hidden">, command {index + 1}</span></span>
          <input
            class="input mono"
            autocomplete="off"
            spellcheck="false"
            value={row.undo}
            oninput={(event) => setCommand(index, { undo: event.currentTarget.value })}
          />
        </label>
        <div class="command-foot">
          {#if windowsHost || row.elevated}
            <label class="check">
              <input
                type="checkbox"
                checked={row.elevated}
                onchange={(event) => setCommand(index, { elevated: event.currentTarget.checked })}
              />
              As administrator
            </label>
          {/if}
          <RemoveButton label="Remove command {index + 1}" onclick={() => onchange(without(commands, index))} />
        </div>
      </div>
    {:else}
      <p class="none">No commands.</p>
    {/each}
    <div>
      <Button size="sm" icon="plus" onclick={() => addRow([...commands, { do: '', undo: '', elevated: false }])}>
        Add command
      </Button>
    </div>
  </div>
{:else if control.kind === 'server-commands'}
  <div class="setting-rows" {id} bind:this={rowsElement} {@attach keepRowFocus}>
    {#each serverCommands as row, index}
      <div class="command" data-row>
        <label class="cell">
          <span class="cell-label">Name<span class="visually-hidden">, command {index + 1}</span></span>
          <input
            class="input"
            autocomplete="off"
            value={row.name}
            oninput={(event) => setServerCommand(index, { name: event.currentTarget.value })}
          />
        </label>
        <label class="cell">
          <span class="cell-label">Command<span class="visually-hidden">{` ${index + 1}`}</span></span>
          <input
            class="input mono"
            autocomplete="off"
            spellcheck="false"
            value={row.cmd}
            oninput={(event) => setServerCommand(index, { cmd: event.currentTarget.value })}
          />
        </label>
        <div class="command-foot">
          {#if windowsHost || row.elevated}
            <label class="check">
              <input
                type="checkbox"
                checked={row.elevated}
                onchange={(event) => setServerCommand(index, { elevated: event.currentTarget.checked })}
              />
              As administrator
            </label>
          {/if}
          <RemoveButton label="Remove command {index + 1}" onclick={() => onchange(without(serverCommands, index))} />
        </div>
      </div>
    {:else}
      <p class="none">No PC commands.</p>
    {/each}
    <div>
      <Button size="sm" icon="plus" onclick={() => addRow([...serverCommands, { name: '', cmd: '', elevated: false }])}>
        Add command
      </Button>
    </div>
  </div>
{:else if control.kind === 'flags'}
  <div class="setting-rows" {id} role="group" aria-label={label}>
    {#each control.options as option (option.value)}
      {@const on = toList(value).includes(option.value)}
      <div class="item">
        <label for="{id}-{option.value}">{option.label}</label>
        <Switch
          id="{id}-{option.value}"
          {describedby}
          checked={on}
          onchange={(checked) => {
            const rest = toList(value).filter((item) => item !== option.value);
            onchange(
              (control.kind === 'flags' ? control.options : [])
                .map((candidate) => candidate.value)
                .filter((name) => (name === option.value ? checked : rest.includes(name))),
            );
          }}
        />
      </div>
    {/each}
  </div>
{/if}

<style>
  .item {
    min-height: var(--control-height);
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--space-2);
  }
  .check {
    min-height: var(--control-height);
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .check input {
    margin: 0;
  }
</style>
