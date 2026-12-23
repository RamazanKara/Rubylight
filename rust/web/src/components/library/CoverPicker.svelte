<script lang="ts">
  import { tick } from 'svelte';
  import Button from '../Button.svelte';
  import Field from '../Field.svelte';
  import AppCover from './AppCover.svelte';
  import CoverChoices from './CoverChoices.svelte';
  import SteamGridCovers from './SteamGridCovers.svelte';
  import { api } from '../../lib/api';
  import { errorMessage as reason } from '../../lib/errors';
  import { failed } from '../../lib/feedback.svelte';
  import { broughtPicture, coverPath } from './app';
  import { coverFromFile, searchCovers, type CoverCandidate } from './covers';
  import { COVER_STYLE_OPTIONS, isCoverStyle, resolveCoverStyle, type CoverStyle } from './cover-generator';
  import type { AppDraft } from './draft.svelte';

  let {
    draft,
    preview = $bindable(),
  }: {
    draft: AppDraft;
    /** The image chosen in this visit, for as long as the host does not serve it. */
    preview?: string;
  } = $props();

  const uid = $props.id();
  let open = $state(false);
  let query = $state('');
  /** What both services are asked for: the name once nobody types any more. */
  let wanted = $state('');
  /** Counts Enter: it asks again even for the same name, after a failed search for example. */
  let asked = $state(0);
  let results = $state<CoverCandidate[] | null>(null);
  let searchedFor = $state('');
  let searching = $state(false);
  let searchError = $state('');
  /** Key of the cover being stored, or 'upload'. */
  let storing = $state('');
  let fileInput = $state<HTMLInputElement>();
  /** An image chosen in this visit, shown until the host serves it. */
  let chosen = $state<{ path: string; src: string } | null>(null);
  let controller: AbortController | null = null;

  const path = $derived(draft.cover());
  const savedPath = $derived(coverPath(draft.saved));
  const name = $derived(draft.app.name.trim());
  const rawStyle = $derived(draft.text('cover-style'));
  const selectedStyle = $derived<CoverStyle | ''>(isCoverStyle(rawStyle) ? rawStyle : '');
  const autoStyle = $derived(resolveCoverStyle(draft.app.name));
  /** Steam's number finds the right one of two games with the same name. */
  const steam = $derived(wanted === name ? Number(draft.app['steam-id']) || undefined : undefined);
  const playnite = $derived(typeof draft.app['playnite-id'] === 'string' && draft.app['playnite-id'] !== '');

  $effect(() => {
    preview = chosen && chosen.path === path ? chosen.src : undefined;
  });
  // Search 400 ms after the last keystroke.
  $effect(() => {
    if (!open) return;
    const text = query.trim();
    const timer = setTimeout(() => (wanted = text), 400);
    return () => clearTimeout(timer);
  });
  $effect(() => {
    void asked;
    if (open) void search(wanted);
  });
  $effect(() => () => controller?.abort());

  async function search(text: string) {
    controller?.abort();
    const current = new AbortController();
    controller = current;
    if (!text) {
      results = null;
      searching = false;
      searchError = '';
      return;
    }
    searching = true;
    searchError = '';
    try {
      const found = await searchCovers(text, current.signal);
      if (current.signal.aborted) return;
      results = found;
      searchedFor = text;
    } catch (error) {
      if (current.signal.aborted) return;
      results = null;
      searchError = reason(error);
    } finally {
      if (controller === current) searching = false;
    }
  }

  function toggleFinder() {
    open = !open;
    if (open && !query) query = wanted = name;
    if (open) {
      // The search field appears with the panel: bring it into view and focus it.
      void tick().then(() => {
        const input = document.getElementById(`${uid}-query`);
        input?.scrollIntoView({ block: 'center' });
        input?.focus({ preventScroll: true });
      });
    }
  }

  async function choose(candidate: CoverCandidate) {
    storing = candidate.key;
    try {
      const stored = await api.apps.uploadCover(candidate.key, { url: candidate.saveUrl });
      chosen = { path: stored.path, src: candidate.thumb };
      draft.setCover(stored.path);
      open = false;
    } catch (error) {
      failed('Getting the cover failed', error);
    } finally {
      storing = '';
    }
  }

  async function upload(event: Event & { currentTarget: HTMLInputElement }) {
    const input = event.currentTarget;
    const file = input.files?.[0];
    // Choosing the same file again still fires a change.
    input.value = '';
    if (!file) return;
    storing = 'upload';
    try {
      const image = await coverFromFile(file);
      const stored = await api.apps.uploadCover(`upload_${Date.now()}`, { data: image.data });
      chosen = { path: stored.path, src: image.preview };
      draft.setCover(stored.path);
    } catch (error) {
      failed('Uploading the image failed', error);
    } finally {
      storing = '';
    }
  }

  function remove() {
    chosen = null;
    // Desktop goes back to the picture Rubylight brings, which other clients show.
    draft.setCover(savedPath ? broughtPicture(draft.app.name) : (draft.saved['image-path'] ?? ''));
  }
