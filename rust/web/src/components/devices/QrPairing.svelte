<script lang="ts">
  import FailureText from '../FailureText.svelte';
  // The pairing QR code: a one-time PIN and passphrase that work once for three minutes, with
  // this PC's certificate fingerprint. It is asked for only while it can be seen. A code keeps
  // the access it was made with. The host shows it again for the same access while it has a
  // minute left, so two tabs show the same code. A one-time PIN made for Artemis never replaces it.
  import { onDestroy, onMount, untrack, type Snippet } from 'svelte';
  import Button from '../Button.svelte';
  import CopyButton from '../CopyButton.svelte';
  import type { AccessDuration, PairingAccess } from '../../lib/api';
  import { loopback } from '../../lib/guests';
  import { QrRequest } from './qr-request.svelte';
  import { SAMPLE_QR } from './sample-qr';

  let {
    access,
    period = 'never',
    first = false,
    lock,
    lockNote = '',
  }: {
    access?: PairingAccess;
    period?: AccessDuration;
    /** No device is paired: the host gives the next one Everything, but only by a code made since. */
    first?: boolean;
    /** Pairing can't happen yet: a sample code shows behind this (the one-click way to allow it), and no code is made. */
    lock?: Snippet;
    /** Why, beside the code. */
    lockNote?: string;
  } = $props();

  /** Seconds a code lasts: the time line under it is full at this. */
  const LIFETIME = 180;
  const uid = $props.id();
  let root = $state<HTMLElement>();
  let inView = $state(false);
  let pageShown = $state(true);
  const request = new QrRequest();
  let now = $state(Date.now());
  const { codes, busy, error, code } = $derived(request);
  const left = $derived(code ? Math.max(0, Math.ceil((request.expires - now) / 1000)) : 0);
  const expired = $derived(request.expired(now));
  const countdown = $derived(`${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}`);
  // The host renders the code; showing it as an image keeps its markup inert.
  const image = $derived(code ? `data:image/svg+xml;charset=utf-8,${encodeURIComponent(code.svg)}` : '');

  $effect(() => {
    if (!code || expired) return;
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  onDestroy(() => request.dispose());
  async function create() {
    await request.create(access, period);
    now = Date.now();
  }
  onMount(() => {
    if (typeof IntersectionObserver === 'undefined') {
      inView = true;
      return;
    }
    const observer = new IntersectionObserver((entries) => (inView = entries.some((entry) => entry.isIntersecting)));
    if (root) observer.observe(root);
    const page = () => (pageShown = document.visibilityState === 'visible');
    page();
    document.addEventListener('visibilitychange', page);
    return () => {
      observer.disconnect();
      document.removeEventListener('visibilitychange', page);
    };
  });
  // On sight, and when what a code would give changes while in sight. An expired code waits for
  // Show a new code, so a code left open in a tab is not renewed for nobody.
  $effect(() => {
    if (!inView || !pageShown || lock) return;
    void access;
    void period;
    void first;
    untrack(() => {
      if (!expired) void create();
    });
  });
</script>

<div class="qr" bind:this={root}>
  <div class="frame" class:expired={expired && !lock} class:locked={Boolean(lock)} aria-busy={busy && !code}>
    {#if lock}
      <svg class="sample" viewBox={SAMPLE_QR.box} width="240" height="240" shape-rendering="crispEdges" aria-hidden="true"><path d={SAMPLE_QR.path} /></svg>
      <div class="again">{@render lock()}</div>
    {:else if code}
      <img src={image} alt="Pairing QR code for {code.address}" width="240" height="240" />
    {:else}
      <span class="blank" aria-hidden="true"></span>
    {/if}
    {#if expired && !lock}
      <div class="again"><Button variant="primary" size="sm" {busy} onclick={create}>Show a new code</Button></div>
    {/if}
  </div>
  <div class="details" aria-live="polite">
    {#if lock}
      <p class="muted">{lockNote}</p>
    {:else if error}
      <div class="error" role="alert"><FailureText title="The QR code could not be made." detail={error} /></div>
      <div><Button size="sm" {busy} onclick={create}>Try again</Button></div>
    {:else if !code}
      <p class="muted">Making a code…</p>
    {:else if expired}
      <p><strong>This code expired.</strong> Codes last three minutes and work once.</p>
    {:else}
      <!-- The code's time runs out under its countdown; the words say the same. -->
      <div class="expiry">
        <p class="muted" aria-live="off">Works once, for <span class="num">{countdown}</span>.</p>
        <span class="time" aria-hidden="true"><span style:inline-size="{Math.min(100, (left / LIFETIME) * 100)}%"></span></span>
      </div>
      <div class="actions">
        <CopyButton value={code.uri} label="Copy pairing link" what="the pairing link" showLabel />
        <!-- On this PC nothing opens it: the app is on the device that plays. -->
        {#if !loopback(location.hostname)}<Button size="sm" href={code.uri}>Open in Nightjar</Button>{/if}
      </div>
    {/if}
    {#if codes.length > 1 && !lock}
      <label for="{uid}-address">Address your device reaches</label>
      <select id="{uid}-address" class="select" bind:value={request.chosen}>
        {#each codes as option (option.address)}<option value={option.address}>{option.address}</option>{/each}
      </select>
    {/if}
  </div>
</div>

<style>
  .qr {
    display: grid;
    gap: var(--space-4);
    inline-size: min(100%, 280px);
  }
  /* The code on its own paper in both themes, with a quiet zone a camera needs around it. */
  .frame {
    position: relative;
    width: 280px;
    max-width: 100%;
    height: 280px;
    padding: calc(var(--space-4) + var(--space-1));
    border-radius: var(--radius-xl);
    background: var(--qr-paper);
    box-shadow: var(--edge), var(--shadow-raised);
  }
  .expiry {
    display: grid;
    gap: var(--space-2);
  }
  .time {
    display: block;
    inline-size: 100%;
    height: 4px;
    overflow: hidden;
    border-radius: var(--radius-pill);
    background: var(--control);
  }
  .time span {
    display: block;
    height: 100%;
    border-radius: var(--radius-pill);
    background: var(--ink-2);
    transition: inline-size var(--duration-slow) linear;
  }
  /* No code is made while it is turned off: its place is a quiet panel, never white paper in the dark theme. */
  .frame.locked {
    background: var(--sunken);
    box-shadow: none;
  }
  .sample {
    color: var(--muted);
    fill: currentColor;
    opacity: 0.16;
  }
  img,
  .sample,
  .blank {
    display: block;
    width: 100%;
    height: 100%;
    image-rendering: pixelated;
  }
  .blank {
    border-radius: var(--radius-sm);
    background: var(--skeleton);
  }
  .expired img {
    opacity: 0.12;
  }
  .frame:not(.expired) img {
    animation: appear var(--duration-slow) var(--ease-enter);
  }
  @keyframes appear {
    from { opacity: 0; }
  }
  .again {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
  }
  .details {
    display: grid;
    gap: var(--space-3);
    min-width: 0;
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .actions > :global(*) { flex: 1 1 auto; }
  .error {
    color: var(--danger);
  }
  @media (prefers-reduced-motion: reduce) {
    .frame:not(.expired) img { animation: none; }
    .time span { transition: none; }
  }
</style>
