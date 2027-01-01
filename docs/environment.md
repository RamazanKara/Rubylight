# Environment variables

Runtime environment switches recognized by Rubylight and Nightjar programs beyond the variables already covered in the feature docs (`docs/` and `client/docs/`).

Ordinary options live in the console or Nightjar's settings. These switches exist for A/B comparisons, platform overrides, and diagnostics.

## Nightjar — video and decoding

| Variable | Effect |
| --- | --- |
| `NIGHTJAR_AUDIO_UNIT` | Set to `0` on Apple platforms to leave all audio output to SDL instead of the Audio Unit path. |
| `NIGHTJAR_D3D11_BIND` | Controls whether D3D11 decoder textures are bound in place by shaders (`bind`) or copied (`copy`). |
| `NIGHTJAR_D3D11_MAX_LATENCY` | Overrides DXGI's maximum frame latency (`1..=16`, or `0` to reset to DXGI's 3-frame default). |
| `NIGHTJAR_D3D11_PASS` | Set to `0` to leave D3D11 presentation to SDL instead of Nightjar's pass. |
| `NIGHTJAR_D3D11_SHARED_DEVICE` | Controls sharing the D3D11 device across the media bridge. |
| `NIGHTJAR_DESKTOP_RFI` | Override reference frame invalidation behavior for the desktop decoder path. |
| `NIGHTJAR_DESKTOP_SLICES` | Override slice-delivery behavior for the desktop decoder path. |
| `NIGHTJAR_EVEN_REFRESH` | Set to `0` on Linux to disable even-refresh frame repeats for comparison. |
| `NIGHTJAR_GAMESCOPE_PQ` | Set to `1` under gamescope to disable keeping scRGB ahead of PQ on HDR streams. |
| `NIGHTJAR_GLASS_TURN` | Set to `0` on Linux to disable glass-turn presentation pacing for comparison. |
| `NIGHTJAR_GPU_PRIORITY` | Set to `0` to skip requesting elevated GPU thread or Vulkan queue priority. |
| `NIGHTJAR_MACOS_VT_DIRECT` | Set to `0` on macOS to disable the direct VideoToolbox decode path. |
| `NIGHTJAR_PYROWAVE_DISABLE_VIEW_CACHE` | Disables the Android PyroWave Vulkan view cache. |
| `NIGHTJAR_UNMAPPED_VULKAN_VIDEO` | Controls where an unmapped VA-API stream goes on the GPU renderer (`0` keeps memory readback; `1` treats `NIGHTJAR_VAAPI_VULKAN_MAP=0` as a refusal). |
| `NIGHTJAR_VAAPI_VULKAN_MAP` | Set to `0` to keep VA-API pictures on the GPU renderer going through memory instead of mapping into Vulkan images. |
| `NIGHTJAR_VIDEO_SAMPLE_PICTURES` | Set to `0` to copy decoded VA-API and Vulkan video pictures into presenter planes instead of sampling them in place. |
| `NIGHTJAR_VIDEOTOOLBOX_RFI` | Override reference frame invalidation behavior for VideoToolbox. |
| `NIGHTJAR_VK_VALIDATION` | Set to `1` to enable Vulkan validation diagnostics on the owned decoder instance. |
| `NIGHTJAR_VULKAN_ICD` | Override path to the Vulkan ICD manifest for builds outside a bundle (pair with `NIGHTJAR_VULKAN_LOADER`). |
| `NIGHTJAR_VULKAN_LOADER` | Override path to the Vulkan loader library for builds outside a bundle (pair with `NIGHTJAR_VULKAN_ICD`). |
| `NIGHTJAR_VULKAN_RFI` | Override reference frame invalidation behavior for Vulkan video decode. |
| `NIGHTJAR_VULKAN_VIDEO` | Set to `1` to try Vulkan video before VA-API on the GPU renderer; set to `0` to disable Vulkan video. |
| `NIGHTJAR_VULKAN_VIDEO_GPU_FIRST` | Overrides the Debug setting "Vulkan video first" on the GPU renderer (`1`/`true`/`yes`/`on` or `0`/`false`/`no`/`off`). |
| `NIGHTJAR_WINDOWS_SDR10_SCRGB` | Optional Windows override (`1`/`true` forces scRGB, `0`/`false` forces 8-bit sRGB) for 10-bit SDR streams. |

## Nightjar — Wayland, HDR, and presentation

| Variable | Effect |
| --- | --- |
| `NIGHTJAR_PQ_LAUNCHER_WHITE` | Overrides the launcher's SDR white on a PQ renderer whose surface Mesa describes. |
| `NIGHTJAR_WAYLAND_DATA_CONTROL` | Explicit override for Wayland data-control clipboard sync diagnostics. |
| `NIGHTJAR_WAYLAND_DMABUF_REALLOC` | Set to `0` to disable recreating the swapchain when dmabuf feedback requests different modifiers. |
| `NIGHTJAR_WAYLAND_GAMMA22_PRESENT` | Set to `0` to disable drawing in the compositor's gamma 2.2 blending space when preferred. |
| `NIGHTJAR_WAYLAND_HDR_DESCRIPTION` | Set to `0` to disable Nightjar's own HDR10 color description on a pass-through swapchain. |
| `NIGHTJAR_WAYLAND_SCANOUT_PROBE` | Set to `0` to disable the end-of-stream Wayland direct-scanout probe line and feedback objects. |
| `NIGHTJAR_WAYLAND_VRR_TEARING` | Set to `0` to disable IMMEDIATE (tearing) presentation for VRR streams without Tear-free VRR. |

## Nightjar — timing, tracing, and automation

| Variable | Effect |
| --- | --- |
| `NIGHTJAR_AUTOSTREAM_APP` | Application name launched by `NIGHTJAR_AUTOSTREAM` (default: `Desktop`). |
| `NIGHTJAR_AUTOSTREAM_PIN` | Pairing PIN used by `NIGHTJAR_AUTOSTREAM` (default: `1234`). |
| `NIGHTJAR_AUTOSTREAM_START_SECONDS` | Startup timeout in seconds for `NIGHTJAR_AUTOSTREAM`. |
| `NIGHTJAR_CLI_MOUSE_HZ` | Mouse report rate override for the CLI harness. |
| `NIGHTJAR_DATA_DIR` | Overrides the webOS client data directory before default fallbacks. |
| `NIGHTJAR_HELD_GUARD_US` | Guard interval in microseconds for held-frame phase timing. |
| `NIGHTJAR_HELD_MARGIN_US` | Margin in microseconds for held-frame lifecycle timing. |
| `NIGHTJAR_HELD_REPORT` | Enables held-frame lifecycle timing reports. |
| `NIGHTJAR_PACKET_TRACE` | Enables packet-level trace output in the GameStream session. |
| `NIGHTJAR_PHASE_LOG` | Enables phase-lock diagnostic logging in the webOS client. |
| `NIGHTJAR_PHASE_STEADY_WINDOWS` | Overrides the number of steady windows required by phase tracking. |
| `NIGHTJAR_PRESENT_DEADLINE_US` | Overrides the present deadline in microseconds for lifecycle pacing. |
| `NIGHTJAR_PRESENT_HOLD_US` | Overrides the present hold duration in microseconds for lifecycle pacing. |
| `NIGHTJAR_STREAM_LOCATION` | Overrides the stream location metadata sent during session setup. |
| `NIGHTJAR_VRR_LFC` | Overrides VRR low-frame-rate compensation behavior in stream lifecycle. |
| `NIGHTJAR_VRR_SETTLE` | Overrides the VRR settle window in stream lifecycle. |
