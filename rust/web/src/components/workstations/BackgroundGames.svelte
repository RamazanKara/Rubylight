<script lang="ts">
  import type { BackgroundStart } from '../../lib/background-start';
  import { settingLink } from '../../lib/quick-switch';
  import type { IsolatedGame, WorkstationStatus } from '../../lib/workstations';
  import Button from '../Button.svelte';
  import WorkSection from './WorkSection.svelte';

  let { mode, start, isolated = false, game, busy = false, disabled = false, onstop }: {
    mode: WorkstationStatus['background_mode'];
    /** Whether a game can start in the background now, and why not. */
    start?: BackgroundStart;
    /** The host can keep a game's picture, sound and controller to its own Windows session. */
    isolated?: boolean;
    game?: IsolatedGame;
    busy?: boolean;
    disabled?: boolean;
    onstop?: () => Promise<void> | void;
  } = $props();

  const STEPS: Record<IsolatedGame['step'], string> = {
    starting: 'Starting or closing',
    connecting: 'Connecting',
    playing: 'Playing',
    paused: 'Paused',
    closing: 'Closing',
  };
  const label = $derived(game ? STEPS[game.step] : mode === 'coop_helper' ? 'Co-op helper'
    : mode === 'invalid' ? 'Choose a mode' : isolated ? 'Separate Windows session' : 'Off');
  const device = $derived(game?.device ?? 'A device');
  const title = $derived(game?.app ?? 'a game');
</script>

{#if mode || game}
  <WorkSection title="Background games" meta={label} attention={mode === 'invalid' || game?.stuck === true}>
    {#if game}
      <p>
        {#if game.step === 'starting'}
          A background game is starting or closing in its own Windows session.
        {:else if game.stuck}
          The last background game doesn’t close. Save your work and sign out of Windows on this PC to end it. Until then, the second desktop, other background games and automatic updates wait.
        {:else if game.step === 'closing'}
          The last background game is still closing. The second desktop and other background games wait for it.
        {:else if game.step === 'paused'}
          {device} left {title}. The game stays open for a few minutes so that the device can come back.
        {:else}
          {device} plays {title} in its own Windows session. You don’t see or hear it on this PC.
        {/if}
      </p>
      {#if onstop}
        <Button size="sm" variant="danger" {busy} {disabled} onclick={() => void onstop()}>Quit game</Button>
      {/if}
    {:else}
      <p>
        {#if mode === 'workstation' && isolated}
          A device can play a game in a Windows session of its own while you use this PC. The second desktop and a background game can’t run at the same time.
        {:else if start?.reason}
          {start.reason}
        {:else if mode === 'workstation'}
          Games stay closed in this mode until Games in the background is on in second desktop setup and its checks pass. For supported games, you can also choose Co-op helper and save.
        {:else if mode === 'coop_helper'}
          You selected Co-op helper for supported background games on this PC.
        {:else}
          Choose a valid mode and save before starting a background game.
        {/if}
      </p>
      <Button size="sm" href={settingLink('background_mode')}>Background game mode</Button>
    {/if}
  </WorkSection>
{/if}

<style>
  p { max-width: 70ch; margin-bottom: var(--space-4); color: var(--ink-2); font-size: var(--text-sm); }
</style>
