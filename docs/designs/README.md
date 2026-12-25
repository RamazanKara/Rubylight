# Design Specifications (`docs/designs/`)

Internal engineering design specifications for Rubylight and Nightjar 7.x and 8.0 features.

> **Source-of-truth note for contributors and AI agents:** Documents here are point-in-time planning and architecture records (many were written before implementation). For current wire contracts, module paths, and live behaviour, always consult the living docs first:
> - [Host code map](../code-map.md) and [Nightjar code map](../../client/docs/code-map.md)
> - [Control messages](../control-messages.md), [Native API v1](../native-api.md), and [HTTP API](../api.md)
> - [Host configuration](../configuration.md) and [Nightjar settings](../../client/docs/settings.md)

## Index

| Spec | Topic | Status |
| --- | --- | --- |
| [00-protocol-reservations.md](00-protocol-reservations.md) | Protocol ID, capability & Native API reservation table | Active reference |
| [09-host-hub-sync.md](09-host-hub-sync.md) | Host Hub Sync (`hub.sync`) | Shipped (7.0+) |
| [10-couch-party-audio.md](10-couch-party-audio.md) | Couch Party Audio routing & spatial mix (`0x554C`) | Shipped (7.0+) |
| [15-away-wake-relay.md](15-away-wake-relay.md) | Away Wake Relay over Traverse (`wake.relay`) | Shipped (7.0+) |
| [30-automatic-mouse-mode.md](30-automatic-mouse-mode.md) | Automatic mouse mode | Design / review |
| [30-native-desktop-decoders.md](30-native-desktop-decoders.md) | Native FFmpeg-free desktop decoders (Vulkan/D3D12/VA-API/V4L2/VT) | Shipped (7.x, setting-gated) |
| [30-r71-parity.md](30-r71-parity.md) | Rubylight 7.1 parity (Waves 1–5) | In progress / design |
| [31-vdd-in-driver-encode-and-throughput.md](31-vdd-in-driver-encode-and-throughput.md) | In-driver virtual display encoding & host encoder throughput | Design / roadmap |
| [32-workstation-mode.md](32-workstation-mode.md) | Workstation Mode for Rubylight and Nightjar 8.0 | Windows feasibility checks in progress |
| [34-android-passthrough-format.md](34-android-passthrough-format.md) | Android passthrough format selection and Opus fallback | Implemented, awaiting device verification |
| [35-touch-preset-transfer.md](35-touch-preset-transfer.md) | Move saved Android touch presets by file or paired PC | Implemented, awaiting device verification |
| [36-touch-gyro.md](36-touch-gyro.md) | Android gyro aiming for Look touch zones | Implemented, awaiting device verification |
| [37-fold-display.md](37-fold-display.md) | Follow a foldable's active screen on a per-client virtual display (#275) | Proposed for the release after 8.0.2 |
| [38-magnifier.md](38-magnifier.md) | Magnifier lens over the stream (nightjar #309) | In progress |
| [39-stream-advice.md](39-stream-advice.md) | Stream tips: one suggestion from a device's own streams | Implemented, awaiting device verification |
| [41-hdr-picture.md](41-hdr-picture.md) | HDR for games that ask the graphics card instead of Windows | Implemented, awaiting device verification |
| [42-frame-generation.md](42-frame-generation.md) | Pictures between the stream's pictures, predicted on the device | In progress |

## Finished designs

Nobody works from the 7.0 designs below any more: they are built, built in part, replaced or, for 07, not built. The guides and the [status table](../status.md) say what each feature does now and what was [left out](../status.md#left-out-of-the-70-designs). The texts stay readable as of 8.0.1:

[01 Console look](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/01-ui-rubylight-studio.md), [02 Nightjar look](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/02-ui-nightjar-glass.md), [03 Launch curtain](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/03-launch-curtain.md), [04 Frame Warp 2](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/04-frame-warp-2.md), [05 Stream DVR](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/05-stream-dvr.md), [06 HDR to SDR](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/06-hdr-sdr-tonemap.md), [07 Hardware checks](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/07-hw-verify.md), [08 Quick Suspend](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/08-quick-suspend.md), [11 Stream Doctor](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/11-stream-doctor.md), [12 Phone safe area](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/12-phone-safe-area.md), [13 Controller editor](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/13-client-input-deck.md), [14 Window streaming, replaced by 32](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/14-coherence-workstation.md), [16 Final polish](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/16-ui-final-polish.md), [17 Cold start, errors and repair](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/17-ux-craft-and-resilience.md), [18 Demos and videos](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/18-showcase-demos-and-videos.md), [19 Websites](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/19-websites-10-of-10.md), [20 READMEs](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/20-readmes-and-docs-10-of-10.md), [21 Desktop client and NVENC speed](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/21-desktop-perf-and-nvenc.md), [22 Launch warnings and encoder load](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/22-vibepollo-parity-core.md), [23 Dolby RTSP](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/23-vibepollo-dolby-rtsp.md), [24 USB forwarding](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/24-usb-forwarding-convenience.md), [25 PlayStation speaker](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/25-ps-speaker-pcm-and-bt.md), [26 Steam Controller 2026](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/26-steam-controller-2026.md), [27 Hardening](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/27-security-and-privacy-hardening.md), [28 Capture GPU and power](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/28-host-capture-gpu-and-power.md), [29 Android pacing and WebRTC](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/29-android-pacing-and-transport.md).
