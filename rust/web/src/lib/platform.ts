export * from './host-platform';

/** What a Mac host can't do yet. The host's own words where it has them. */
export const MAC_UNAVAILABLE = {
  work: "The second desktop isn't available on macOS yet.",
  usb: "USB devices aren't available on macOS yet.",
} as const;
