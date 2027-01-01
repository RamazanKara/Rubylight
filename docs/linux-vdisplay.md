# The Linux virtual display

The optional `rubylight_vdisplay` kernel module provides DRM outputs at the client's
size and refresh rate. A compositor that supports additional DRM cards can use them
as monitors. The host can capture the buffers committed to each one. The
[Linux host](linux.md) can also use compositor-managed outputs without this module.

- [Install, sign, remove and recover](linux-vdisplay-install.md)

| Where | What |
|---|---|
| `kernel/rubylight-vdisplay/` | The module, GPL-2.0-only |
| `kernel/rubylight-vdisplay/include/uapi/rubylight_vdisplay.h` | The interface, and its reference |
| `rust/linux/vdisplay/` | Safe Rust API, EDID builder, and a fake driver for tests without a kernel |
| `kernel/tests/` | Tests and a benchmark that talk to the raw interface |
| `packaging/dkms/` | The packages for Debian and Ubuntu, and for Arch and CachyOS |

## Why a new driver

| Foundation | Why not |
|---|---|
| VKMS | Made to test compositors: its frames stay in the kernel. Handing them out, taking other GPUs' buffers without mapping them, timing beyond whole kilohertz of pixel clock, and hotplug as a file's lifetime would each replace a part of it. |
| EVDI | Its interface copies the changed pixels into the reader's memory. That costs a readback from the GPU and an upload to the encoder for each frame. |
| vgem | Buffers only. It has no displays. |
| Virtual outputs of compositors | KWin, wlroots and Mutter each have their own, with their own limits. Nothing works on all of them. |
| Forcing a connector of the real GPU on with an EDID | Needs a free connector, takes one of the GPU's few display pipelines and its bandwidth, and cannot be added at run time without root. |

So it is a driver of its own on DRM's atomic helpers and shmem buffers. No code came from VKMS,
EVDI or another virtual display driver.

## How it works

The DRM device exists while the module is loaded. Each of its 16 slots has a primary plane,
CRTC, encoder and connector. DRM clients can cache the planes and CRTC properties before a
monitor is plugged in. The driver registers fixed pipelines at load time, then fills in modes
and EDID and sends a hotplug event when the host creates a display. Further changes within
10 ms share one event, so nobody can keep udev busy with them.

Rubylight takes a finished picture. Its pipelines have no cursor plane, colour lookup tables
or colour matrix, so the compositor draws the pointer and applies colour adjustments itself.
Consumers that request separate handling at creation can use eight alternative pipelines.
Slots 1–4 have an alternative with a cursor plane, 5–6 with colour controls and 7–8 with
both. Only one pipeline per slot can be in use, including during grace. If no matching
alternative is free, the compositor can still supply the finished picture. Read the connector
name and object IDs returned by `RVD_IOC_CREATE` as the slot number alone does not identify them.

```
host                         rubylight_vdisplay              compositor
RVD_IOC_CREATE ────────────▶ connector connected ──uevent──▶ probe, mode set
                                                             render on the GPU
poll(): POLLIN ◀──────────── frame published ◀────────────── atomic commit (buffer, fence)
RVD_IOC_ACQUIRE ───────────▶ DMA-BUF, fence, damage
encode
RVD_IOC_RELEASE(fence) ────▶ read fence on the buffer
                             vblank timer ─────────────────▶ flip done, old buffer free
```

**Frames.** A frame is published inside the atomic commit when nothing stands in the way, or
else when the commit's turn comes. It is not held back until vblank: the consumer gets it up to
one refresh earlier, with a fence if the GPU still draws. `RVD_DISPLAY_AT_VBLANK` gives
the other behaviour. The newest frame wins. The compositor never waits for a consumer unless
that asks for it with `hold_vblanks`.

