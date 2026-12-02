# 31. In-Driver Virtual Display Encoding and Host Encoder Throughput

## 1. Summary & User Experience

High-resolution, high-refresh streams (4K120/240, 1440p240+) on Rubylight's virtual display currently move every composed frame through two full-screen GPU passes before hardware encoding starts: a D3D11 copy in `WUDFHost` into a cross-process shared texture ring, followed by a D3D12 compute colour-conversion pass in the host process into NV12/P010 before AMF or NVENC sees it. Under heavy 3D game contention, those extra copies, cross-process fences, and host-side AMF/NVENC polling overheads reduce sustained frame throughput and add frame-pacing jitter.

This design introduces:

1. **Zero-copy in-driver encoding inside `rubylight-vdisplay`** (adapted from [punktfunk](https://git.unom.io/unom/punktfunk)'s `pf-vdisplay` architecture, MIT OR Apache-2.0): when a stream runs on a Rubylight virtual display without host-only compositing features, the driver encodes the acquired IddCx swap-chain surface **directly in place** (`Place::Direct` bypass pool) on the swap chain's realtime-priority GPU device and publishes compressed access units (~50–200 KB) to the host over a sealed shared-memory section.
2. **Seamless host-side fallback**: whenever a feature requires host-side frame processing (Couch Menu overlay, Frame Warp 2, RTX HDR / RTX Video, Encoder Focus ROI QP maps, dynamic HDR10+/Dolby Vision metadata, packed 4:4:4, host-side scaling, multi-client shared capture, or physical/window capture), or if the installed driver lacks `CAP_IN_DRIVER_ENCODE` or declines/wedges, Rubylight runs its existing `idd-push` frame ring and host encoder without dropping the stream.
3. **Host-side encoder throughput upgrades** (improving both fallback virtual-display streams and physical displays):
   - AMD AMF: 50 ms `QueryTimeout` on the dedicated `amf-output` thread, bitstream extraction + `AMFBuffer::Release` moved off the session thread onto `amf-output`, `LowLatencyInternal = true` (H.264/HEVC) and `Av1EncodingLatencyMode = LOWEST` by default, high-refresh pipeline depth saturation in `AmfBacklog`, and direct `BGRA`/`RGBA_F16` VCN input with a one-time RDNA4 full-vs-studio range probe.
   - NVIDIA NVENC: direct `NV_ENC_BUFFER_FORMAT_ARGB` (8-bit BGRA) input capability for unscaled overlay-free frames (verified against vendored `nvEncodeAPI.h` SDK 13.0 and fake-driver tests; never claimed as run on NVIDIA hardware), plus `idd-push` default ring depth bumped from 4 to 6 slots (within `MAX_SLOTS = 8`) to eliminate slot starvation when hardware-cursor caching overlaps high-Hz frames.

No user-facing "Experimental" labels, internal codenames, or third-party port names appear in the Console or Nightjar UI. Users simply get higher sustained frame rates and lower GPU contention automatically on Rubylight virtual displays.

---

## 2. Protocol / Capability Contract

### Moonlight & Nightjar Wire Compatibility

- `PROTOCOL_VERSION` and stock Moonlight compatibility are **completely unchanged**. In-driver encoding produces standard Annex-B H.264/HEVC and OBU AV1 access units that flow into Rubylight's existing `VideoPacketizer`, FEC, pacing, LTR header repair, and Stream DVR pipeline.
- No new RTSP, control-stream, or Native API endpoints are required.

### Host ↔ `rubylight-vdisplay` Driver Contract (`rubylight-vdisplay-proto`)

Additive capability-gated extension on `PROTOCOL_VERSION = 1` (older drivers ignore the new capability bit and continue using `idd-push` seamlessly; newer drivers still serve older hosts' `IOCTL_SET_FRAME_RING` / `IOCTL_SET_FENCE_RING`):

- `InfoReply::caps`:
  - `CAP_IN_DRIVER_ENCODE = 1 << 6`: driver supports `IOCTL_SET_ENCODE`, `IOCTL_ENCODE_CTL`, and the sealed AU shared-memory transport.
- `MonitorStatus::flags`:
  - `MONITOR_IN_DRIVER_ENCODE = 1 << 5`: an in-driver encode session is currently active on this monitor.
- New IOCTLs in Rubylight's `0xB00` space:
  - `IOCTL_SET_ENCODE = ctl_code(0xB0F)`: input `SetEncodeRequest` (fixed little-endian layout), output `SetEncodeReply`. Installs an encode session on a monitor owned by the calling process, mapping the host-created unnamed AU section and adopting the duplicated ready event on success (owning nothing on failure).
  - `IOCTL_ENCODE_CTL = ctl_code(0xB10)`: input `EncodeCtlRequest`, no output. Sends control operations to the active encode session:
    - `ENCODE_CTL_REQUEST_KEYFRAME`
    - `ENCODE_CTL_INVALIDATE_REF_FRAMES(first, last)`
    - `ENCODE_CTL_RECONFIGURE_BITRATE(kbps)`
    - `ENCODE_CTL_SET_HDR_META([u8; 28])`
    - `ENCODE_CTL_FLUSH`
    - `ENCODE_CTL_RESET(wire_seq_base)` (bounded stop/detach of a wedged thread + clean reopen on the same section)
    - `ENCODE_CTL_CLOSE(generation)` (generation-scoped stop so a stale closer never stops a newer session)
- Shared AU Section (`rubylight_vdisplay_proto::encode::au`):
  - Magic `"RLAU"` (`0x5541_4C52`), version `1`, 128-byte `AuHeader`, 16 × 48-byte `AuSlot` table (starting at offset 128), 64-byte-aligned bitstream `HeapRing` (starting at offset 896, sized 1 MiB..64 MiB from peak bitrate and fps).
  - Security: unnamed pagefile-backed section + auto-reset ready event with protected SYSTEM-only SDDL (`D:P(A;;GA;;;SY)`), duplicated into `WUDFHost` with `SECTION_MAP_READ | SECTION_MAP_WRITE` and `EVENT_MODIFY_STATE` only.
  - Lock-free single-writer / single-reader protocol: writer copies AU bytes into an unheld heap range, writes slot metadata, `Release`-stores `AuSlot::state = PUBLISHED`, `Release`-stores packed `FrameToken` into `AuHeader::latest`, and signals the ready event. Host `Acquire`-loads `latest` (checking generation), transitions slot `PUBLISHED → READING`, bounds-checks `[offset, offset + len)` inside the heap, copies bytes out, and `Release`-stores `FREE`.

---

## 3. Architecture & Layering

| Layer | Crate / Path | Responsibility |
| --- | --- | --- |
| Wire & Pure Driver State Machines | `rust/drivers/rubylight-vdisplay-proto/src/{control.rs, drain.rs, encode.rs, encode/{au.rs, slots.rs}}` | Fixed-layout wire structs, `AuHeader`/`AuSlot`/`HeapRing`, pure `Slots` (3-slot + `DIRECT` bypass hold) and `Drain` state machines (`#![no_std]` + `alloc`, unit-tested in main workspace CI). |
| Pure Host Routing & Encoder Policy | `rust/core/media-policy/src/{vdd_encode.rs, encoder_policy.rs, encoder_backlog.rs, nvenc.rs}` | Pure eligibility / fallback decision (`vdd_encode::eligibility`), AMF low-latency properties, high-Hz `AmfBacklog` saturation, NVENC direct RGB format policy. |
| UMDF Virtual Display Driver | `rust/drivers/rubylight-vdisplay/driver/src/{direct_3d_device.rs, swap_chain_processor.rs, monitor.rs, control.rs, encode/{mod.rs, section.rs, pool.rs, thread.rs, amf.rs, nvenc.rs}}` | Realtime-priority D3D11 device (`VIDEO_SUPPORT` + `BGRA_SUPPORT`), `Place::Direct` bypass pool holding acquired swap-chain surface (bounded by `BYPASS_HOLD_MS = 100 ms`), `rlvd-encode` worker (`MAX_INFLIGHT = 2`), dynamic-load AMF (`amfrt64.dll`) and NVENC (`nvEncodeAPI64.dll`) zero-copy backends. |
| Host Driver Bridge & AU Reader | `rust/windows/display/src/display/rubylight_vdd.rs`, `rust/windows/graphics/src/{capture/idd_push/vdd.rs, vdd_encode.rs, vdd_encode/{au_reader.rs, section.rs}}` | `IOCTL_SET_ENCODE` / `IOCTL_ENCODE_CTL` client methods, sealed section/event creation & duplication, `AuReader`, `VddEncoderSession`. |
| Host Encoders (Fallback & Physical) | `rust/windows/graphics/src/{amf/{create.rs, output.rs, output_thread.rs, submit.rs, range_probe.rs}, nvenc/{config.rs, encoder.rs, submit.rs, params.rs}}` | 50 ms `amf-output` thread with off-session-thread bitstream copy, direct `BGRA`/`RGBA_F16` AMF input + RDNA4 range probe, direct `ARGB` NVENC input + fake-driver tests. |
| Host Session Wiring | `rust/host/stream/src/stream/video/{mod.rs, setup.rs, run.rs, run/vdd_direct.rs}` | Opens `VddEncoderSession` when eligible, feeds compressed AUs into `InlineSender` / `VideoSender` + Stream DVR, handles dynamic handoff to host `idd-push` fallback on overlay/feature activation or wedge. |

Layering compliance (`tools/arch_check.py`):
- All new Rust modules start with `//!`.
- Zero raw `Config` reads inside `rust/host/stream/src/stream/**` outside `stream/config.rs`.
- All unit tests bind no wildcard sockets.

---

## 4. State Machine, Reconnect Matrix & Dynamic Fallback

### Driver Drain & Zero-Copy Bypass State Machine

1. **Swap-chain drain (`rlvd-swapchain`)** runs `rubylight_vdisplay_proto::drain::step`:
   - When an in-driver `EncodeSession` is active and no host frame ring is overriding it, `Pool::offer` selects `Place::Direct` if `live && owed.may_hold() && may_bypass()` (composed BGRA8 or FP16 surface matching coded size).
   - `FinishedProcessingFrame` runs promptly; the drain worker then waits on `pool.release_event` up to `BYPASS_HOLD_MS = 100 ms` before its next `ReleaseAndAcquireBuffer2` so DWM never reclaims the surface mid-encode.
   - If the wait times out (`hold_timed_out`), `BypassHold` records an owed release (`owed += 1`) and subsequent frames fall back to the 3-slot copy pool until the late release settles the debt.
   - When the desktop goes idle (`Wait::Timeout` while `held`), the drain worker copies the held surface once into a pool slot (`Retain`) so IDR requests or reconnects can re-encode the still picture without waiting for DWM to compose.
2. **In-driver encode worker (`rlvd-encode`)**:
   - Opens AMF or NVENC on the monitor's pooled `ID3D11Device`, runs at MMCSS `Distribution` priority.
   - Drains `Ctl` queue before each step; checks `slot_table` free slots before submitting so back-pressure drops pixels at the pool, never encoded AUs.
   - Keeps up to `MAX_INFLIGHT = 2` frames pipelined (submit before poll whenever room and a frame exist).
   - On `STOP` or `RESET`, waits up to `STOP_BOUND = 250 ms` for the encode thread to join; if wedged in a vendor driver call, detaches the thread, increments `AuHeader::detached`, and reclaims pool slots (`Slots::reclaim`).
3. **Host Fallback & Dynamic Handoff Matrix**:
   - **Eligible at launch**: Host skips creating a host `idd-push` texture ring and host encoder; opens `VddEncoderSession` via `IOCTL_SET_ENCODE`. Hardware cursor separation (`CAP_HARDWARE_CURSOR`) remains fully compatible because it attaches independently on the monitor.
   - **Dynamic host feature activation mid-stream** (e.g., user opens Couch Menu overlay, toggles Frame Warp 2, activates RTX HDR / RTX Video, enables Encoder Focus, or a guest joins): host sends `ENCODE_CTL_CLOSE(generation)`, drops `VddEncoderSession`, lazily initializes the host `idd-push` capture + host `Encoder` continuing `next_wire_frame`, forces an IDR, and streams seamlessly.
   - **Mid-stream mode switch / resize (`0x5532`)**: host updates monitor modes, re-evaluates eligibility, and either issues a fresh `IOCTL_SET_ENCODE` (new generation, replacing the old session cleanly) or switches to host fallback.
   - **Reconnect / Resume**: new session opens cleanly with a new generation; old `ENCODE_CTL_CLOSE(old_gen)` is a no-op if a newer generation already replaced it.
   - **Driver wedge / open refusal**: host detects `SET_ENCODE` failure, `ENCODER_WEDGED`, or `AuFault`; logs a clear diagnostic warning and falls back to the host `idd-push` + host encoder path (never silently switching encoder vendors).
   - **Crash / D0-exit / monitor departure**: `Monitor::teardown()` stops the encode session (bounded `250 ms`), reclaims pool slots, drops `AuSection` handles, and departs the monitor cleanly. No persistent host OS state is mutated beyond the existing `RecoveryJournalV2`-tracked virtual display lease.

### Lock Order (Driver)

No mutex is ever held across an IddCx DDI call, a thread join, or handle `Drop`.
1. `adapter::POWER_GATE` (read on IOCTL)
2. `registry` lookup (cloned `Arc<Monitor>`, dropped immediately)
3. `Monitor::encode` / `Monitor::swap` / `Monitor::ring` (field swap only, dropped before `stop()` / `drop()`).

---

## 5. Settings & Craft

- **Safe default, minimal knobs**: In-driver encoding engages automatically when eligible (`vdd_in_driver_encode = true` default, boolean troubleshooting toggle in `rust/core/config/settings.toml` so users or diagnostics can force the host-side `idd-push` path if ever needed, without adding UI clutter).
- **Zero latency added to the default path**: bypass eliminates one full-screen GPU copy, one cross-process fence hop, and one compute shader pass on every frame.
- **Plain-English diagnostics**: fallback reasons log clearly in host logs and warnings without internal jargon.

---

## 6. Disjoint Slices & Verification Plan

1. **Slice 1 (`rubylight-vdisplay-proto` + `butterpollo-media-policy` + `butterpollo-config`)**:
   - Wire protocol (`encode`, `au`, `slots`, `drain`, IOCTL `0xB0F`/`0xB10`, `CAP_IN_DRIVER_ENCODE`), `DEFAULT_SLOTS = 6`, pure eligibility policy, AMF/NVENC policy & `AmfBacklog` updates, `vdd_in_driver_encode` setting.
   - Verify: `cargo test -p rubylight-vdisplay-proto -p butterpollo-media-policy -p butterpollo-config --locked`.
2. **Slice 2 (`butterpollo-win-graphics` host AMF + NVENC throughput)**:
   - AMF 50 ms `amf-output` thread with off-thread bitstream extraction, direct `BGRA`/`RGBA_F16` AMF input + RDNA4 range probe, NVENC direct `ARGB` input + fake-driver tests.
   - Verify: `nextest run -p butterpollo-win-graphics --locked` (including `nvenc` and `amf` tests), `clippy`, `arch_check.py`.
3. **Slice 3 (`rust/drivers/rubylight-vdisplay`)**:
   - `VIDEO_SUPPORT` D3D11 device flag, `encode/` module (`section`, `pool` with `Place::Direct` bypass, `thread`, `amf`, `nvenc`), `swap_chain_processor` integration, `control.rs` dispatch.
   - Verify: `. .\driver-env.ps1; cargo clippy --all-targets -- -D warnings; .\build-package.ps1`.
4. **Slice 4 (`butterpollo-win-display` + `butterpollo-win-graphics::vdd_encode` + `butterpollo-stream`)**:
   - Host IOCTL methods, sealed AU section + `AuReader`, `VddEncoderSession`, `SessionThread` integration & dynamic fallback handoff.
   - Verify: `tools\dev.ps1 check -Local`, `tests/host` reconnect & extension tests.
5. **Slice 5 (Attribution, Docs & RX 7900 XT Hardware Benchmark)**:
   - Update `NOTICE`, `rust/THIRD_PARTY.md`, README credits, `docs/code-map.md`, `docs/nvenc.md`, `rust/release/notes.d/`.
   - Run `python tools/code_map.py check`, `python tools/arch_check.py`, `cargo fmt -- --check`, and benchmark host AMF throughput on RX 7900 XT via `rubylight-hw` MCP.
