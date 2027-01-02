// First-run onboarding flow decisions shared by Setup.svelte and its unit tests.
import type { Metadata } from '../lib/api';

/**
 * Whether first-run setup continues to Step 2 ("Pair your first device") after creating the
 * account. Someone who already has paired devices (import or reinstall) goes straight to Home.
 */
export function shouldOfferPairStep(metadata: Pick<Metadata, 'paired_devices' | 'enable_pairing'> | null | undefined): boolean {
  if (!metadata) return false;
  if ((metadata.paired_devices ?? 0) > 0) return false;
  return metadata.enable_pairing !== false;
}

/** Formats remaining QR code seconds as `M:SS` (e.g. `3:00`). */
export function formatCountdown(seconds: number): string {
  const clamped = Math.max(0, Math.ceil(seconds));
  return `${Math.floor(clamped / 60)}:${String(clamped % 60).padStart(2, '0')}`;
}
