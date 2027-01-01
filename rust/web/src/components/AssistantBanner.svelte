<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../lib/api';
  import { ASSISTANT_PAGE, hotkey, timeLeft, type AssistantStatus } from '../lib/assistant';
  import { failed } from '../lib/feedback.svelte';
  import { poll } from '../lib/format';
  import Banner from './Banner.svelte';
  import Button from './Button.svelte';

  let { waiting }: { waiting: boolean } = $props();
  let status = $state<AssistantStatus | null>(null);
  const control = $derived(status?.agent?.active ? status.agent : null);
  const grant = $derived(status?.grant);
  let latest = 0;
  let alive = true;
  async function refresh() {
    if (!alive || document.hidden) return;
    const run = ++latest;
    try {
      const current = await api.assistant.status();
      if (alive && !document.hidden && latest === run) status = current;
    } catch {
      // Keep the emergency controls available while the connection recovers.
    }
  }
  onMount(() => {
    const stop = poll(refresh, 3000);
    return () => {
      alive = false;
      stop();
    };
  });
  async function stop(action: 'end' | 'pause_agent' | 'takeover_agent') {
    ++latest;
    try {
      if (action === 'end') await api.assistant.click({ action });
      else await api.workstations.agentAction(action);
      await refresh();
    } catch (error) {
      failed('Could not end access', error);
    }
  }
</script>

<svelte:window onfocus={refresh} />
<svelte:document onvisibilitychange={refresh} />
<Banner
  tone={waiting ? 'accent' : 'info'}
  title={control ? (control.signed_in ? 'Using your signed-in desktop' : 'Using the separate display')
    : grant ? 'Reading stream measurements' : waiting ? 'An AI assistant is waiting for you' : 'AI assistant'}
  live
>
  {#if control}
    <span data-screen-control></span>{timeLeft(control.remaining_seconds)} left · Press <kbd>{hotkey(control.hotkey)}</kbd> to take over.
  {:else if grant}
    {timeLeft(grant.remaining_seconds)} left{grant.rights.log ? ' · Filtered logs' : ''}{grant.rights.suggest ? ' · Suggestions' : ''}
  {/if}
  {#snippet actions()}
    <Button size="sm" href={ASSISTANT_PAGE}>{waiting ? 'Review' : 'Activity'}</Button>
    {#if control}
      <Button size="sm" onclick={() => void stop('pause_agent')}>Pause</Button>
      <Button size="sm" variant="danger" onclick={() => void stop('takeover_agent')}>Take over</Button>
    {:else if grant}
      <Button size="sm" onclick={() => void stop('end')}>End access</Button>
    {/if}
  {/snippet}
</Banner>
