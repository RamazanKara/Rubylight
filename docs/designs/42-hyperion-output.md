# Local Hyperion output

23 December 2026. Changes to [RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight), GPL-3.0-only. See [NOTICE](../../NOTICE).

Reuse the D3D12 conversion input for ambient lighting. Avoid a second desktop capture. Off by default. When enabled the extra dispatch samples seven fixed zones, reads back 28 bytes asynchronously and sends colours to local Hyperion at up to 50 Hz. This costs GPU time. No client protocol, permission, discovery, dependency or persistent PC change is required.

The config catalog owns the switch and generated documentation and console schema. The stream config module resolves device and app overrides at launch. Only the main stream can opt in. Rebuild uses its effective config again. Reconnect, resume and device changes resolve the new launch. Monitor and input-only sessions never publish. One local Hyperion priority serves a single lighting setup. Concurrent publishers would contend, so enable only one source.

The graphics converter owns its buffers and a bounded channel. A worker performs loopback I/O without holding a capture or session lock. Slow output drops samples. Last colour expires after 1.2 seconds without refresh. Missing Hyperion or an unsupported conversion path leaves encoding unchanged. Disabling the setting and reconnecting releases output. External automations own lamp power and handover.

Check catalog and override parity, role filtering, cadence and packets. Inspect console and device settings at both widths and themes. Before release, review the integrated diff independently and verify SDR/HDR, fallback, disconnect, resume and switching devices on isolated hardware.
