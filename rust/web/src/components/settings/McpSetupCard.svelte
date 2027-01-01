<script lang="ts">
  import type { AssistantStatus } from '../../lib/assistant';
  import Button from '../Button.svelte';
  import CopyButton from '../CopyButton.svelte';

  let { status, retry }: { status: AssistantStatus; retry: () => void } = $props();
  const setup = $derived(status.local ? status.setup : null);
</script>

{#if status.connected}
  <p class="connected" role="status">{status.grant || status.agent?.active ? 'Connected' : 'Connected · No access yet'}</p>
{:else}
  <section aria-labelledby="connect-assistant">
    <h3 id="connect-assistant">Connect an assistant</h3>
    <div class="card">
      {#if !status.local}
        <p>Open Settings → AI assistant in the Rubylight console on the PC to connect an assistant.</p>
      {:else if setup}
        <div class="row"><span>Add to</span>
          <div class="options">
            <Button size="sm" href={setup.cursor}>Cursor</Button>
            <Button size="sm" href={setup.vscode}>VS Code</Button>
          </div>
        </div>
        <div class="row"><span>Copy command</span>
          <div class="options">
            <CopyButton label="Claude Code" what="Claude Code command" value={setup.claude_code} showLabel />
            <CopyButton label="Codex" what="Codex command" value={setup.codex} showLabel />
            <CopyButton label="Other" what="Assistant command" value={setup.other} showLabel />
          </div>
        </div>
      {:else}
        <div class="row"><span>Rubylight could not find its assistant helper. Repair the installation and try again.</span><Button size="sm" onclick={retry}>Retry</Button></div>
      {/if}
    </div>
    {#if setup}
      <p class="hint">Confirm in your assistant. If you already added Rubylight, remove its old entries in the assistant’s MCP settings first.</p>
    {/if}
  </section>
{/if}

<section aria-labelledby="try-asking">
  <h3 id="try-asking">Try asking</h3>
  <div class="card">
    {#each ['Why does my stream stutter?', ...(status.separate_available && status.target !== 'desktop' ? ['Fill in the test form on my separate display.'] : [])] as prompt (prompt)}
      <div class="row"><span>“<bdi>{prompt}</bdi>”</span><CopyButton label={`Copy “${prompt}”`} value={prompt} what="Question" /></div>
    {/each}
  </div>
</section>

<style>
  p, h3 { margin: 0; }
  section { display: grid; gap: var(--space-2); }
  h3 { font-weight: var(--weight-semibold); font-size: var(--text); }
  .card { border: 1px solid var(--line); background: var(--panel); border-radius: var(--radius); }
  .row, .options { display: flex; align-items: center; flex-wrap: wrap; gap: var(--space-2); }
  .row, .card > p { padding: var(--space-3) var(--space-4); }
  .row { justify-content: space-between; }
  .row + .row { border-top: 1px solid var(--line); }
  .row > span { flex: 1; }
  .hint, .connected { color: var(--muted); font-size: var(--text-sm); }
</style>
