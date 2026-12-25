import { cubicOut } from 'svelte/easing';
import type { TransitionConfig } from 'svelte/transition';

/** A duration token as the browser resolved it, in milliseconds; 0 without one, and under reduced motion. */
function milliseconds(value: string): number {
  const number = parseFloat(value);
  if (!Number.isFinite(number)) return 0;
  return value.trim().endsWith('ms') ? number : number * 1000;
}

/** How long a duration token (`--duration-fast`, …) lasts here; 0 under reduced motion. */
export function lasting(node: Element, token: string): number {
  return milliseconds(getComputedStyle(node).getPropertyValue(token));
}

/** What closes fades out where it stands: nobody waits for something that is already done. */
export function leave(node: Element, { instant = false } = {}): TransitionConfig {
  return { duration: instant ? 0 : lasting(node, '--duration-fast'), css: (t) => `opacity: ${t};` };
}

/**
 * A row that a choice above it brings or takes away: the list opens for it and closes behind it, so the
 * rows below glide instead of jumping. Use it as `transition:reveal`. Svelte plays it for a row that joins
 * or leaves a list that is already there, never for a page that opens.
 */
export function reveal(node: HTMLElement): TransitionConfig {
  const duration = lasting(node, '--duration-base');
  if (duration === 0) return { duration: 0 };
  const height = node.offsetHeight;
  return {
    duration,
    easing: cubicOut,
    css: (t) => `overflow: clip; height: ${t * height}px; opacity: ${t};`,
  };
}