</script>

<div class="picker">
  <div class="head">
    <div class="preview">
      <AppCover
        name={draft.app.name}
        uuid={draft.saved.uuid}
        path={path && path === savedPath ? savedPath : ''}
        src={preview}
        style={selectedStyle}
        alt={name ? `Cover of ${name}` : 'Cover'}
      />
    </div>
    <div class="side">
      {#if path !== savedPath}
        <p class="change">
          {path
            ? `New cover. Save to keep it${playnite ? ' and to set it in Playnite' : ''}.`
            : 'Cover removed. Save to keep the change.'}
        </p>
      {:else if !path}
        <p class="muted change">No custom cover. Devices show the generated cover.</p>
      {/if}

      <div class="actions">
        <Button size="sm" icon="search" disabled={storing !== ''} onclick={toggleFinder}>
          {open ? 'Hide search' : 'Find cover'}
        </Button>
        <Button size="sm" icon="upload" busy={storing === 'upload'} disabled={storing !== ''} onclick={() => fileInput?.click()}>
          Upload image
        </Button>
        {#if path}
          <Button size="sm" variant="ghost" disabled={storing !== ''} onclick={remove}>Remove cover</Button>
        {/if}
      </div>
    </div>
  </div>
  <div class="style-field">
    <Field
      label="Generated cover"
      id="{uid}-cover-style"
      hint={selectedStyle ? 'Shown whenever this app has no custom cover image.' : `Automatic picks “${COVER_STYLE_OPTIONS.find((o) => o.value === autoStyle)?.label ?? autoStyle}” from the title.`}
    >
      <select
        id="{uid}-cover-style"
        class="select"
        value={selectedStyle}
        onchange={(event) => draft.setText('cover-style', event.currentTarget.value)}
      >
        {#each COVER_STYLE_OPTIONS as option (option.value)}
          <option value={option.value}>{option.label}</option>
        {/each}
      </select>
    </Field>
  </div>
  <input
    bind:this={fileInput}
    class="visually-hidden"
    type="file"
    accept="image/*"
    tabindex="-1"
    aria-label="Upload image"
    onchange={upload}
  />

  {#if open}
    <div class="finder">
      <Field label="Game name" id="{uid}-query">
        <input
          id="{uid}-query"
          class="input"
          type="search"
          autocomplete="off"
          spellcheck="false"
          bind:value={query}
          onkeydown={(event) => {
            // Enter searches now instead of saving the app.
            if (event.key === 'Enter') {
              event.preventDefault();
              wanted = query.trim();
              asked += 1;
            }
          }}
        />
      </Field>
      <SteamGridCovers query={wanted} {asked} {steam} {storing} onchoose={choose} />
      <section class="service" aria-label="IGDB">
        <p class="muted change">Covers from IGDB, found through LizardByte’s GameDB.</p>
        <div aria-live="polite">
          {#if searching}
            <p class="muted state">Searching…</p>
          {:else if searchError}
            <p class="notice danger">Searching GameDB failed: {searchError}</p>
          {:else if results && results.length === 0}
            <p class="muted state">No covers found for “{searchedFor}”.</p>
          {/if}
        </div>
        {#if results && results.length > 0}
          <CoverChoices covers={results} label="Covers from IGDB" {storing} onchoose={choose} />
        {/if}
      </section>
    </div>
  {/if}
</div>

<style>
  .picker {
    container-type: inline-size;
    display: grid;
    gap: var(--space-4);
    min-width: 0;
  }
  /* The cover sits top-aligned beside its actions; the fallback style field sits cleanly below. */
  .head {
    display: grid;
    grid-template-columns: 76px minmax(0, 1fr);
    gap: var(--space-4);
    align-items: start;
  }
  .side {
    display: grid;
    gap: var(--space-3);
    min-width: 0;
  }
  .side .actions {
    display: grid;
    justify-items: stretch;
  }
  @container (max-width: 240px) {
    .head {
      grid-template-columns: minmax(0, 120px);
    }
  }
  .preview {
    width: 100%;
    --radius: var(--radius-sm);
  }
  .change {
    font-size: var(--text-xs);
    line-height: 1.45;
  }
  .actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .finder {
    display: grid;
    gap: var(--space-4);
    padding-top: var(--space-3);
    border-top: 1px solid var(--line);
  }
  .service {
    display: grid;
    gap: var(--space-3);
    min-width: 0;
  }
  .state {
    font-size: var(--text-sm);
  }
</style>
