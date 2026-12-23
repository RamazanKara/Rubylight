<script lang="ts">
  /** Covers found for a game, each a button that takes it. */
  import type { CoverCandidate } from './covers';

  let {
    covers,
    label,
    storing,
    onchoose,
  }: {
    covers: CoverCandidate[];
    label: string;
    /** Key of the cover being stored; nothing can be pressed meanwhile. */
    storing: string;
    onchoose: (cover: CoverCandidate) => void;
  } = $props();
</script>

<ul class="results" aria-label={label}>
  {#each covers as candidate (candidate.key)}
    <li>
      <button
        type="button"
        class="candidate"
        disabled={storing !== ''}
        aria-busy={storing === candidate.key}
        title={candidate.name}
        onclick={() => onchoose(candidate)}
      >
        <span class="thumb">
          <img src={candidate.thumb} alt="" loading="lazy" />
          {#if storing === candidate.key}<span class="spinner" aria-hidden="true"></span>{/if}
        </span>
        <span class="candidate-name">{candidate.name}</span>
        <span class="visually-hidden">Use this cover</span>
      </button>
    </li>
  {/each}
</ul>

<style>
  .results {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(72px, 1fr));
    gap: var(--space-3) var(--space-2);
    max-height: 420px;
    overflow-y: auto;
    margin: 0;
    padding: 2px;
    list-style: none;
  }
  .candidate {
    display: grid;
    gap: var(--space-1);
    width: 100%;
    padding: 0;
    border: 0;
    background: none;
    text-align: start;
    cursor: pointer;
  }
  .candidate:disabled {
    cursor: default;
  }
  .thumb {
    position: relative;
    display: block;
    aspect-ratio: 2 / 3;
    overflow: hidden;
    border-radius: var(--radius);
    background: var(--sunken);
  }
  .candidate:hover:not(:disabled) .thumb {
    box-shadow: var(--ring-selected);
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .candidate:disabled:not([aria-busy='true']) .thumb img {
    opacity: 0.6;
  }
  .spinner {
    position: absolute;
    inset: 0;
    margin: auto;
    width: 20px;
    height: 20px;
    border: 2px solid var(--panel);
    border-right-color: transparent;
    border-radius: 50%;
    animation: spin var(--spin-duration) linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .candidate-name {
    font-size: var(--text-xs);
    line-height: 1.3;
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
  }
</style>
