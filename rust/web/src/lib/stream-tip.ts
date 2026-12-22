// The words of Home's stream tip (docs/everyday-use.md, "Stream tips"): the sentence, its buttons
// and the numbers behind it. The host decides what to say (`/api/advice`).
import type { StreamTip, StreamTipAnswer, StreamTipSide } from './api';

/** One decimal below 10, where a tenth still says something. A number, so the page writes it with its language's decimal sign. */
function number(value: number): number {
  return Math.abs(value) < 9.95 ? Math.round(value * 10) / 10 : Math.round(value);
}

export const mbps = (kbps: number) => `${number(kbps / 1000)} Mbps`;

export function tipText(tip: StreamTip): string {
  const from = mbps(tip.from_kbps);
  return tip.missed
    ? `${from} did not bring what was expected on ${tip.device}. Go back to ${mbps(tip.to_kbps)}?`
    : `Pictures were lost in ${tip.now.troubled} of the last ${tip.now.streams} streams at ${from} to ${tip.device}.`;
}

/** The tip's two buttons, the change first. */
export function tipChoices(tip: StreamTip): { label: string; answer: StreamTipAnswer }[] {
  const to = mbps(tip.to_kbps);
  if (tip.missed) return [
    { label: `Go back to ${to}`, answer: 'accept' },
    { label: `Keep ${mbps(tip.from_kbps)}`, answer: 'dismiss' },
  ];
  // "Try" says that nothing was measured at the new bitrate yet.
  return [
    { label: tip.other ? `Switch to ${to}` : `Try ${to}`, answer: 'accept' },
    { label: 'No thanks', answer: 'dismiss' },
  ];
}

/** One line for each bitrate that was measured. */
export function tipNumbers(tip: StreamTip): string[] {
  const line = (kbps: number, side: StreamTipSide) => {
    const streams = `${mbps(kbps)} · Streams: ${side.streams} · ${side.minutes} min`;
    return side.lossy == null ? streams : `${streams} · Pictures lost in ${number(side.lossy / 10)} % of the seconds`;
  };
  return [line(tip.from_kbps, tip.now), ...(tip.other ? [line(tip.to_kbps, tip.other)] : [])];
}
