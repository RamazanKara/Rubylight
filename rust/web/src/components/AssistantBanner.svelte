<script lang="ts">
  // On every page: an AI assistant waits for the owner, or has access right now.
  import { ASSISTANT_PAGE } from '../lib/assistant';
  import Banner from './Banner.svelte';
  import Button from './Button.svelte';

  let { waiting }: { /** It asks for access or suggests a setting; otherwise it only has access. */ waiting: boolean } = $props();
</script>

<Banner
  tone={waiting ? 'accent' : 'info'}
  title={waiting ? 'An AI assistant is waiting for you' : 'An AI assistant has access to your stream measurements'}
  live
>
  {#if waiting}
    It asks for access to stream measurements, or suggests a setting. Nothing happens until you decide.
  {:else}
    You allowed it for an hour. You can see what it read, and end the access.
  {/if}
  {#snippet actions()}
    <Button size="sm" variant={waiting ? 'primary' : 'secondary'} href={ASSISTANT_PAGE}>{waiting ? 'Review' : 'Show'}</Button>
  {/snippet}
</Banner>