**Zero copy.** The driver does not copy pixels. If the compositor imports a buffer of its GPU
into this device, the driver never maps it, and the host gets the same DMA-BUF back with its
modifier. Whether a compositor does that is its decision, and **stock KWin does not**: see
[below](#compositors-and-gpus). Compositors that render on the CPU use the driver's own
buffers, which can be mapped.

**Who owns a buffer.** KMS gives a buffer back to the compositor when the next one is shown. A
consumer that still reads it then would see two pictures. `RVD_IOC_RELEASE` tells it
(`RVD_RELEASE_OVERRUN`). With `hold_vblanks` a held buffer delays the flip by up to that many
vblanks instead.

**Synchronisation.** `IN_FENCE_FD` and implicit fences of the compositor become the
frame's `fence_fd`. The fence a consumer passes to `RVD_IOC_RELEASE` is added to the buffer as
a reader. Compositors get `OUT_FENCE_PTR` from DRM's helpers.

**Time.** Each display has a high-resolution timer. The refresh is a fraction, so 60000/1001
is exact, and period remainders are carried so that they do not add up. `RVD_IOC_PHASE` slides
the vblanks to where the client needs a frame, or trims the rate by up to 0.5 %, a small step
at a time. With VRR the next vblank comes with the next commit, within the range.

**Turning on and off.** `RVD_IOC_CREATE` plugs in; closing the last descriptor unplugs, also
when the host crashes. Two ways are faster still, because the compositor never notices:

- *Grace*: after the owner closes, the monitor stays for `grace_ms`. The same user and identity
  gets it back in the same state, without a mode set.
- *Standby*: the monitor stays lit, at 4 vblanks a second, and wakes nobody.

Unplugging and plugging within a few milliseconds is safe for the driver, but a compositor may
miss it. `Display::wait_lit` in the crate waits for the mode set and replugs if none comes.

**Identity.** The caller's 16 bytes choose the connector and the crate derives the EDID's
serial number from them, so compositors find the client's saved scale and position again.

**Cursor.** With `RVD_DISPLAY_CURSOR` the pointer can have its own plane. Position, picture and
hotspot come through `RVD_IOC_CURSOR`, and moving it does not make a frame. By default DRM
shows cursor planes only to atomic clients that opt in to virtual cursor hotspots. This
also protects clients that assume a cursor plane anywhere on the card works on every output.
The module option `cursor_hotspot=0` restores the previous behaviour for those planes.

**HDR and colour.** This too depends on the compositor; [stock KWin on a real GPU sends 8-bit
SDR pictures only](#compositors-and-gpus). `HDR_OUTPUT_METADATA`, `Colorspace` and `max bpc` pass through with the
frame, with 10-bit and FP16 formats. Scaling, rotation, gamma and CTM are offered only if the
consumer says that it applies them, since the driver does not touch pixels.

## Compositors and GPUs

A card that can show pictures but not render is unusual, and compositors treat it differently.
Their source code gives this picture:

| Compositor | AMD | NVIDIA |
|---|---|---|
| KWin 6.8.4 | **Copy through the CPU for each frame, 8 bit, no HDR** | The same |
| wlroots 0.20.3 (sway 1.12) | No copy, with tiled buffers. The GPU's card must come first in `WLR_DRM_DEVICES` | No copy, if its GBM allocates in a layout both sides list. We list the six block-linear layouts that NVIDIA's kernel module lists for its own displays (Turing and later) |
| mutter 50.3 (GNOME) | No copy, but linear buffers and 8 bit. Falls back to copies if the import fails | The same path, for GPUs that render to linear buffers |

**KWin.** `GpuManager::findCompatibleRenderDevice` (`src/core/gpumanager.cpp`) looks for the GPU
that renders for each card. A card on the platform bus gets a software renderer, or a GPU that is
on the platform bus as well. A PCI card gets a software renderer or a GPU at *the same* PCI
address. `EglGbmLayerSurface::createSurface` (`src/backends/drm/drm_egl_layer_surface.cpp`) then
refuses to share or to copy on the GPU, and is left with `glReadnPixels` into a dumb buffer, in
`ARGB8888` or `XRGB8888`.

What was considered against it:

- *A PCI address of its own for the virtual card* (an emulated bus, as `vmd` has): no use. KWin
  compares addresses with `drmDevicesEqual`, and only the GPU's own address is equal.
- *The GPU's PCI address*: libdrm folds two cards with one address into one entry that names
  one primary node (`drmFoldDuplicatedDevices`), so KWin would lose either the virtual card or
  the real one.
- *A library preloaded into KWin* that reports the pair and allocates on the GPU. Vibepollo does
  this for NVIDIA. It means running our code inside the user's compositor, which breaks with
  KWin's private interfaces. We do not do it; it would be the user's decision.
- *KWin's own virtual output*, streamed over PipeWire, needs no driver: KWin allocates on the
  GPU it renders with. It starts at 60 Hz (`DrmVirtualOutput`). Since Plasma 6.6 it has the
  custom modes capability and follows the refresh of the mode that is set; before that it stays
  at 60 Hz. It does not have the HDR capability, and the stream's formats
  (`screencaststream.cpp`) have 8 bits per channel.
- *A change in KWin* to pair display-only cards with the primary GPU. This is the real
  solution, and is not ours to ship.

**wlroots.** For a second card it tries to make a renderer for copies. That fails for a card that
cannot render (it does not accept software EGL or pixman there), and wlroots then scans out
buffers of the first GPU directly, with explicit modifiers only (`init_mgpu_renderer`,
`backend/drm/backend.c`). If the virtual card is the only one, set `WLR_RENDER_DRM_DEVICE`.

**mutter.** `init_secondary_gpu_data` chooses its zero-copy mode for cards without hardware
rendering, and shared surfaces are allocated linear without 10-bit formats.

## Driver changes

**1.0.1 (2027-01-01)** fixes a blank virtual display on GNOME Wayland. Mutter could include
a cursor plane or colour controls in the first atomic commit and lose the entire mode set
when the driver refused them. The host interface stays at ABI 1.0. Earlier hosts benefit
from the new driver. Updating the host alone leaves the old driver's behaviour in place.

## Limits

16 displays, 64 modes each, 16 to 16384 pixels a side, 1 to 1000 Hz, 8 frames held, cursors up
to 256 pixels, 16 damage rectangles, 10 minutes of grace.

- An active display always has a picture: enabling a CRTC without its primary plane is refused,
  as amdgpu does.
- The driver has no render node and cannot render. The compositor needs a GPU or a
  software renderer.
- A compositor decides alone what it commits. sway was seen to commit a whole new picture for
  every pointer movement although the pointer is on its plane; weston was not.
- The consumer must import the buffer on a device that understands its modifier. If the
  compositor renders on another GPU than the encoder, load the module with `linear_only=1`.
- Protected content (HDCP) is not offered.

## Security

`/dev/rubylight-vdisplay` decides who can create a display. The package gives it to the user at
the machine (`uaccess`) and the group `rubylight`. Nobody else can open it.

- A display is a file descriptor. Only its holder sees its frames. There is no way to get at
  the frames of another process's display, and the driver never shows a real monitor.
- `RVD_IOC_LIST` shows a client identity to the same user only, and grace displays go
  back only to the user who made them.
- One user has at most `user_displays` (12) displays and a limited rate of new ones.
  `CAP_SYS_ADMIN` lifts both.
- Buffers created in the device are zeroed. Structures are copied with their size checked and
  unknown flags refused.
- The DRM node has the permissions of any graphics card. A process that is DRM master can draw
  on the displays but not read them back through this interface.

## Kernels

Tested on Ubuntu 24.04's 6.8 and 7.0, Debian 13's 6.12, 6.18 (LTS) and 7.3. It also builds for 7.4.
`Kbuild` looks the interfaces up in the headers instead of guessing from the version
number. What differs:

- `struct drm_atomic_state` became `struct drm_atomic_commit`, and its functions with it.
- 7.4 creates the first state of planes and CRTCs with functions of their own instead of a reset.
- Before 6.17, DRM looks up a framebuffer's format itself instead of handing it over.
- Before 6.16, the functions that map a buffer have other names, and DRM doesn't tell whether a
  DMA-BUF is the device's own: its owner and its object do.
- Before 6.14, a driver has a date, and DRM warns if it is missing.
- Before 6.11, there are no names for the layouts of AMD's GFX12 cards. Ubuntu's 6.8 has them.
- Before 6.8.6, DRM itself writes a warning about `drm_kms_helper_poll_disable` at the first suspend.
  It does no harm.

A module has to be built with its kernel's compiler; the Makefile picks clang for
CachyOS's kernels.

## Building and testing

With matching kernel headers and the libdrm development files installed, build as a regular user.

```sh
make -C kernel/rubylight-vdisplay
make -C kernel/tests
```

Only run the driver checks in a disposable virtual machine with matching kernel headers.
They can take over a display, unload a driver or suspend the guest. After following the
[installation guide](linux-vdisplay-install.md) in that guest, run `kernel/tests/rvd-test`
for conformance and `kernel/tests/rvd-bench` for latency and vblank timing.
