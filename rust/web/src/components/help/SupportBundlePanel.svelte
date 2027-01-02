<script lang="ts">
  import { macHost } from '../../lib/platform';
  // Reporting a problem: Rubylight's logs and diagnostics in one download, with addresses, names and
  // game titles replaced by marks, and the form it goes into. The crash memory dump comes only when
  // asked for.
  import Button from '../Button.svelte';
  import Panel from '../Panel.svelte';
  import Toggle from '../Toggle.svelte';
  import { reportUrl } from './report';
  import { api, type Metadata } from '../../lib/api';

  let { metadata }: { metadata: Metadata | null } = $props();
  let includeDump = $state(false);
</script>

<Panel id="support" title="Report a problem" collapsible description="For crashes and other problems, download the support bundle.">
  <div class="stack">
    <p class="note">Download the support bundle, open a report, say what happened and drop the file in. It holds Rubylight’s logs, setup’s log and diagnostics. Addresses, user and device names and game titles are replaced by marks such as [lan‑ip] or [app‑1].</p>
    <div class="stack">
      {#if !macHost}
      <Toggle
        label="Include the crash memory dump"
        hint="A memory dump can hold anything Rubylight had in memory, such as names, addresses and passwords. Include it only when asked, and share it privately."
        bind:checked={includeDump}
      />
      {/if}
      <div class="row">
        <Button href={includeDump ? api.logs.supportBundleWithDumpUrl : api.logs.supportBundleUrl} icon="download">Download support bundle</Button>
        <Button href={reportUrl(metadata)} target="_blank" icon="external">Open a report</Button>
      </div>
    </div>
    <p class="note">Reports are on GitHub, where everyone can read them. You need a free account there. The form already names your version, system and graphics card.</p>
  </div>
</Panel>

<style>
  .note {
    font-size: var(--text-sm);
    color: var(--muted);
  }
</style>
