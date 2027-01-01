# Direct RGB on virtual displays

28 December 2026 · Development branch

The virtual display driver can read the compositor's RGB image once and put
NV12 or P010 in the shared ring. That can save memory traffic at high
resolutions. The host still needs to copy both YUV planes into a private
encoder texture. It owns the encoder's fences, repeat cache and lifetime.
The speedup depends on the cost of that copy, cross-device ordering and
other GPU work. An isolated conversion time alone cannot establish a win
in a game.

## Contract and recovery

* The private display protocol owns the capability, request and validation.
  The existing fence request describes the source and ownership. An
  immutable conversion for the entire generation fixes the actual slot
  format. The driver accepts two native-size paths, BGRA8 SDR to NV12 and
  scRGB HDR to PQ P010. The embedded shader comes from the same source as
  the host shader. A caller supplies only validated color parameters.
* The driver submits reads on the D3D12 compute queue it gave IddCx at
  acquisition. It keeps existing sparse RGB snapshots for recovery. A
  failed open, unreadable source or invalid layout ends the direct
  generation. The host can always request ordinary RGB again.
* The stream starts with RGB. Only a compatible hardware converter can
  request a switch after accepting an RGB picture. The host keeps RGB while
  Radeon color-depth diagnostics need samples. The driver prepares the
  pipeline off the acquisition thread, and the host then makes the new
  textures on a thread of its own, both while the RGB ring remains live.
  Only a ready reply lets the host replace the ring. If preparation fails,
  the same RGB generation continues. When the virtual display runs faster
  than the stream (such as `virtual_display_refresh = legacy` at 2× rate,
  4×, 480 Hz or 1000 Hz VRR), the driver gates direct conversion to the
  stream's frame period using the existing `W_STREAM_RATE_MHZ` header hint
  (`DirectCadence`) without delaying `IddCxSwapChainFinishedProcessingFrame`:
  DWM and games keep presenting at full display refresh while excess
  intermediate frames skip GPU conversion completely. A skipped frame stays
  the driver's until Windows hands over the next one, so the driver only
  remembers it. If none follows for one stream period and a quarter
  more, motion stopped on it and the driver converts it then. It waits
  for the card before it goes on, because Windows was already told that
  the frame is done with. The quarter is for games between the two
  rates: at 180 fps on 240 Hz the frame after a skipped one comes a
  whole period of a 120 fps stream later. A driver that does this says
  so with `CAP_LAST_PICTURE`. Up to 8.3.0 the driver asked the host for
  the final picture instead, and the host had every window on the PC
  repainted. A game faster than the stream met that several times a
  second (issue #500), so the host leaves such a driver without the rate
  and it converts every frame. A second reader, an encoder or output
  change, or a feature that needs RGB withdraws that request. Each image
  keeps its generation's tag until its final GPU read completes. Stale
  direct pictures must never be interpreted as RGB. No consumer holds a
  capture lock over a device operation or a wait. A connection attempts
  promotion once. A new connection starts with RGB.
* HDR streams with `hdr_dynamic_metadata = true` (the default) use direct
  conversion too. Instead of adding GPU work to the driver's swap-chain
  thread or changing the driver ABI, the host compute converter measures
  PQ(`maxRGB`) directly from the driver-converted BT.2020 PQ P010 ring
  surface (`hdr_stats_p010_cs` in `color.hlsl`, compiled lazily on the first
  direct HDR frame so copy-only streams pay nothing), recovering RGB via the
  exact inverse BT.2020 NCL matrix from the `R16_UNORM` luma and
  `R16G16_UNORM` chroma plane SRVs (within <= 0.002 PQ / ~2 of 1024 bins of
  RGB analysis). This keeps HDR10+, HDR Vivid and Dolby Vision Profile
  8.1/10.1 dynamic metadata intact with zero driver changes. Only a GPU that
  lacks `SHADER_LOAD` support for `R16_UNORM`/`R16G16_UNORM` keeps RGB for
  HDR dynamic metadata.
* The way back makes its RGB textures on the capture thread: no picture the
  encoder may take exists until they do.
* A failed or slow conversion returns to RGB on D3D12. Slow conversions are
  judged apart from slow copies, so they cannot send a display to D3D11.
  D3D11 stays the answer to trouble with D3D12 itself.

## Choice

* `virtual_display_d3d12` has four values. Automatic and direct conversion
  allow conversion. Automatic checks the Windows build, compute copy support
  and GPU inventory before choosing D3D12. Copy only and D3D11 never convert.
  A host or driver without the capability uses the existing transport.
* The direct choice is stored as `enable`. 8.1.6 refuses an unknown word:
  with `direct` in one device's settings it could no longer save any app. It
  reads `enable` as On, keeps it, and only writes `enabled` itself. No
  release, client or document wrote or recommended `enable` for this key.
  A person who typed it by hand gets direct conversion with 8.1.7.
* `core/config/src/config/swap_chain.rs` alone reads and writes the words.
* The stream's details say whether direct conversion is in use, or why not.
  Streams that did not choose it say nothing about it.

## Verification

Check the wire layout and rejected inputs, old peers, reader transitions,
static desktops, resource retirement, and both planes after slot reuse.
Compare the two paths with identical images and private encoder textures on
a real GPU in a release build. The offscreen AMF test sends generated
bars through RGB, converted slots and RGB again with one encoder. The
middle bars change order to reveal stale repeats. To check the decoded
frames separately, set `BUTTERPOLLO_TEST_DIRECT_DIRECTORY` to an empty
test directory. A signed compatible driver and an isolated
stream are needed to verify actual compositor access, time to first
picture, pacing, game load, cursor transitions and reconnects before
release.
